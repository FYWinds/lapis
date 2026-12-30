//! Reads the audio sessions of Windows. Only their state and their peak level
//! are read, never the sound itself.
//!
//! Notifications say when a program opens or starts a stream. Only while there
//! is a running stream, its level has to be polled, because there is no
//! notification for that.

use std::{
    ffi::c_void,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
};

use windows::{
    Win32::{
        Foundation::S_OK,
        Media::Audio::{
            AudioSessionDisconnectReason, AudioSessionState, AudioSessionStateActive,
            AudioSessionStateExpired, DEVICE_STATE_ACTIVE,
            Endpoints::{IAudioEndpointVolume, IAudioMeterInformation},
            IAudioSessionControl, IAudioSessionControl2, IAudioSessionEvents,
            IAudioSessionEvents_Impl, IAudioSessionManager2, IAudioSessionNotification,
            IAudioSessionNotification_Impl, IAudioVolumeDuckNotification,
            IAudioVolumeDuckNotification_Impl, IMMDevice, IMMDeviceEnumerator, ISimpleAudioVolume,
            MMDeviceEnumerator, eAll,
        },
        Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
    },
    core::{BOOL, GUID, HSTRING, Interface, Owned, PCWSTR, PWSTR, Ref, Result, implement},
};

use super::{
    Listener, Program,
    mix::{Level, Mix},
};
use crate::{DeviceId, output::take};

/// The state of a session before it is known. No `AudioSessionState` has this
/// value.
const UNKNOWN: i32 = -1;

pub(crate) struct SystemListener {
    enumerator: IMMDeviceEnumerator,
    /// The executable of this program. Not its child processes: the only ones it
    /// has are browsers and other programs that were started to open a link.
    own: Option<String>,
    news: Arc<News>,
    place: Option<Place>,
    /// Calls on any device, which can be another one than that of the music.
    calls: Vec<Call>,
}

/// What the notifications have reported.
struct News {
    changed: Box<dyn Fn() + Send + Sync>,
    has_sessions: AtomicBool,
    /// The identifiers of the sessions that are used for calls.
    calls: Mutex<Vec<String>>,
}

impl News {
    fn calls(&self) -> MutexGuard<'_, Vec<String>> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The sessions on one device.
struct Place {
    manager: IAudioSessionManager2,
    on_created: IAudioSessionNotification,
    on_call: IAudioVolumeDuckNotification,
    /// The peak of everything that plays there.
    meter: IAudioMeterInformation,
    volume: IAudioEndpointVolume,
    sessions: Vec<Session>,
    mix: Mix,
}

struct Session {
    id: String,
    control: IAudioSessionControl2,
    meter: IAudioMeterInformation,
    volume: ISimpleAudioVolume,
    /// Kept up to date by `on_event`, because asking for it is slow.
    state: Arc<AtomicI32>,
    on_event: IAudioSessionEvents,
    source: Source,
    peak: f32,
    level: Level,
    is_audible: bool,
}

/// Where the sound of a session comes from.
enum Source {
    /// This program.
    Music,
    Program(Program),
    /// The system, or a program that is protected.
    Unknown,
}

struct Call {
    id: String,
    control: IAudioSessionControl2,
    program: Program,
}

impl SystemListener {
    /// COM must be initialized on this thread, as a multithreaded apartment:
    /// there are no notifications otherwise. `changed` is called on a thread of
    /// the system.
    pub fn new(changed: Box<dyn Fn() + Send + Sync>) -> Result<Self> {
        // SAFETY: a plain COM call.
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Self {
            enumerator,
            own: path_of(std::process::id()),
            news: Arc::new(News {
                changed,
                has_sessions: AtomicBool::new(false),
                calls: Mutex::default(),
            }),
            place: None,
            calls: Vec::new(),
        })
    }

    fn source(&self, control: &IAudioSessionControl2) -> Source {
        // SAFETY: calls on an interface that is alive.
        let process = unsafe {
            if control.IsSystemSoundsSession() == S_OK {
                return Source::Unknown;
            }
            control.GetProcessId()
        };
        let Some(path) = process.ok().and_then(path_of) else {
            return Source::Unknown;
        };
        if self.own.as_ref() == Some(&path) {
            return Source::Music;
        }
        program(&path).map_or(Source::Unknown, Source::Program)
    }

    fn find_sessions(&self, place: &mut Place) -> Result<()> {
        for control in sessions(&place.manager)? {
            // A session that disappears in the meantime is omitted.
            let Ok(id) = id(&control) else {
                continue;
            };
            if place.sessions.iter().any(|session| session.id == id) || is_over(&control) {
                continue;
            }
            let source = self.source(&control);
            if let Ok(session) = self.watch(id, control, source) {
                place.sessions.push(session);
            }
        }
        Ok(())
    }

