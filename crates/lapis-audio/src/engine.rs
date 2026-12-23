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
    ByteSource, Curve, Device, DeviceId, Equalizer, Error, Format, Host, OutputError, Renderer,
    Stream,
    deck::{Deck, DeckEvent, Job, RING},
    output::SystemHost,
    render::{
        Command, Entry, Feed, Lines, MAX_SPEED, MIN_SPEED, Next, Notice, Pace, Shared, Tuning,
        Voice, amplitude,
    },
    time::{RealTime, Time},
};

/// Crossfades are at most this long.
pub const MAX_CROSSFADE: Duration = Duration::from_secs(12);

/// How often the engine looks at what the output thread did.
const POLL: Duration = Duration::from_millis(50);
/// After this long without playing the output is closed, so that the computer
/// can sleep and a headset can switch over.
const IDLE: Duration = Duration::from_secs(5);
/// Changes of devices come in bursts.
const SETTLE: Duration = Duration::from_millis(200);
/// A device that just changed may refuse to open for a moment.
const RETRY: Duration = Duration::from_millis(300);
const RETRIES: u32 = 10;
/// An output that lasts no longer than this did not work.
const BRIEF: Duration = Duration::from_secs(1);
/// Frames a track needs to have before it starts, as part of a second.
const HEAD_START: u32 = 5;
/// The highest sample when the loudness is evened out, in dB. The sound between
/// the samples goes a bit higher, and Windows limits what comes close to full
/// scale once more.
const CEILING: f32 = -1.0;
/// The most that is taken off the peaks of a quiet track to turn it up, in dB.
const LIMITED: f32 = 3.0;
/// The most a track is turned up, in dB. One that is even quieter would be mostly
/// noise.
const MOST_UP: f32 = 12.0;

/// Chosen by whoever loads a track, and not used for another one later.
pub type TrackId = u64;

pub struct Track {
    pub id: TrackId,
    pub source: Arc<dyn ByteSource>,
    /// Positions and durations are those of the part.
    pub part: Part,
    /// Where to start.
    pub from: Duration,
    pub loudness: Option<Loudness>,
    /// The music of the track before goes on in this one. If it follows without
    /// a crossfade, it starts as loud as that one was made, and comes to its own
    /// loudness slowly.
    pub joins: bool,
}

/// What of a file is the track, for files that hold several, like a whole CD.
/// The default is all of it.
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
    /// The highest sample, where 1 is full scale.
    pub peak: Option<f32>,
}

impl Loudness {
    /// The correction, in dB, that brings the track to `target` LUFS. A quiet
    /// track is only turned up as far as its peaks allow: limiting them more
    /// would take away what makes it different from a loud one.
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

#[derive(Debug, Clone)]
pub enum Event {
    State(State),
    /// The track can be decoded.
    Opened {
        track: TrackId,
        format: Format,
    },
    /// The track is the current one from here on. With a crossfade this is
    /// where the fade starts.
    Started(TrackId),
    /// The current track came to its end on its own.
    Finished(TrackId),
    /// The track does not play, or not any further than `at`. If it was the
    /// current one, that is the end of playing, as if by [`Engine::stop`]: the
    /// next one does not start.
    Failed {
        track: TrackId,
        error: Error,
        /// Where it was heard last, or would have started.
        at: Duration,
    },
    /// [`Engine::devices`] has changed.
    Devices,
    /// The device that is played on now.
    Output(Option<Device>),
    /// The chosen device is gone, and playing paused because of it.
    DeviceLost,
    /// No output could be opened. It is tried again when the devices change or
    /// playing is resumed.
    OutputFailed(OutputError),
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
    /// Would play, but there is no output device.
    NoOutput,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub track: TrackId,
    /// What is heard at this moment.
    pub at: Duration,
    pub duration: Option<Duration>,
}

/// Troubles since the engine started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    /// Times the current track had to stop to wait for data.
    pub starved: u32,
    /// Times the device ran out of samples because the output thread was late.
    pub underruns: u32,
}

/// Plays one track after the other. All calls return at once; what comes of
/// them is told through events.
pub struct Engine {
    orders: Sender<Message>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
    thread: Option<JoinHandle<()>>,
}

