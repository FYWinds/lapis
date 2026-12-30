use std::{
    io,
    panic::{self, AssertUnwindSafe},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use rtrb::{Consumer, Producer, RingBuffer};

use crate::{
    ByteSource, Curve, Device, DeviceId, Equalizer, Error, Format, Host, Listener, OutputError,
    Program, Renderer, Stream,
    deck::{Deck, DeckEvent, Job, RING},
    output::SystemHost,
    programs::Detector,
    render::{
        Command, Entry, Feed, Lines, MAX_SPEED, MIN_SPEED, Next, Notice, Pace, PreviewNotice,
        Shared, Tuning, Voice, amplitude,
    },
    time::{RealTime, Time},
};

/// Maximum length of a crossfade.
pub const MAX_CROSSFADE: Duration = Duration::from_secs(12);

/// How often the engine checks for notices from the output thread.
const POLL: Duration = Duration::from_millis(50);
/// The output is closed after this long without playback, so that the computer
/// can sleep and a headset can switch to another device.
const IDLE: Duration = Duration::from_secs(5);
/// Device changes come in bursts, which are collected for this long.
const SETTLE: Duration = Duration::from_millis(200);
/// A device that has just changed may fail to open for a moment.
const RETRY: Duration = Duration::from_millis(300);
const RETRIES: u32 = 10;
/// An output that fails sooner than this after it was opened did not work.
const BRIEF: Duration = Duration::from_secs(1);
/// A track starts once this fraction of a second is buffered (1/5 s).
const HEAD_START: u32 = 5;
/// How often to check the level of the other programs while one of them has an
/// open stream.
const LISTEN: Duration = Duration::from_millis(200);
/// The highest sample value with loudness normalization, in dB. The signal
/// between two samples can be slightly higher, and Windows applies its own
/// limiter close to full scale.
const CEILING: f32 = -1.0;
/// How much the limiter may reduce the peaks of a quiet track to turn it up, in
/// dB.
const LIMITED: f32 = 3.0;
/// Maximum gain of a track, in dB. A track that is even quieter would be mostly
/// noise.
const MOST_UP: f32 = 12.0;

/// Chosen by the caller. An id must not be reused for another track.
pub type TrackId = u64;

pub struct Track {
    pub id: TrackId,
    pub source: Arc<dyn ByteSource>,
    /// Positions and durations are relative to this part.
    pub part: Part,
    /// The start position.
    pub from: Duration,
    pub loudness: Option<Loudness>,
    /// The music continues from the previous track. If there is no crossfade
    /// between them, this track starts with the gain of the previous one and
    /// slowly changes to its own.
    pub joins: bool,
}

/// The part of a file that contains the track, for files that contain several
/// tracks, such as a whole CD. The default is the whole file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Part {
    pub start: Duration,
    /// `None` for the end of the file.
    pub end: Option<Duration>,
}

/// Measured loudness of a whole track.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loudness {
    /// In LUFS, as defined by EBU R 128.
    pub integrated: f32,
    /// The sample peak, where 1 is full scale.
    pub peak: Option<f32>,
}