    fn watch(&self, id: String, control: IAudioSessionControl2, source: Source) -> Result<Session> {
        let state = Arc::new(AtomicI32::new(UNKNOWN));
        let on_event = SessionWatcher {
            news: self.news.clone(),
            state: state.clone(),
        };
        let session = Session {
            id,
            meter: control.cast()?,
            volume: control.cast()?,
            state,
            control,
            on_event: on_event.into(),
            source,
            peak: 0.0,
            level: Level::default(),
            is_audible: false,
        };
        // SAFETY: the callback is unregistered when the session is dropped.
        let state = unsafe {
            session
                .control
                .RegisterAudioSessionNotification(&session.on_event)?;
            session.control.GetState()?
        };
        // Unless there has been a notification in the meantime.
        let _ =
            session
                .state
                .compare_exchange(UNKNOWN, state.0, Ordering::Relaxed, Ordering::Relaxed);
        Ok(session)
    }

    fn follow_calls(&mut self) {
        let ids = self.news.calls().clone();
        self.calls
            .retain(|call| ids.contains(&call.id) && !is_over(&call.control));
        for id in ids {
            if self.calls.iter().any(|call| call.id == id) {
                continue;
            }
            let call = self.find_call(&id).and_then(|control| {
                let Source::Program(program) = self.source(&control) else {
                    return None;
                };
                Some(Call {
                    id: id.clone(),
                    control,
                    program,
                })
            });
            match call {
                Some(call) => self.calls.push(call),
                // Its level still counts if it is on the device of the music.
                None => self.news.calls().retain(|known| *known != id),
            }
        }
    }

    /// Finds the session with this identifier. A call can also be a session of a
    /// microphone.
    fn find_call(&self, wanted: &str) -> Option<IAudioSessionControl2> {
        // SAFETY: calls on interfaces that are alive; the index is in range.
        let devices = unsafe {
            let devices = self
                .enumerator
                .EnumAudioEndpoints(eAll, DEVICE_STATE_ACTIVE);
            let devices = devices.ok()?;
            let count = devices.GetCount().ok()?;
            (0..count).filter_map(move |index| devices.Item(index).ok())
        };
        devices
            .filter_map(|device| sessions(&manager(&device).ok()?).ok())
            .flatten()
            .find(|control| id(control).is_ok_and(|id| id == wanted))
    }

    fn open(&self, device: &DeviceId) -> Result<Place> {
        // SAFETY: calls on interfaces that are alive. The callbacks are
        // unregistered when the place is dropped.
        let mut place = unsafe {
            let endpoint = self.enumerator.GetDevice(&HSTRING::from(&*device.0))?;
            let manager = manager(&endpoint)?;
            let place = Place {
                meter: endpoint.Activate(CLSCTX_ALL, None)?,
                volume: endpoint.Activate(CLSCTX_ALL, None)?,
                mix: Mix::default(),
                on_created: Watcher(self.news.clone()).into(),
                on_call: Watcher(self.news.clone()).into(),
                manager,
                sessions: Vec::new(),
            };
            place
                .manager
                .RegisterSessionNotification(&place.on_created)?;
            place
                .manager
                .RegisterDuckNotification(PCWSTR::null(), &place.on_call)?;
            place
        };
        // Also required for new sessions to be reported.
        self.find_sessions(&mut place)?;
        Ok(place)
    }
}

impl Listener for SystemListener {
    fn set_device(&mut self, device: Option<&DeviceId>) -> bool {
        self.place = None;
        let Some(device) = device else {
            return true;
        };
        match self.open(device) {
            Ok(place) => self.place = Some(place),
            Err(error) => log::warn!("cannot listen to other programs: {error}"),
        }
        self.place.is_some()
    }

    fn poll(&mut self, heard: &mut dyn FnMut(&Program)) -> bool {
        if self.news.has_sessions.swap(false, Ordering::Relaxed)
            && let Some(mut place) = self.place.take()
        {
            if let Err(error) = self.find_sessions(&mut place) {
                log::warn!("cannot list the audio sessions: {error}");
            }
            self.place = Some(place);
        }
        self.follow_calls();
        let mut is_running = false;
        if let Some(place) = &mut self.place {
            place
                .sessions
                .retain(|session| session.state() != AudioSessionStateExpired);
            let is_program = |session: &Session| matches!(session.source, Source::Program(_));
            let mut sessions = place.sessions.iter();
            is_running = sessions.any(|session| is_program(session) && session.is_active());
            if is_running {
                place.check();
            }
            for session in place.sessions.iter().filter(|session| session.is_active()) {
                if let Source::Program(program) = &session.source
                    && session.is_audible
                {
                    heard(program);
                }
            }
        }
        // A call lasts until it ends, even while nobody speaks.
        for call in &self.calls {
            is_running = true;
            heard(&call.program);
        }
        is_running
    }
}