/// What can be asked for at any time.
#[derive(Default)]
struct Status {
    devices: Vec<Device>,
    current: Option<Place>,
    next: Option<Place>,
    /// Where a track is to go, until the thread has come to it.
    sought: Option<(TrackId, Duration)>,
}

/// Where a track is or will start.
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
            // Until the output has caught up, the start is as good as it gets.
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
}

pub(crate) enum Message {
    Play(Track, Option<Crossfade>),
    SetNext(Option<(Track, Option<Crossfade>)>),
    Pause,
    Resume,
    Stop,
    Seek(Duration),
    Equalizer(Equalizer),
    Normalize(Option<f32>),
    Loudness(TrackId, Option<Loudness>),
    /// It has changed.
    Speed,
    Select(Option<DeviceId>),
    Deck(u64, DeckEvent),
    DevicesChanged,
    /// Of the output with this number.
    OutputLost(u64),
    Quit,
}

impl Engine {
    /// Plays on the sound devices of this computer.
    ///
    /// `on_event` is called on the engine's own thread and must not wait.
    pub fn new(on_event: impl FnMut(Event) + Send + 'static) -> Result<Self, OutputError> {
        Self::with_host(SystemHost::new, on_event)
    }

    /// `host` is called on the engine's thread, where the host then stays.
    pub fn with_host<H: Host + 'static>(
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, OutputError> {
        Self::with_time(Arc::new(RealTime), host, on_event)
    }

    fn with_time<H: Host + 'static>(
        time: Arc<dyn Time>,
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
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
                    on_event: Box::new(on_event),
                    orders,
                    shared,
                    status,
                    devices: Vec::new(),
                    chosen: None,
                    output: None,
                    outputs: 0,
                    lost_chosen: false,
                    current: None,
                    next: None,
                    sought: None,
                    leaving: Vec::new(),
                    playing: false,
                    equalizer: Equalizer::default(),
                    target: None,
                    last_key: 0,
                    last_serial: 0,
                    last_cut: 0,
                    state: State::Stopped,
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

    /// Plays this track instead of whatever plays or is about to. With a
    /// crossfade the old one goes on until the new one is ready.
    pub fn play(&self, track: Track, crossfade: Option<Crossfade>) {
        self.send(Message::Play(track, crossfade));
    }

    /// Says what comes after the current track, and starts to load it. Without
    /// a crossfade it follows without a gap. Can be changed until it starts. If
    /// the current track is over already, this one starts at once.
    pub fn set_next(&self, next: Option<(Track, Option<Crossfade>)>) {
        self.send(Message::SetNext(next));
    }

    pub fn pause(&self) {
        self.send(Message::Pause);
    }

    pub fn resume(&self) {
        self.send(Message::Resume);
    }

    /// Forgets all tracks.
    pub fn stop(&self) {
        self.send(Message::Stop);
    }

    /// Goes to a position in the current track.
    pub fn seek(&self, to: Duration) {
        {
            let mut status = lock(&self.status);
            status.sought = status.current.map(|current| (current.track, to));
        }
        self.send(Message::Seek(to));
    }

    /// Amplitude, from 0 to 1.
    pub fn set_volume(&self, volume: f32) {
        let volume = if volume.is_nan() { 0.0 } else { volume };
        self.shared.set_volume(volume.clamp(0.0, 1.0));
    }

    /// How fast all tracks play, from [`MIN_SPEED`] to [`MAX_SPEED`], at the
    /// same pitch. It stays when the track changes. Positions, durations and
    /// the lengths of crossfades are still those of normal speed.
    pub fn set_speed(&self, speed: f32) {
        let speed = if speed.is_nan() { 1.0 } else { speed };
        self.shared.set_speed(speed.clamp(MIN_SPEED, MAX_SPEED));
        self.send(Message::Speed);
    }

    pub fn set_equalizer(&self, equalizer: Equalizer) {
        self.send(Message::Equalizer(equalizer));
    }