impl Loudness {
    /// Returns the gain in dB that brings the track to `target` LUFS. The peaks
    /// of a quiet track limit how far it is turned up. Stronger limiting would
    /// remove the dynamics that distinguish it from a loud one.
    fn correction(&self, target: f32) -> f32 {
        let wanted = target - self.integrated;
        let room = CEILING + LIMITED - 20.0 * self.peak.unwrap_or(1.0).log10();
        if wanted.is_finite() {
            wanted.min(room.clamp(0.0, MOST_UP))
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossfade {
    pub duration: Duration,
    pub curve: Curve,
}

/// The settings that can differ between output devices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputSettings {
    /// See [`Engine::set_volume`].
    pub volume: f32,
    pub equalizer: Equalizer,
}

#[derive(Debug, Clone)]
pub enum Event {
    State(State),
    /// The track was opened and can be decoded.
    Opened {
        track: TrackId,
        format: Format,
    },
    /// The track is now the current one. With a crossfade, this is sent when the
    /// fade starts.
    Started(TrackId),
    /// The current track played to its end.
    Finished(TrackId),
    /// The track cannot be played, or not beyond `at`. If it was the current
    /// one, playback stops as if by [`Engine::stop`], and the next track does
    /// not start.
    Failed {
        track: TrackId,
        error: Error,
        /// The last position that was heard, or the start position.
        at: Duration,
    },
    /// [`Engine::devices`] has changed.
    Devices,
    /// The device that is now used for output, or `None` if it was closed.
    Output(Option<Device>),
    /// The selected device was removed, so playback was paused.
    DeviceLost,
    /// No output could be opened. The engine tries again when the devices change
    /// or playback is resumed.
    OutputFailed(OutputError),
    /// This program has been playing sound for some time, or `None` once all of
    /// them have been quiet for a while. See [`Engine::listen`].
    Program(Option<Program>),
    /// About the track of [`Engine::play_preview`].
    Preview(TrackId, PreviewEvent),
}

#[derive(Debug, Clone)]
pub enum PreviewEvent {
    /// The track is audible, for the first time or after it had to wait for data.
    Playing,
    /// The track has to wait for data.
    Loading,
    /// The track played to its end.
    Ended,
    /// The track cannot be played, or not any further.
    Failed(Error),
    /// There is no output device, or the selected one was removed.
    NoOutput,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum State {
    /// There is no track.
    #[default]
    Stopped,
    /// Waiting for data of the current track.
    Loading,
    Playing,
    Paused,
    /// Playback was requested, but there is no output device.
    NoOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub track: TrackId,
    /// The position that is heard at this moment.
    pub at: Duration,
    pub duration: Option<Duration>,
}

/// Playback problems since the engine started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// How often the current track had to stop and wait for data.
    pub starved: u32,
    /// How often the device ran out of samples because the output thread was
    /// late.
    pub underruns: u32,
}

/// Plays tracks one after another. All methods return immediately. Results are
/// reported through events.
pub struct Engine {
    orders: Sender<Message>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

/// Information that can be read at any time.
#[derive(Default)]
struct Status {
    devices: Vec<Device>,
    current: Option<Place>,
    next: Option<Place>,
    preview: Option<Place>,
    /// The track passed to [`Engine::play`] or [`Engine::load`] that the engine's
    /// thread has not received yet.
    asked: Option<TrackId>,
    /// The target of a seek that the engine's thread has not processed yet.
    sought: Option<(TrackId, Duration)>,
}

/// The position of a track, or where it will start.
#[derive(Clone, Copy)]
struct Place {
    track: TrackId,
    serial: Option<u64>,
    at: Duration,
    duration: Option<Duration>,
}

impl Status {
    fn position(&self, shared: &Shared) -> Option<Position> {
        let (serial, heard) = shared.clock().read();
        let place = |place: &Place, at| Position {
            track: place.track,
            at,
            duration: place.duration,
        };
        if let (Some((track, to)), Some(current)) = (self.sought, &self.current)
            && track == current.track
        {
            let to = current.duration.map_or(to, |duration| to.min(duration));
            return Some(place(current, to));
        }
        self.current
            .iter()
            .chain(&self.next)
            .find(|place| place.serial == Some(serial))
            // Until the output has caught up, `at` is the best estimate.
            .map(|found| {
                place(
                    found,
                    found.at.max(Duration::from_nanos(heard.max(0) as u64)),
                )
            })
            .or_else(|| {
                self.current
                    .as_ref()
                    .map(|current| place(current, current.at))
            })
    }

    fn preview_position(&self, shared: &Shared) -> Option<Position> {
        let preview = self.preview.as_ref()?;
        let (serial, heard) = shared.preview_clock().read();
        let heard = Duration::from_nanos(heard.max(0) as u64);
        Some(Position {
            track: preview.track,
            at: if preview.serial == Some(serial) {
                preview.at.max(heard)
            } else {
                preview.at
            },
            duration: preview.duration,
        })
    }
}

pub(crate) enum Message {
    Play(Track, Option<Crossfade>),
    Load(Track),
    SetNext(Option<(Track, Option<Crossfade>)>),
    Pause(Pace),
    Resume(Pace),
    Stop,
    Seek(Duration),
    PlayPreview(Track),
    SeekPreview(Duration),
    PausePreview(bool),
    EndPreview,
    Equalizer(Equalizer),
    Normalize(Option<f32>),
    Loudness(TrackId, Option<Loudness>),
    /// The speed in `Shared` has changed.
    Speed,
    Select(Option<DeviceId>),
    OwnDucking(bool),
    Listen(bool),
    AcceptPrograms,
    IgnorePrograms(Arc<[Arc<str>]>),
    /// Another program may have started to play.
    ProgramsChanged,
    Deck(u64, DeckEvent),
    DevicesChanged,
    /// The output with this number was lost.
    OutputLost(u64),
    #[cfg(feature = "testing")]
    Settle(Sender<()>),
    Quit,
}

impl Engine {
    /// Creates an engine that plays on the audio devices of this computer.
    ///
    /// `on_device` is called with the first device and with every other one that
    /// replaces it, even while nothing plays. It returns the settings for the
    /// device, which apply before anything is heard there, or `None` to keep the
    /// current ones. Both callbacks run on the engine's own thread and must not
    /// block.
    pub fn new(
        on_device: impl FnMut(&Device) -> Option<OutputSettings> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, OutputError> {
        Self::with_host(SystemHost::new, on_device, on_event)
    }

    /// `host` is called on the engine's thread, and the host stays there.
    pub fn with_host<H: Host + 'static>(
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        on_device: impl FnMut(&Device) -> Option<OutputSettings> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, OutputError> {
        Self::with_time(Arc::new(RealTime), host, on_device, on_event)
    }

    /// Creates an engine for a test that controls the time. The host must let the
    /// time pass that it takes to play what it renders.
    #[cfg(feature = "testing")]
    pub fn with_test_time<H: Host + 'static>(
        time: Arc<crate::TestTime>,
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        on_device: impl FnMut(&Device) -> Option<OutputSettings> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, OutputError> {
        Self::with_time(time, host, on_device, on_event)
    }

    /// The receiver gets a message once the engine has processed all calls made
    /// so far and everything the output has played, and has sent the events.
    #[cfg(feature = "testing")]
    pub fn settled(&self) -> Receiver<()> {
        let (settled, is_settled) = channel();
        self.send(Message::Settle(settled));
        is_settled
    }

    fn with_time<H: Host + 'static>(
        time: Arc<dyn Time>,
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        on_device: impl FnMut(&Device) -> Option<OutputSettings> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, OutputError> {
        let (orders, inbox) = channel();
        let shared = Arc::new(Shared::new(time));
        let status = Arc::new(Mutex::new(Status::default()));
        let (ready, is_ready) = channel();

        let run = {
            let (orders, shared, status) = (orders.clone(), shared.clone(), status.clone());
            move || {
                let host = match host() {
                    Ok(host) => host,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let mut control = Control {
                    host: Box::new(host),
                    on_device: Box::new(on_device),
                    on_event: Box::new(on_event),
                    orders,
                    shared,
                    status,
                    devices: Vec::new(),
                    chosen: None,
                    set_up: None,
                    output: None,
                    outputs: 0,
                    lost_chosen: false,
                    current: None,
                    next: None,
                    received: None,
                    sought: None,
                    preview: None,
                    leaving: Vec::new(),
                    playing: false,
                    equalizer: Equalizer::default(),
                    target: None,
                    last_key: 0,
                    last_serial: 0,
                    last_cut: 0,
                    state: State::Stopped,
                    listener: None,
                    listens_on: None,
                    detector: Detector::default(),
                    program: None,
                    timers: Timers::default(),
                    retries: 0,
                };
                control.watch();
                let _ = ready.send(Ok(()));
                control.run(&inbox);
            }
        };
        let failure = |error: io::Error| OutputError(error.to_string().into());
        let thread = thread::Builder::new()
            .name("lapis-audio engine".into())
            .spawn(run)
            .map_err(failure)?;
        is_ready
            .recv()
            .map_err(|_| OutputError("the engine did not start".into()))??;
        Ok(Self {
            orders,
            shared,
            status,
            thread: Some(thread),
        })
    }

    /// Plays this track instead of the current and the next one. With a
    /// crossfade, the old track keeps playing until the new one is ready.
    pub fn play(&self, track: Track, crossfade: Option<Crossfade>) {
        lock(&self.status).asked = Some(track.id);
        self.send(Message::Play(track, crossfade));
    }

    /// Like [`Engine::play`], but the track stays silent until
    /// [`Engine::resume`].
    pub fn load(&self, track: Track) {
        lock(&self.status).asked = Some(track.id);
        self.send(Message::Load(track));
    }

    /// Sets the track after the current one and starts to load it. Without a
    /// crossfade, it follows without a gap. The next track can be changed until
    /// it starts. If the current track has already ended, it starts immediately.
    pub fn set_next(&self, next: Option<(Track, Option<Crossfade>)>) {
        self.send(Message::SetNext(next));
    }

    pub fn pause(&self) {
        self.send(Message::Pause(Pace::Quick));
    }

    pub fn resume(&self) {
        self.send(Message::Resume(Pace::Quick));
    }

    /// Pauses at once, but the music takes a second to fade out.
    pub fn fade_out(&self) {
        self.send(Message::Pause(Pace::Slow));
    }

    /// Resumes with a fade.
    pub fn fade_in(&self) {
        self.send(Message::Resume(Pace::Slow));
    }

    /// Stops playback and unloads all tracks. A [preview](Self::play_preview)
    /// continues.
    pub fn stop(&self) {
        self.send(Message::Stop);
    }

    /// Seeks to a position in the current track.
    pub fn seek(&self, to: Duration) {
        {
            let mut status = lock(&self.status);
            let current = status.current.map(|current| current.track);
            status.sought = status.asked.or(current).map(|track| (track, to));
        }
        self.send(Message::Seek(to));
    }

    /// Previews a track. The others keep their state: once the preview is ready,
    /// the current track fades out and stops where it is. When the preview ends for
    /// any reason, the current track fades in again and continues from there. The
    /// preview has its own events and its own position, and always plays at normal
    /// speed.
    pub fn play_preview(&self, track: Track) {
        self.send(Message::PlayPreview(track));
    }

    pub fn seek_preview(&self, to: Duration) {
        self.send(Message::SeekPreview(to));
    }

    /// Pauses or resumes the preview. While it is paused, the other tracks stay
    /// silent.
    pub fn pause_preview(&self, is_paused: bool) {
        self.send(Message::PausePreview(is_paused));
    }

    /// Ends the preview without an event.
    pub fn end_preview(&self) {
        self.send(Message::EndPreview);
    }

    /// Returns the position in the previewed track.
    pub fn preview_position(&self) -> Option<Position> {
        lock(&self.status).preview_position(&self.shared)
    }

    /// Sets the volume as an amplitude from 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        let volume = if volume.is_nan() { 0.0 } else { volume };
        self.shared.set_volume(volume.clamp(0.0, 1.0));
    }

    /// Multiplies the volume by a factor from 0 to 1. Unlike the volume, it stays
    /// the same when another device is used.
    pub fn set_dimming(&self, level: f32) {
        self.shared.set_dimming(level.clamp(0.0, 1.0));
    }

    /// Sets whether the caller lowers or pauses the music for other programs.
    /// Windows then does not lower it during calls, which it does by default. If
    /// an output is open, it is opened again.
    pub fn set_own_ducking(&self, is_own: bool) {
        self.send(Message::OwnDucking(is_own));
    }

    /// Starts or stops listening for other programs that play sound, reported as
    /// [`Event::Program`]. Only those on the device that is used for the music
    /// count, and calls on any device.
    pub fn listen(&self, listens: bool) {
        self.send(Message::Listen(listens));
    }

    /// Disregards the programs that play sound now until they are quiet. Can be
    /// called just before [`listen`](Self::listen).
    pub fn accept_programs(&self) {
        self.send(Message::AcceptPrograms);
    }

    /// Never reports programs with these [file names](Program::file).
    pub fn ignore_programs(&self, files: Arc<[Arc<str>]>) {
        self.send(Message::IgnorePrograms(files));
    }

    /// Sets the playback speed from [`MIN_SPEED`] to [`MAX_SPEED`] without
    /// changing the pitch. It applies to all tracks. Positions, durations and
    /// crossfade lengths still refer to normal speed.
    pub fn set_speed(&self, speed: f32) {
        let speed = if speed.is_nan() { 1.0 } else { speed };
        self.shared.set_speed(speed.clamp(MIN_SPEED, MAX_SPEED));
        self.send(Message::Speed);
    }

    pub fn set_equalizer(&self, equalizer: Equalizer) {
        self.send(Message::Equalizer(equalizer));
    }

    /// Normalizes all tracks with a known loudness to `target`, in LUFS. With
    /// `None`, tracks play unchanged, up to full scale.
    pub fn set_normalization(&self, target: Option<f32>) {
        self.send(Message::Normalize(target));
    }

    /// Sets the loudness of a track when it becomes known or is updated. If the
    /// track is audible, its gain changes slowly. Does nothing if the engine
    /// does not have the track.
    pub fn set_loudness(&self, track: TrackId, loudness: Option<Loudness>) {
        self.send(Message::Loudness(track, loudness));
    }

    /// Plays on this device whenever it is available. `None` follows the default
    /// device of the system.
    pub fn select_device(&self, device: Option<DeviceId>) {
        self.send(Message::Select(device));
    }

    pub fn devices(&self) -> Vec<Device> {
        lock(&self.status).devices.clone()
    }

    /// Returns the position in the current track, or `None` if there is none.
    pub fn position(&self) -> Option<Position> {
        lock(&self.status).position(&self.shared)
    }

    pub fn stats(&self) -> Stats {
        Stats {
            starved: self.shared.starved.load(Ordering::Relaxed),
            underruns: self.shared.underruns.load(Ordering::Relaxed),
        }
    }

    fn send(&self, message: Message) {
        // The engine's thread keeps running until `self` is dropped.
        let _ = self.orders.send(message);
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.send(Message::Quit);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Ignores poisoning, because the status is valid at any time.
fn lock(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Loaded {
    /// Unlike the id, this is unique for every loaded track.
    key: u64,
    id: TrackId,
    deck: Deck,
    loudness: Option<Loudness>,
    joins: bool,
    /// The crossfade from the previous track into this one.
    crossfade: Option<Crossfade>,
    /// Known once the track is open.
    format: Option<Format>,
    /// The position where its voice starts or will start.
    at: Duration,
    /// The voice that plays this track.
    serial: Option<u64>,
    /// The renderer has data for that voice.
    flowing: bool,
    /// `Event::Started` was sent.
    announced: bool,
    /// The error that stopped the decoder. The audio decoded before it still
    /// plays.
    failure: Option<Error>,
    /// All decoded audio has been played, but the error that stopped the decoder
    /// has not arrived yet.
    broken: bool,
}

impl Loaded {
    fn duration(&self) -> Option<Duration> {
        self.format.as_ref().and_then(|format| format.duration)
    }

    fn place(&self) -> Place {
        Place {
            track: self.id,
            serial: self.serial,
            at: self.at,
            duration: self.duration(),
        }
    }

    fn silence(&mut self) {
        self.serial = None;
        self.flowing = false;
    }
}

/// The track of [`Engine::play_preview`].
struct Preview {
    loaded: Loaded,
    is_paused: bool,
    /// The other tracks are silent because of it.
    is_held: bool,
}

/// An open output with the renderer that feeds it.
struct Output {
    _stream: Box<dyn Stream>,
    number: u64,
    opened: Instant,
    device: Device,
    rate: u32,
    lines: EngineLines,
}

/// The engine's ends of `Lines`.
struct EngineLines {
    commands: Producer<Command>,
    notices: Consumer<Notice>,
    retired: Consumer<Voice>,
}

#[derive(Default)]
struct Timers {
    /// When to close the unused output.
    idle: Option<Instant>,
    /// When to list the devices again.
    devices: Option<Instant>,
    /// When to try to open an output again.
    retry: Option<Instant>,
    /// When to check the other programs again.
    programs: Option<Instant>,
}

type OnDevice = Box<dyn FnMut(&Device) -> Option<OutputSettings>>;

struct Control {
    host: Box<dyn Host>,
    on_device: OnDevice,
    on_event: Box<dyn FnMut(Event)>,
    orders: Sender<Message>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
    devices: Vec<Device>,
    /// The device the user selected, whether or not it is available.
    chosen: Option<DeviceId>,
    /// The device that `on_device` was last called with.
    set_up: Option<DeviceId>,
    output: Option<Output>,
    outputs: u64,
    /// The output that was lost was on the selected device.
    lost_chosen: bool,
    current: Option<Loaded>,
    next: Option<Loaded>,
    /// The last track that was received.
    received: Option<TrackId>,
    /// The last seek that was processed.
    sought: Option<Duration>,
    preview: Option<Preview>,
    /// Tracks that are still fading out.
    leaving: Vec<Loaded>,
    playing: bool,
    equalizer: Equalizer,
    /// Target of the loudness normalization in LUFS.
    target: Option<f32>,
    last_key: u64,
    last_serial: u64,
    /// Voices up to this one have been replaced. Late notices from them are
    /// ignored.
    last_cut: u64,
    state: State,
    /// Only while listening.
    listener: Option<Box<dyn Listener>>,
    /// The device that it listens to.
    listens_on: Option<DeviceId>,
    detector: Detector,
    /// The last reported program.
    program: Option<Program>,
    timers: Timers,
    retries: u32,
}

impl Control {
    fn watch(&mut self) {
        let orders = self.orders.clone();
        self.host.watch(Box::new(move || {
            let _ = orders.send(Message::DevicesChanged);
        }));
        self.list_devices();
    }

    fn run(&mut self, inbox: &Receiver<Message>) {
        loop {
            match self.shared.time().receive(inbox, self.patience()) {
                Ok(Message::Quit) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(message) => self.handle(message),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.listen();
            self.check_timers();
            self.publish();
        }
    }

    /// Returns how long to wait for the next message. `None` means no timeout.
    fn patience(&self) -> Option<Duration> {
        let timers = [
            self.timers.idle,
            self.timers.devices,
            self.timers.retry,
            self.timers.programs,
        ];
        let due = timers.into_iter().flatten().min();
        let now = self.shared.time().now();
        let due = due.map(|due| due.saturating_duration_since(now));
        let poll = self.output.as_ref().map(|_| POLL);
        due.into_iter().chain(poll).min()
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Play(track, crossfade) => {
                self.received = Some(track.id);
                self.play(track, crossfade);
            }
            Message::Load(track) => {
                self.received = Some(track.id);
                self.load_paused(track);
            }
            Message::SetNext(next) => self.set_next(next),
            Message::Pause(pace) => self.pause(pace),
            Message::Resume(pace) => self.resume(pace),
            Message::Stop => self.stop(),
            Message::Seek(to) => {
                self.seek(to);
                self.sought = Some(to);
            }
            Message::PlayPreview(track) => self.play_preview(track),
            Message::SeekPreview(to) => self.seek_preview(to),
            Message::PausePreview(is_paused) => self.pause_preview(is_paused),
            Message::EndPreview => self.end_preview(),
            Message::Equalizer(equalizer) => {
                self.equalizer = equalizer;
                if let Some(output) = &self.output {
                    let tuning = Tuning::new(&equalizer, output.rate);
                    self.command(Command::Equalizer(tuning));
                }
            }
            Message::Normalize(target) => {
                self.target = target;
                self.command(Command::Ceiling(self.ceiling()));
                self.adjust(Pace::Quick, |_| true);
            }
            Message::Loudness(track, loudness) => {
                let loaded = [self.current.as_mut(), self.next.as_mut()];
                let preview = self.preview.as_mut().map(|preview| &mut preview.loaded);
                for loaded in loaded.into_iter().chain([preview]).flatten() {
                    if loaded.id == track {
                        loaded.loudness = loudness;
                    }
                }
                self.adjust(Pace::Slow, |loaded| loaded.id == track);
            }
            Message::Speed => {
                let tracks = self.current.iter().chain(&self.next).chain(&self.leaving);
                for loaded in tracks {
                    loaded.deck.hurry();
                }
            }
            Message::Select(device) => {
                self.chosen = device;
                self.follow_devices();
                self.listen_on_device();
            }
            Message::OwnDucking(is_own) => {
                self.host.set_own_ducking(is_own);
                self.reopen_output();
            }
            Message::Listen(listens) => self.set_listening(listens),
            Message::AcceptPrograms => {
                self.detector.accept(self.shared.time().now());
                self.report_program();
            }
            Message::IgnorePrograms(files) => {
                self.detector.ignore(files);
                self.report_program();
            }
            Message::ProgramsChanged => {
                if self.listener.is_some() {
                    self.timers.programs = Some(self.shared.time().now());
                }
            }
            Message::Deck(key, event) => self.deck_event(key, event),
            Message::DevicesChanged => {
                let due = self.shared.time().now() + SETTLE;
                self.timers.devices.get_or_insert(due);
            }
            Message::OutputLost(number) => {
                if self
                    .output
                    .as_ref()
                    .is_some_and(|output| output.number == number)
                {
                    self.output_lost();
                }
            }
            #[cfg(feature = "testing")]
            Message::Settle(settled) => {
                self.listen();
                self.check_timers();
                self.publish();
                let _ = settled.send(());
            }
            Message::Quit => {}
        }
    }

    // Tracks.

    fn load(&mut self, track: Track, crossfade: Option<Crossfade>) -> Option<Loaded> {
        let (id, at) = (track.id, track.from);
        self.open(track, crossfade)
            .inspect_err(|error| {
                let (track, error) = (id, error.clone());
                (self.on_event)(Event::Failed { track, error, at });
            })
            .ok()
    }

    fn open(&mut self, track: Track, crossfade: Option<Crossfade>) -> Result<Loaded, Error> {
        self.last_key += 1;
        let key = self.last_key;
        let orders = self.orders.clone();
        let report = move |event| {
            let _ = orders.send(Message::Deck(key, event));
        };
        let deck = Deck::open(track.source, track.part, report)?;
        Ok(Loaded {
            key,
            id: track.id,
            deck,
            loudness: track.loudness,
            joins: track.joins,
            crossfade: crossfade.filter(|crossfade| !crossfade.duration.is_zero()),
            format: None,
            at: track.from,
            serial: None,
            flowing: false,
            announced: false,
            failure: None,
            broken: false,
        })
    }

    fn play(&mut self, track: Track, crossfade: Option<Crossfade>) {
        let audible = self.playing && self.output.is_some();
        self.next = None;
        let old = self.current.take();
        self.current = self.load(track, crossfade);
        if self.current.is_none() {
            return self.stop();
        }
        self.playing = true;
        self.retries = 0;

        let fades = self
            .current
            .as_ref()
            .is_some_and(|new| new.crossfade.is_some());
        if audible && fades {
            self.command(Command::Next(None));
            // All voices that are still playing give way to the new one.
            self.last_cut = self.last_serial;
            // If the old track has not started yet, the renderer is still
            // playing the one before it, which is already in `leaving`.
            self.leaving.extend(old.filter(|old| old.flowing));
        } else {
            self.command(Command::Cut(None));
            self.command(Command::Resume(Pace::Quick));
        }
    }

    fn load_paused(&mut self, track: Track) {
        self.next = None;
        self.playing = false;
        self.command(Command::Cut(None));
        self.command(Command::Pause(Pace::Quick));
        self.current = self.load(track, None);
    }

    fn set_next(&mut self, next: Option<(Track, Option<Crossfade>)>) {
        if self.next.take().is_some_and(|old| old.serial.is_some()) {
            self.command(Command::Next(None));
            if let Some(current) = &self.current {
                current.deck.end_alone();
            }
        }
        self.next = next.and_then(|(track, crossfade)| self.load(track, crossfade));
        if self.playing && self.current.is_none() {
            // The current track ended before this message arrived.
            self.go_on();
        }
    }

    fn stop(&mut self) {
        self.current = None;
        self.next = None;
        self.playing = false;
        self.command(Command::Cut(None));
    }

    fn pause(&mut self, pace: Pace) {
        if self.playing {
            self.playing = false;
            self.command(Command::Pause(pace));
        }
    }

    fn resume(&mut self, pace: Pace) {
        if self.playing || self.current.is_none() && self.next.is_none() {
            return;
        }
        self.playing = true;
        self.retries = 0;
        if pace == Pace::Slow {
            // A new output would otherwise start at full volume.
            self.open_output();
        }
        self.command(Command::Resume(pace));
        if self.current.is_none() {
            self.go_on();
        } else if self
            .current
            .as_ref()
            .is_some_and(|current| current.serial.is_none())
        {
            self.start_current();
        }
    }

    fn seek(&mut self, to: Duration) {
        let Some(current) = &mut self.current else {
            return;
        };
        current.at = current.duration().map_or(to, |duration| to.min(duration));
        if current.serial.is_some() {
            current.silence();
            // This is not a new start, so there is nothing to fade from.
            current.crossfade = None;
            self.start_current();
        }
    }

    // The preview.

    fn play_preview(&mut self, track: Track) {
        self.end_preview();
        let id = track.id;
        match self.open(track, None) {
            Ok(loaded) => {
                self.preview = Some(Preview {
                    loaded,
                    is_paused: false,
                    is_held: false,
                });
            }
            Err(error) => self.emit(Event::Preview(id, PreviewEvent::Failed(error))),
        }
    }

    /// Whether there is a track that is supposed to be audible.
    fn plays_preview(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|preview| !preview.is_paused)
    }

    /// Starts a voice for the track at its `at`, once the track is open.
    fn start_preview(&mut self) {
        if self
            .preview
            .as_ref()
            .is_none_or(|preview| preview.is_paused || preview.loaded.format.is_none())
        {
            return;
        }
        let had_output = self.output.is_some();
        if !self.open_output() {
            // Unless opening it is tried again.
            if self.timers.retry.is_none() {
                self.break_off_preview(PreviewEvent::NoOutput);
            }
            return;
        }
        let Some(mut preview) = self.preview.take() else {
            return;
        };
        preview.loaded.failure = None;
        preview.loaded.broken = false;
        let voice = self.voice(&mut preview.loaded, None);
        self.preview = Some(preview);
        self.command(Command::Preview(voice));
        if !had_output && self.playing {
            // It was waiting for an output as well.
            self.start_current();
        }
    }

    fn seek_preview(&mut self, to: Duration) {
        let Some(Preview { loaded, .. }) = &mut self.preview else {
            return;
        };
        loaded.at = loaded.duration().map_or(to, |duration| to.min(duration));
        if loaded.serial.is_some() {
            loaded.silence();
            self.start_preview();
        }
    }

    fn pause_preview(&mut self, is_paused: bool) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        preview.is_paused = is_paused;
        if is_paused || preview.loaded.serial.is_some() {
            self.command(Command::PausePreview(is_paused));
        } else {
            self.start_preview();
        }
    }

    fn end_preview(&mut self) {
        if let Some(Preview { loaded, .. }) = self.preview.take() {
            // It still fades out.
            self.leaving.extend(Some(loaded).filter(|it| it.flowing));
            self.command(Command::EndPreview);
        }
    }

    fn break_off_preview(&mut self, why: PreviewEvent) {
        if let Some(preview) = &self.preview {
            let id = preview.loaded.id;
            self.end_preview();
            self.emit(Event::Preview(id, why));
        }
    }

    fn preview_deck_event(&mut self, event: DeckEvent) {
        let Some(Preview { loaded, .. }) = &mut self.preview else {
            return;
        };
        match event {
            DeckEvent::Opened(format) => {
                if let Some(duration) = format.duration {
                    loaded.at = loaded.at.min(duration);
                }
                loaded.format = Some(format);
                self.start_preview();
            }
            DeckEvent::Failed { serial, error } => {
                if serial.is_some() && serial != loaded.serial {
                    return;
                }
                if serial.is_none() || loaded.broken {
                    self.break_off_preview(PreviewEvent::Failed(error));
                } else {
                    // The audio decoded before the error plays to the end first.
                    loaded.failure = Some(error);
                }
            }
        }
    }

    fn preview_notice(&mut self, serial: u64, notice: PreviewNotice) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        let loaded = &mut preview.loaded;
        if loaded.serial != Some(serial) {
            return;
        }
        let id = loaded.id;
        match notice {
            PreviewNotice::Flowing => {
                preview.is_held = true;
                loaded.flowing = true;
                self.emit(Event::Preview(id, PreviewEvent::Playing));
            }
            PreviewNotice::Starved => {
                loaded.flowing = false;
                self.emit(Event::Preview(id, PreviewEvent::Loading));
            }
            PreviewNotice::Ended => {
                self.preview = None;
                self.emit(Event::Preview(id, PreviewEvent::Ended));
            }
            PreviewNotice::Broken => {
                loaded.broken = true;
                if let Some(error) = loaded.failure.take() {
                    self.break_off_preview(PreviewEvent::Failed(error));
                }
            }
        }
    }

    /// Sends the updated gain of the selected tracks to their voices.
    fn adjust(&mut self, pace: Pace, which: impl Fn(&Loaded) -> bool) {
        let preview = self.preview.as_ref().map(|preview| &preview.loaded);
        let loaded = [self.current.as_ref(), self.next.as_ref(), preview];
        let gains = loaded.map(|loaded| {
            let loaded = loaded.filter(|loaded| which(loaded))?;
            Some((loaded.serial?, self.gain(loaded)))
        });
        for (serial, gain) in gains.into_iter().flatten() {
            self.command(Command::Gain { serial, gain, pace });
        }
    }

    /// Returns the maximum output amplitude.
    fn ceiling(&self) -> f32 {
        self.target.map_or(1.0, |_| amplitude(CEILING))
    }

    fn gain(&self, loaded: &Loaded) -> f32 {
        match (loaded.loudness, self.target) {
            (Some(loudness), Some(target)) => amplitude(loudness.correction(target)),
            _ => 1.0,
        }
    }

    fn deck_event(&mut self, key: u64, event: DeckEvent) {
        if self.preview.as_ref().is_some_and(|it| it.loaded.key == key) {
            return self.preview_deck_event(event);
        }
        let find = |slot: &Option<Loaded>| slot.as_ref().is_some_and(|loaded| loaded.key == key);
        let (is_current, is_next) = (find(&self.current), find(&self.next));
        let Some(loaded) = (if is_current {
            self.current.as_mut()
        } else {
            self.next.as_mut().filter(|_| is_next)
        }) else {
            // The track was replaced in the meantime.
            return;
        };
        let (track, at) = (loaded.id, loaded.at);
        match event {
            DeckEvent::Opened(format) => {
                if let Some(duration) = format.duration {
                    loaded.at = loaded.at.min(duration);
                }
                loaded.format = Some(format.clone());
                self.emit(Event::Opened { track, format });
                if is_current {
                    if self.playing {
                        self.start_current();
                    }
                } else {
                    self.attach_next();
                }
            }
            DeckEvent::Failed { serial, error } => {
                if serial.is_some() && serial != loaded.serial {
                    return;
                }
                if is_next {
                    let attached = loaded.serial.is_some();
                    self.next = None;
                    if attached {
                        self.command(Command::Next(None));
                        if let Some(current) = &self.current {
                            current.deck.end_alone();
                        }
                    }
                    self.emit(Event::Failed { track, error, at });
                } else if serial.is_none() || loaded.broken {
                    self.break_off(error);
                } else {
                    // The audio decoded before the error plays to the end first.
                    loaded.failure = Some(error);
                }
            }
        }
    }

    /// Starts a voice for the current track at `at`.
    fn start_current(&mut self) {
        if self
            .current
            .as_ref()
            .is_none_or(|current| current.format.is_none())
            || !self.open_output()
        {
            return;
        }
        let Some(mut current) = self.current.take() else {
            return;
        };
        current.failure = None;
        current.broken = false;
        let voice = self.voice(&mut current, None);
        let entry = current.crossfade.and_then(|crossfade| {
            let frames = self.crossfade_frames(&crossfade, &[&current]);
            (!self.leaving.is_empty()).then_some(Entry::FadeNow {
                curve: crossfade.curve,
                frames,
            })
        });
        self.current = Some(current);
        self.command(match entry {
            Some(how) => Command::Next(Some(Next { voice, how })),
            None => Command::Cut(Some(voice)),
        });
        if let Some(next) = &mut self.next {
            // Its voice was removed together with the old one. It is attached
            // again when the new voice is running.
            next.silence();
        }
    }

    /// Queues the next track after the current one, once both are ready.
    fn attach_next(&mut self) {
        let running = |current: &Loaded| current.flowing || current.announced;
        if !self
            .current
            .as_ref()
            .is_some_and(|current| running(current) && current.serial.is_some())
            || self.output.is_none()
        {
            return;
        }
        let Some(mut next) = self.next.take() else {
            return;
        };
        let Some(current) = self
            .current
            .as_ref()
            .filter(|_| next.format.is_some() && next.serial.is_none())
        else {
            self.next = Some(next);
            return;
        };
        let (how, seam) = match next.crossfade {
            Some(crossfade) => {
                let frames = self.crossfade_frames(&crossfade, &[current, &next]);
                let curve = crossfade.curve;
                (Entry::FadeAtEnd { curve, frames }, None)
            }
            // A seam only makes sense if the next track starts at its beginning.
            None => {
                let from_start = next.at.is_zero();
                let seam = from_start.then(|| current.deck.continue_with()).flatten();
                let how = Entry::Splice {
                    seam: seam.is_some(),
                    joins: next.joins,
                };
                (how, seam)
            }
        };
        let voice = self.voice(&mut next, seam);
        self.next = Some(next);
        self.command(Command::Next(Some(Next { voice, how })));
    }

    /// Returns the length of a crossfade in frames. It is at most half of either
    /// track, so that each is also heard on its own.
    fn crossfade_frames(&self, crossfade: &Crossfade, tracks: &[&Loaded]) -> u32 {
        let halves = tracks
            .iter()
            .filter_map(|track| Some(track.duration()? / 2));
        let duration = halves.fold(crossfade.duration.min(MAX_CROSSFADE), Duration::min);
        let rate = self.output.as_ref().map_or(0, |output| output.rate);
        (duration.as_secs_f64() * f64::from(rate)) as u32
    }

    fn voice(&mut self, loaded: &mut Loaded, after: Option<Arc<crate::deck::Seam>>) -> Voice {
        self.last_serial += 1;
        let serial = self.last_serial;
        let rate = self.output.as_ref().map_or(0, |output| output.rate);
        let (ring, samples) = RingBuffer::new(2 * rate as usize * RING.as_secs() as usize);
        let feed = Arc::new(Feed::new());
        loaded.serial = Some(serial);
        loaded.flowing = false;
        loaded.deck.start(Job {
            serial,
            from: loaded.at,
            rate,
            ring,
            feed: feed.clone(),
            shared: self.shared.clone(),
            after,
        });
        Voice::new(
            serial,
            samples,
            feed,
            self.gain(loaded),
            loaded.at.as_nanos() as u64,
            (rate / HEAD_START) as usize,
        )
    }

    /// Replaces the current track, which has ended, with the next one.
    fn go_on(&mut self) {
        self.current = self.next.take();
        let Some(current) = &mut self.current else {
            // The track that a crossfade was meant to start from may still be
            // playing.
            self.command(Command::Cut(None));
            return;
        };
        if current.serial.is_none() {
            current.crossfade = None;
            if self.playing {
                self.start_current();
            }
        }
    }

    // The renderer.

    fn command(&mut self, command: Command) {
        if matches!(command, Command::Cut(_)) {
            self.last_cut = self.last_serial;
        }
        let Some(output) = &mut self.output else {
            return;
        };
        if output.lines.commands.push(command).is_err() {
            // The output thread has not taken any commands for a long time.
            self.output_lost();
        }
    }

    /// Processes the notices and retired voices from the output thread.
    fn listen(&mut self) {
        while let Some(notice) = self
            .output
            .as_mut()
            .and_then(|output| output.lines.notices.pop().ok())
        {
            self.notice(notice);
        }
        while let Some(voice) = self
            .output
            .as_mut()
            .and_then(|output| output.lines.retired.pop().ok())
        {
            self.leaving
                .retain(|loaded| loaded.serial != Some(voice.serial));
        }
    }

    fn notice(&mut self, notice: Notice) {
        let is = |slot: &Option<Loaded>, serial| {
            slot.as_ref()
                .is_some_and(|loaded| loaded.serial == Some(serial))
        };
        match notice {
            Notice::Started(serial) if is(&self.current, serial) || is(&self.next, serial) => {
                if is(&self.next, serial) {
                    // It started to fade in before the current one ended.
                    let old = std::mem::replace(&mut self.current, self.next.take());
                    if let Some(old) = old {
                        self.emit(Event::Finished(old.id));
                        self.leaving.push(old);
                    }
                }
                if is(&self.current, serial)
                    && let Some(current) = &mut self.current
                {
                    current.flowing = true;
                    let track = current.id;
                    if !std::mem::replace(&mut current.announced, true) {
                        self.emit(Event::Started(track));
                    }
                    self.attach_next();
                }
            }
            Notice::Ended(serial) if is(&self.current, serial) => {
                if let Some(old) = self.current.take() {
                    self.emit(Event::Finished(old.id));
                }
                self.go_on();
            }
            Notice::Broken(serial) if is(&self.current, serial) => {
                if let Some(current) = &mut self.current {
                    current.broken = true;
                    if let Some(error) = current.failure.take() {
                        self.break_off(error);
                    }
                }
            }
            Notice::Starved(serial) | Notice::Flowing(serial) if is(&self.current, serial) => {
                if let Some(current) = &mut self.current {
                    current.flowing = notice == Notice::Flowing(serial);
                }
            }
            Notice::Started(serial) if serial > self.last_cut => self.withdraw(serial),
            Notice::Preview(serial, notice) => self.preview_notice(serial, notice),
            _ => {}
        }
    }

    /// Handles a voice that has started although its track is no longer the next
    /// one. The track was removed before the notice arrived here.
    fn withdraw(&mut self, serial: u64) {
        self.command(Command::Withdraw(serial));
        let is_fading = self
            .current
            .as_ref()
            .and_then(|current| current.serial)
            .is_some_and(|own| own < serial);
        if !is_fading {
            // The previous track had ended, and `current` is already correct.
            return;
        }
        if let Some(old) = self.current.take() {
            self.emit(Event::Finished(old.id));
            self.leaving.push(old);
        }
        self.current = self.next.take();
        if self.playing
            && self
                .current
                .as_ref()
                .is_some_and(|current| current.serial.is_none())
        {
            self.start_current();
        }
    }

    /// Stops playback because the current track failed.
    fn break_off(&mut self, error: Error) {
        let Some(current) = &self.current else {
            return;
        };
        let track = current.id;
        let heard = lock(&self.status).position(&self.shared);
        let at = heard
            .filter(|heard| heard.track == track && current.serial.is_some())
            .map_or(current.at, |heard| heard.at);
        self.stop();
        self.emit(Event::Failed { track, error, at });
    }

    // The output.

    /// Returns the device to play on: the selected one if it is available, or
    /// the default device.
    fn wanted(&self) -> Option<&Device> {
        self.chosen_device()
            .or_else(|| self.devices.iter().find(|device| device.is_default))
    }

    fn chosen_device(&self) -> Option<&Device> {
        let chosen = self.chosen.as_ref()?;
        self.devices.iter().find(|device| &device.id == chosen)
    }

    /// Applies the settings for the device to play on, if it has changed. Must
    /// not be called while the output for the previous device is open.
    fn set_up_device(&mut self) {
        let Some(device) = self.wanted() else {
            return;
        };
        if self.set_up.as_ref() == Some(&device.id) {
            return;
        }
        let device = device.clone();
        if let Some(settings) = (self.on_device)(&device) {
            self.shared.set_volume(settings.volume.clamp(0.0, 1.0));
            self.equalizer = settings.equalizer;
        }
        self.set_up = Some(device.id);
    }

    /// Opens an output if there is none. Returns false if that is not possible
    /// right now.
    fn open_output(&mut self) -> bool {
        if self.output.is_some() {
            return true;
        }
        self.set_up_device();
        let Some(device) = self.wanted().cloned() else {
            self.timers.retry = None;
            return false;
        };
        self.outputs += 1;
        let number = self.outputs;
        let orders = self.orders.clone();
        let lost = Box::new(move || {
            let _ = orders.send(Message::OutputLost(number));
        });
        let (shared, equalizer) = (self.shared.clone(), self.equalizer);
        let ceiling = self.ceiling();
        let mut made = None;
        let make = Box::new(|rate| {
            let (commands, command_queue) = RingBuffer::new(64);
            let (notice_queue, notices) = RingBuffer::new(256);
            let (retired_queue, retired) = RingBuffer::new(256);
            made = Some((
                rate,
                EngineLines {
                    commands,
                    notices,
                    retired,
                },
            ));
            let lines = Lines {
                commands: command_queue,
                notices: notice_queue,
                retired: retired_queue,
            };
            let tuning = Tuning::new(&equalizer, rate);
            Renderer::new(rate, shared, &tuning, ceiling, lines)
        });
        // cpal can panic if the device disappears at the wrong moment. That
        // would end the engine's thread, and nothing would work any more.
        let host = &mut self.host;
        let opened = panic::catch_unwind(AssertUnwindSafe(|| host.open(&device.id, make, lost)));
        let opened = opened.unwrap_or_else(|_| Err(OutputError("the audio host crashed".into())));
        match (opened, made) {
            (Ok(stream), Some((rate, lines))) => {
                self.output = Some(Output {
                    _stream: stream,
                    number,
                    opened: self.shared.time().now(),
                    device: device.clone(),
                    rate,
                    lines,
                });
                self.lost_chosen = false;
                self.timers.retry = None;
                self.listen_on_device();
                self.emit(Event::Output(Some(device)));
                true
            }
            (Ok(_), None) => {
                self.emit(Event::OutputFailed(OutputError(
                    "the host did not create a renderer".into(),
                )));
                false
            }
            (Err(error), _) => {
                self.no_output(error);
                false
            }
        }
    }

    /// Closes the output and saves the positions of the current track and of the
    /// preview.
    fn close_output(&mut self) {
        // The remaining notices are about voices that will not exist any more,
        // but they may change which track is the current one.
        self.listen();
        let at = lock(&self.status).position(&self.shared);
        let preview_at = lock(&self.status).preview_position(&self.shared);
        let Some(output) = self.output.take() else {
            return;
        };
        drop(output);
        self.leaving.clear();
        if let Some(current) = &mut self.current {
            if let Some(position) = at.filter(|at| at.track == current.id) {
                current.at = position.at;
            }
            current.silence();
            current.crossfade = None;
        }
        if let Some(next) = &mut self.next {
            next.silence();
        }
        if let Some(Preview { loaded, .. }) = &mut self.preview {
            if let Some(position) = preview_at.filter(|at| at.track == loaded.id) {
                loaded.at = position.at;
            }
            loaded.silence();
        }
        self.emit(Event::Output(None));
    }

    fn output_lost(&mut self) {
        let Some(output) = &self.output else {
            return;
        };
        let lasted = self.shared.time().now().duration_since(output.opened);
        let is_brief = lasted < BRIEF;
        let device = output.device.id.clone();
        self.lost_chosen = Some(&device) == self.chosen.as_ref();
        self.close_output();
        self.stop_listening();
        self.list_devices();
        if is_brief && self.devices.iter().any(|there| there.id == device) {
            self.no_output(OutputError("it failed right after it was opened".into()));
        } else {
            self.retries = 0;
            self.restore();
        }
    }

    /// Schedules another attempt, or reports the error after too many of them.
    fn no_output(&mut self, error: OutputError) {
        self.retries += 1;
        if self.retries < RETRIES {
            self.timers.retry = Some(self.shared.time().now() + RETRY);
        } else {
            self.timers.retry = None;
            self.break_off_preview(PreviewEvent::NoOutput);
            self.emit(Event::OutputFailed(error));
        }
    }

    /// Whether there is something to play, now or once there is an output.
    fn wants_output(&self) -> bool {
        self.playing || self.plays_preview()
    }

    /// Continues playback after the output was lost.
    fn restore(&mut self) {
        self.list_devices();
        if !self.wants_output() || self.output.is_some() {
            return;
        }
        if self.lost_chosen && self.chosen_device().is_none() {
            self.lost_chosen = false;
            self.timers.retry = None;
            self.break_off_preview(PreviewEvent::NoOutput);
            if std::mem::take(&mut self.playing) {
                self.emit(Event::DeviceLost);
            }
            return;
        }
        self.start_all();
    }

    /// Starts everything again on a new output.
    fn start_all(&mut self) {
        if !self.open_output() {
            // Unless opening it is tried again.
            if self.timers.retry.is_none() {
                self.break_off_preview(PreviewEvent::NoOutput);
            }
            return;
        }
        // Before the current track, which would be heard for a moment otherwise.
        if self.preview.as_ref().is_some_and(|preview| preview.is_held) {
            self.command(Command::Hold);
        }
        self.start_preview();
        if self.playing {
            self.start_current();
        }
    }

    fn list_devices(&mut self) {
        let devices = match self.host.devices() {
            Ok(devices) => devices,
            // The devices have most likely not changed.
            Err(error) => return log::warn!("cannot list the output devices: {error}"),
        };
        if devices != self.devices {
            lock(&self.status).devices.clone_from(&devices);
            self.devices = devices;
            self.emit(Event::Devices);
            self.listen_on_device();
        }
    }

    /// Switches to another device if the current one is no longer the right one.
    fn follow_devices(&mut self) {
        if let Some(output) = &self.output {
            let device = &output.device.id;
            if !self.devices.iter().any(|there| &there.id == device) {
                self.output_lost();
            } else if self.wanted().is_some_and(|wanted| &wanted.id != device) {
                self.reopen_output();
            }
        } else if self.playing {
            self.retries = 0;
            self.restore();
        }
        if self.output.is_none() {
            // Nothing plays, but the volume that the user sees and changes is
            // already the one of the new device.
            self.set_up_device();
        }
    }

    fn reopen_output(&mut self) {
        if self.output.is_some() {
            self.close_output();
            if self.wants_output() {
                self.start_all();
            }
        }
    }

    // Other programs.

    fn set_listening(&mut self, listens: bool) {
        if listens == self.listener.is_some() {
            return;
        }
        if listens {
            let orders = self.orders.clone();
            self.listener = self.host.listener(Box::new(move || {
                let _ = orders.send(Message::ProgramsChanged);
            }));
            self.listen_on_device();
        } else {
            self.listener = None;
            self.listens_on = None;
            self.timers.programs = None;
            self.detector.forget();
            self.report_program();
        }
    }

    /// Listens on the device that the music plays on, or would play on.
    fn listen_on_device(&mut self) {
        let device = self.wanted().map(|device| device.id.clone());
        if let Some(listener) = &mut self.listener
            && device != self.listens_on
        {
            let listens = listener.set_device(device.as_ref());
            self.listens_on = device.filter(|_| listens);
            self.timers.programs = Some(self.shared.time().now());
        }
    }

    /// Must be called when the device may have been disconnected. The listener
    /// would not notice when it is back. Call `listen_on_device` then.
    fn stop_listening(&mut self) {
        if let Some(listener) = &mut self.listener {
            listener.set_device(None);
            self.listens_on = None;
        }
    }

    fn check_programs(&mut self) {
        let Some(listener) = &mut self.listener else {
            return;
        };
        let now = self.shared.time().now();
        let detector = &mut self.detector;
        detector.expire(now);
        let goes_on = listener.poll(&mut |program| detector.hear(program, now));
        // Without a running stream, the next notification is soon enough.
        if goes_on || !detector.is_idle() {
            self.timers.programs = Some(now + LISTEN);
        }
        self.report_program();
    }

    fn report_program(&mut self) {
        let program = self.detector.program();
        if program != self.program.as_ref() {
            self.program = program.cloned();
            self.emit(Event::Program(self.program.clone()));
        }
    }

    // Time.

    fn check_timers(&mut self) {
        let now = self.shared.time().now();
        let mut due = |timer: fn(&mut Timers) -> &mut Option<Instant>| {
            timer(&mut self.timers).take_if(|at| *at <= now).is_some()
        };
        let (idle, devices, retry, programs) = (
            due(|timers| &mut timers.idle),
            due(|timers| &mut timers.devices),
            due(|timers| &mut timers.retry),
            due(|timers| &mut timers.programs),
        );
        if devices {
            // The device may be the same as before, but connected again.
            self.stop_listening();
            self.list_devices();
            self.follow_devices();
            self.listen_on_device();
        }
        if retry {
            self.restore();
        }
        if programs {
            self.check_programs();
        }
        let is_silent = self.current.is_none() && self.leaving.is_empty();
        let is_idle =
            self.output.is_some() && !self.plays_preview() && (!self.playing || is_silent);
        if !is_idle {
            self.timers.idle = None;
        } else if idle {
            self.close_output();
        } else {
            self.timers.idle.get_or_insert(now + IDLE);
        }
    }

    /// Updates the shared status and emits an event if the state has changed.
    fn publish(&mut self) {
        {
            let mut status = lock(&self.status);
            status.current = self.current.as_ref().map(Loaded::place);
            status.next = self.next.as_ref().map(Loaded::place);
            status.preview = self.preview.as_ref().map(|preview| preview.loaded.place());
            if let Some(received) = self.received.take()
                && status.asked == Some(received)
            {
                status.asked = None;
            }
            // There may have been another seek in the meantime.
            if let Some(done) = self.sought.take()
                && status.sought.is_some_and(|(_, to)| to == done)
            {
                status.sought = None;
            }
        }
        let state = match &self.current {
            None => State::Stopped,
            Some(_) if !self.playing => State::Paused,
            Some(current) if current.format.is_some() && self.output.is_none() => State::NoOutput,
            Some(current) if current.flowing => State::Playing,
            Some(_) => State::Loading,
        };
        if state != self.state {
            self.state = state;
            self.emit(Event::State(state));
        }
    }

    fn emit(&mut self, event: Event) {
        (self.on_event)(event);
    }
}

#[cfg(test)]
mod tests;