impl Place {
    /// Finds out which sessions are audible. If the levels cannot be read, that
    /// stays as it was.
    fn check(&mut self) {
        let Some(total) = self.read_peaks() else {
            return;
        };
        let sessions = self.sessions.iter();
        let music = sessions.filter(|session| matches!(session.source, Source::Music));
        let music = music.map(|session| session.peak * session.volume()).sum();
        let mut sessions = self.sessions.iter();
        let volume = if sessions.any(|session| session.level.is_recorder()) {
            // SAFETY: a call on an interface that is alive.
            unsafe { self.volume.GetMasterVolumeLevelScalar() }.unwrap_or_default()
        } else {
            0.0
        };
        self.mix.start(total, music, volume);
        for session in &mut self.sessions {
            if !matches!(session.source, Source::Music) {
                let volume = session.volume();
                self.mix.add(&mut session.level, session.peak, volume);
            }
        }
        self.mix.finish();
        for session in &mut self.sessions {
            session.is_audible = self.mix.is_audible(&session.level);
        }
    }

    /// Reads the peaks of the sessions and returns that of the device. They can
    /// only be compared if they are from the same moment. They change every
    /// 10 ms, so another attempt is rarely needed.
    fn read_peaks(&mut self) -> Option<f32> {
        // SAFETY: calls on interfaces that are alive.
        unsafe {
            for _ in 0..3 {
                let total = self.meter.GetPeakValue().ok()?;
                for session in &mut self.sessions {
                    session.peak = if session.is_active() {
                        session.meter.GetPeakValue().unwrap_or(0.0)
                    } else {
                        0.0
                    };
                }
                if self.meter.GetPeakValue().ok()? == total {
                    return Some(total);
                }
            }
        }
        None
    }
}

impl Session {
    fn state(&self) -> AudioSessionState {
        AudioSessionState(self.state.load(Ordering::Relaxed))
    }

    fn is_active(&self) -> bool {
        self.state() == AudioSessionStateActive
    }