    /// Brings all tracks with a known loudness to this one, in LUFS. `None`
    /// leaves them as they are, up to full scale.
    pub fn set_normalization(&self, target: Option<f32>) {
        self.send(Message::Normalize(target));
    }

    /// Says how loud a track is once that is known, or known better. One that can
    /// be heard changes slowly. Without effect on tracks the engine does not have.
    pub fn set_loudness(&self, track: TrackId, loudness: Option<Loudness>) {
        self.send(Message::Loudness(track, loudness));
    }

    /// Plays on this device whenever it is there. `None` follows the system's
    /// default.
    pub fn select_device(&self, device: Option<DeviceId>) {
        self.send(Message::Select(device));
    }

    pub fn devices(&self) -> Vec<Device> {
        lock(&self.status).devices.clone()
    }

    /// Where the current track is; `None` without one.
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
        // The engine's thread only ends when `self` is dropped.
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

/// The status is replaced as a whole, so it is valid at any time.
fn lock(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A track that was loaded.
struct Loaded {
    /// Unlike the id, never the same for two of them.
    key: u64,
    id: TrackId,
    deck: Deck,
    loudness: Option<Loudness>,
    joins: bool,
    /// How it takes over from the track before.
    crossfade: Option<Crossfade>,
    /// Known once it is open.
    format: Option<Format>,
    /// Where its voice starts, or will.
    at: Duration,
    /// The voice that plays it.
    serial: Option<u64>,
    /// The renderer has data for that voice.
    flowing: bool,
    /// `Event::Started` was sent.
    announced: bool,
    /// Why there is no more to play than what was decoded.
    failure: Option<Error>,
    /// All of that was played, and the reason was not heard of yet.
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

/// An open output with the renderer that feeds it.
struct Output {
    _stream: Box<dyn Stream>,
    number: u64,
    opened: Instant,
    device: Device,
    rate: u32,
    lines: EngineLines,
}

/// The other ends of `Lines`.
struct EngineLines {
    commands: Producer<Command>,
    notices: Consumer<Notice>,
    retired: Consumer<Voice>,
}

#[derive(Default)]
struct Timers {
    /// Close the output that is not used.
    idle: Option<Instant>,
    /// Look at the devices.
    devices: Option<Instant>,
    /// Try to open an output again.
    retry: Option<Instant>,
}

struct Control {
    host: Box<dyn Host>,
    on_event: Box<dyn FnMut(Event)>,
    orders: Sender<Message>,
    shared: Arc<Shared>,
    status: Arc<Mutex<Status>>,
    devices: Vec<Device>,
    /// The device the user wants, whether or not it is there.
    chosen: Option<DeviceId>,
    output: Option<Output>,
    outputs: u64,
    /// The output that broke was on the chosen device.
    lost_chosen: bool,
    current: Option<Loaded>,
    next: Option<Loaded>,
    /// The last seek that was obeyed.
    sought: Option<Duration>,
    /// Tracks that are still fading out.
    leaving: Vec<Loaded>,
    playing: bool,
    equalizer: Equalizer,
    /// Loudness to bring all tracks to.
    target: Option<f32>,
    last_key: u64,
    last_serial: u64,
    /// Voices up to this one are out of the way, whatever is heard of them.
    last_cut: u64,
    state: State,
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

    /// How long to wait for the next message; forever if nothing goes on.
    fn patience(&self) -> Option<Duration> {
        let timers = [self.timers.idle, self.timers.devices, self.timers.retry];
        let due = timers.into_iter().flatten().min();
        let now = self.shared.time().now();
        let due = due.map(|due| due.saturating_duration_since(now));
        let poll = self.output.as_ref().map(|_| POLL);
        due.into_iter().chain(poll).min()
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Play(track, crossfade) => self.play(track, crossfade),
            Message::SetNext(next) => self.set_next(next),
            Message::Pause => self.pause(),
            Message::Resume => self.resume(),
            Message::Stop => self.stop(),
            Message::Seek(to) => {
                self.seek(to);
                self.sought = Some(to);
            }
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
                let loaded = [&mut self.current, &mut self.next];
                for loaded in loaded.into_iter().flatten() {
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
            Message::Quit => {}
        }
    }

    // Tracks.

    fn load(&mut self, track: Track, crossfade: Option<Crossfade>) -> Option<Loaded> {
        self.last_key += 1;
        let key = self.last_key;
        let orders = self.orders.clone();
        let report = move |event| {
            let _ = orders.send(Message::Deck(key, event));
        };
        let deck = match Deck::open(track.source, track.part, report) {
            Ok(deck) => deck,
            Err(error) => {
                self.emit(Event::Failed {
                    track: track.id,
                    error: error.into(),
                    at: track.from,
                });
                return None;
            }
        };
        Some(Loaded {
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
            // Whatever still plays gives way to the new one.
            self.last_cut = self.last_serial;
            // The one before may not have started itself; then the renderer is
            // still busy with another one, which is in `leaving` already.
            self.leaving.extend(old.filter(|old| old.flowing));
        } else {
            self.command(Command::Cut(None));
            self.command(Command::Resume);
        }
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
            // The one it was to follow was over before this was heard of.
            self.go_on();
        }
    }

    fn stop(&mut self) {
        self.current = None;
        self.next = None;
        self.playing = false;
        self.command(Command::Cut(None));
    }

    fn pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.command(Command::Pause);
        }
    }

    fn resume(&mut self) {
        if self.playing || self.current.is_none() && self.next.is_none() {
            return;
        }
        self.playing = true;
        self.retries = 0;
        self.command(Command::Resume);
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
            // Not a new start: there is nothing to cross over from.
            current.crossfade = None;
            self.start_current();
        }
    }

    /// Tells the voices of some tracks how loud they are to be now.
    fn adjust(&mut self, pace: Pace, which: impl Fn(&Loaded) -> bool) {
        let loaded = [&self.current, &self.next];
        let gains = loaded.map(|loaded| {
            let loaded = loaded.as_ref().filter(|loaded| which(loaded))?;
            Some((loaded.serial?, self.gain(loaded)))
        });
        for (serial, gain) in gains.into_iter().flatten() {
            self.command(Command::Gain { serial, gain, pace });
        }
    }

    /// The highest amplitude that may come out.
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
        let find = |slot: &Option<Loaded>| slot.as_ref().is_some_and(|loaded| loaded.key == key);
        let (is_current, is_next) = (find(&self.current), find(&self.next));
        let Some(loaded) = (if is_current {
            self.current.as_mut()
        } else {
            self.next.as_mut().filter(|_| is_next)
        }) else {
            // Replaced in the meantime.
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
                    // What was decoded before plays to the end first.
                    loaded.failure = Some(error);
                }
            }
        }
    }

    /// Gives the current track a voice at `at`.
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
            // Cut off together with the old voice; it is attached again when
            // the new one runs.
            next.silence();
        }
    }

    /// Lines the next track up behind the current one, once both are ready for
    /// it.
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
            // A seam only makes sense between an end and a beginning.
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

    /// At most half of either track, so that each is heard on its own as well.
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

    /// After the current track is over: the next one takes its place.
    fn go_on(&mut self) {
        self.current = self.next.take();
        let Some(current) = &mut self.current else {
            // One that was to be crossed over from may still be playing.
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
            // Nobody has taken any for a long time.
            self.output_lost();
        }
    }

    /// Takes in what happened on the output thread.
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
                    // It faded in before the other one ended.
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
            _ => {}
        }
    }

    /// A voice that was the next one has started, but was taken back before
    /// that was known here.
    fn withdraw(&mut self, serial: u64) {
        self.command(Command::Withdraw(serial));
        let is_fading = self
            .current
            .as_ref()
            .and_then(|current| current.serial)
            .is_some_and(|own| own < serial);
        if !is_fading {
            // The one before had ended, and the right one is in its place.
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

    /// The current track plays no further, and neither does anything else.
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

    /// The device to play on: the chosen one if it is there.
    fn wanted(&self) -> Option<&Device> {
        self.chosen_device()
            .or_else(|| self.devices.iter().find(|device| device.is_default))
    }

    fn chosen_device(&self) -> Option<&Device> {
        let chosen = self.chosen.as_ref()?;
        self.devices.iter().find(|device| &device.id == chosen)
    }

    /// Makes sure there is an output. False if there cannot be one right now.
    fn open_output(&mut self) -> bool {
        if self.output.is_some() {
            return true;
        }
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
        // cpal has places where it panics if the device goes away at that
        // moment. Without this thread nothing would work any more.
        let host = &mut self.host;
        let opened = panic::catch_unwind(AssertUnwindSafe(|| host.open(&device.id, make, lost)));
        let opened = opened.unwrap_or_else(|_| Err(OutputError("the sound system crashed".into())));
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
                self.emit(Event::Output(Some(device)));
                true
            }
            (Ok(_), None) => {
                self.emit(Event::OutputFailed(OutputError(
                    "the host made no renderer".into(),
                )));
                false
            }
            (Err(error), _) => {
                self.no_output(error);
                false
            }
        }
    }

    /// Closes the output and remembers where the current track was.
    fn close_output(&mut self) {
        // What it still had to say is about voices that are gone now, but may
        // tell which track is the current one.
        self.listen();
        let at = lock(&self.status).position(&self.shared);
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
        self.list_devices();
        if is_brief && self.devices.iter().any(|there| there.id == device) {
            self.no_output(OutputError("it broke right after it was opened".into()));
        } else {
            self.retries = 0;
            self.restore();
        }
    }

    /// Tries again in a while, unless that was done often enough.
    fn no_output(&mut self, error: OutputError) {
        self.retries += 1;
        if self.retries < RETRIES {
            self.timers.retry = Some(self.shared.time().now() + RETRY);
        } else {
            self.timers.retry = None;
            self.emit(Event::OutputFailed(error));
        }
    }

    /// Goes on after the output broke.
    fn restore(&mut self) {
        self.list_devices();
        if !self.playing || self.output.is_some() {
            return;
        }
        if self.lost_chosen && self.chosen_device().is_none() {
            self.lost_chosen = false;
            self.playing = false;
            self.timers.retry = None;
            self.emit(Event::DeviceLost);
            return;
        }
        self.start_current();
    }

    fn list_devices(&mut self) {
        let devices = match self.host.devices() {
            Ok(devices) => devices,
            // Most likely they are what they were.
            Err(error) => return log::warn!("cannot list the outputs: {error}"),
        };
        if devices != self.devices {
            lock(&self.status).devices.clone_from(&devices);
            self.devices = devices;
            self.emit(Event::Devices);
        }
    }

    /// Moves to another device if that is the one to play on now.
    fn follow_devices(&mut self) {
        let Some(output) = &self.output else {
            if self.playing {
                self.retries = 0;
                self.restore();
            }
            return;
        };
        let device = &output.device.id;
        if !self.devices.iter().any(|there| &there.id == device) {
            self.output_lost();
        } else if self.wanted().is_some_and(|wanted| &wanted.id != device) {
            self.close_output();
            if self.playing {
                self.start_current();
            }
        }
    }

    // Time.

    fn check_timers(&mut self) {
        let now = self.shared.time().now();
        let mut due = |timer: fn(&mut Timers) -> &mut Option<Instant>| {
            timer(&mut self.timers).take_if(|at| *at <= now).is_some()
        };
        let (idle, devices, retry) = (
            due(|timers| &mut timers.idle),
            due(|timers| &mut timers.devices),
            due(|timers| &mut timers.retry),
        );
        if devices {
            self.list_devices();
            self.follow_devices();
        }
        if retry {
            self.restore();
        }
        let is_silent = self.current.is_none() && self.leaving.is_empty();
        let is_idle = self.output.is_some() && (!self.playing || is_silent);
        if !is_idle {
            self.timers.idle = None;
        } else if idle {
            self.close_output();
        } else {
            self.timers.idle.get_or_insert(now + IDLE);
        }
    }

    /// Tells everybody how things are.
    fn publish(&mut self) {
        {
            let mut status = lock(&self.status);
            status.current = self.current.as_ref().map(Loaded::place);
            status.next = self.next.as_ref().map(Loaded::place);
            // There may have been another one since.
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