    /// The volume in the volume mixer, which is applied after the peak of a
    /// playing program is measured. 0 if it is muted or silent.
    fn volume(&self) -> f32 {
        if self.peak == 0.0 {
            return 0.0;
        }
        // SAFETY: calls on interfaces that are alive.
        unsafe {
            if self.volume.GetMute().is_ok_and(BOOL::as_bool) {
                return 0.0;
            }
            self.volume.GetMasterVolume().unwrap_or(1.0)
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: it was registered with this session, or it reports an error.
        unsafe {
            let _ = self
                .control
                .UnregisterAudioSessionNotification(&self.on_event);
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        // SAFETY: they were registered with this manager, or it reports an error.
        unsafe {
            let _ = self.manager.UnregisterDuckNotification(&self.on_call);
            let _ = self.manager.UnregisterSessionNotification(&self.on_created);
        }
    }
}

/// Sets whether Windows leaves the volume of this program alone during calls.
/// Only takes effect when a stream is started.
pub(crate) fn set_own_ducking(device: &DeviceId, is_own: bool) -> Result<()> {
    // SAFETY: plain COM calls on interfaces that are alive.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDevice(&HSTRING::from(&*device.0))?;
        // cpal does not name a session, so its streams are in the default one.
        let session = manager(&device)?.GetAudioSessionControl(None, 0)?;
        let session: IAudioSessionControl2 = session.cast()?;
        session.SetDuckingPreference(is_own)
    }
}

fn manager(device: &IMMDevice) -> Result<IAudioSessionManager2> {
    // SAFETY: a call on an interface that is alive.
    unsafe { device.Activate(CLSCTX_ALL, None) }
}

fn sessions(
    manager: &IAudioSessionManager2,
) -> Result<impl Iterator<Item = IAudioSessionControl2> + use<>> {
    // SAFETY: calls on interfaces that are alive; the index is in range.
    unsafe {
        let sessions = manager.GetSessionEnumerator()?;
        let count = sessions.GetCount()?;
        Ok((0..count).filter_map(move |index| sessions.GetSession(index).ok()?.cast().ok()))
    }
}

fn id(control: &IAudioSessionControl2) -> Result<String> {
    // SAFETY: we own the string, and `take` frees it.
    unsafe { control.GetSessionInstanceIdentifier().map(|id| take(id)) }
}

fn is_over(control: &IAudioSessionControl2) -> bool {
    // SAFETY: a call on an interface that is alive.
    let state = unsafe { control.GetState() };
    state.map_or(true, |state| state == AudioSessionStateExpired)
}

/// Returns the executable of a process, or `None` if the process is gone or
/// protected.
fn path_of(process: u32) -> Option<String> {
    let mut path = [0; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the handle is closed when it is dropped, and the buffer is as long
    // as stated.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let process = Owned::new(process);
        let text = PWSTR(path.as_mut_ptr());
        QueryFullProcessImageNameW(*process, PROCESS_NAME_WIN32, text, &mut length).ok()?;
    }
    Some(String::from_utf16_lossy(&path[..length as usize]))
}

fn program(path: &str) -> Option<Program> {
    let name = description(path);
    let path = Path::new(path);
    let name = name.or_else(|| Some(path.file_stem()?.to_str()?.to_owned()))?;
    Some(Program {
        file: path.file_name()?.to_str()?.into(),
        name: name.into(),
    })
}

/// Returns the name in the version information of an executable, which is what
/// the volume mixer and the Task Manager show.
fn description(path: &str) -> Option<String> {
    let path = HSTRING::from(path);
    // SAFETY: the buffer has the size that the system asked for.
    let info = unsafe {
        let size = GetFileVersionInfoSizeW(&path, None);
        let mut info = vec![0_u32; size.div_ceil(4) as usize];
        GetFileVersionInfoW(&path, None, size, info.as_mut_ptr().cast()).ok()?;
        info
    };
    let languages = version_value(&info, r"\VarFileInfo\Translation")?;
    let (language, code_page) = (languages.first()?, languages.get(1)?);
    let key = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\FileDescription");
    let name = String::from_utf16_lossy(version_value(&info, &key)?);
    let name = name.trim_end_matches('\0').trim();
    (!name.is_empty()).then(|| name.to_owned())
}

/// Returns a text or the languages from version information, both of which are
/// 16-bit values.
fn version_value<'a>(info: &'a [u32], key: &str) -> Option<&'a [u16]> {
    let mut value: *mut c_void = std::ptr::null_mut();
    let mut length = 0;
    // SAFETY: the pointer is only used if the call succeeds.
    let is_there = unsafe {
        VerQueryValueW(
            info.as_ptr().cast(),
            &HSTRING::from(key),
            &mut value,
            &mut length,
        )
    };
    if !is_there.as_bool() || value.is_null() {
        return None;
    }
    // Texts are measured in characters, everything else in bytes.
    let length = if key.starts_with(r"\Var") {
        length / 2
    } else {
        length
    };
    // SAFETY: the value is inside of `info`, has this length and is aligned to 32
    // bits.
    Some(unsafe { std::slice::from_raw_parts(value.cast(), length as usize) })
}

/// Receives the notifications of a device. They arrive on threads of the system,
/// which must not be blocked, and must not release the last reference to a
/// session.
#[implement(IAudioSessionNotification, IAudioVolumeDuckNotification)]
struct Watcher(Arc<News>);

/// The same for one session.
#[implement(IAudioSessionEvents)]
struct SessionWatcher {
    news: Arc<News>,
    state: Arc<AtomicI32>,
}

impl IAudioSessionNotification_Impl for Watcher_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> {
        self.0.has_sessions.store(true, Ordering::Relaxed);
        (self.0.changed)();
        Ok(())
    }
}

impl IAudioSessionEvents_Impl for SessionWatcher_Impl {
    fn OnStateChanged(&self, state: AudioSessionState) -> Result<()> {
        self.state.store(state.0, Ordering::Relaxed);
        if state == AudioSessionStateActive {
            (self.news.changed)();
        }
        Ok(())
    }

    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> {
        self.state
            .store(AudioSessionStateExpired.0, Ordering::Relaxed);
        Ok(())
    }

    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> {
        Ok(())
    }

    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> {
        Ok(())
    }
}

/// Sent when a stream for communication is opened or closed on the default
/// device for it.
impl IAudioVolumeDuckNotification_Impl for Watcher_Impl {
    fn OnVolumeDuckNotification(&self, session: &PCWSTR, _: u32) -> Result<()> {
        // SAFETY: the system passes a valid string.
        let session = unsafe { session.to_string()? };
        {
            let mut calls = self.0.calls();
            if !calls.contains(&session) {
                calls.push(session);
            }
        }
        (self.0.changed)();
        Ok(())
    }

    fn OnVolumeUnduckNotification(&self, session: &PCWSTR) -> Result<()> {
        // SAFETY: as above.
        let session = unsafe { session.to_string()? };
        self.0.calls().retain(|known| *known != session);
        Ok(())
    }
}
