//! The public interface of the player. The implementation is in [`core`].

mod core;
mod preview;
#[cfg(test)]
mod tests;

use std::{
    io,
    ops::Range,
    pin::Pin,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::Sender;
use async_executor::Executor;
use blocking::unblock;
use futures_lite::future::{self, block_on};
use lapis_audio::{
    self as audio, Curve, Device, DeviceId, Engine, Equalizer, Host, OutputError, OutputSettings,
    Program,
};
use lapis_disk::{Signal, Watch};
use lapis_model::{
    DislikeReason, Error, FileId, PlayMode, PlayState, Playback, Quality, Song, SongId, Track,
    UserId,
};

use self::core::{Core, Reporter};
pub use self::preview::{Preview, PreviewStart, PreviewState};
use crate::{
    Better, CacheConfig, Listener, LocalFiles, Stream,
    cache::Cache,
    clock::{Clock, SystemClock},
    fetch::{Fetcher, Recent},
    queue::{Adding, Candidate, Picking, Queue, Refused, Removed, Section, Shuffling, Source},
};

/// Called with what was played when a track ends or the account changes. Runs on
/// the thread that caused it and must return immediately.
pub type OnHeard = Box<dyn Fn(Heard) + Send + Sync>;

/// Called when a song that is streamed in a better quality than its local file
/// has been fully loaded. Must return immediately.
pub type OnBetter = Box<dyn Fn(Better) + Send + Sync>;

/// Called with the first output device and with every other one that replaces it,
/// even while nothing plays. Returns the settings for the device, or `None` to
/// keep the current ones. Pass the same values to [`Player::set_volume`] and
/// [`Player::set_equalizer`] afterwards, so that they are in the snapshot. Runs on
/// the audio engine's thread, and playback on the device waits for it.
pub type OnDevice = Box<dyn FnMut(&Device) -> Option<OutputSettings> + Send>;

/// Called with a queue that another one has replaced, if it is
/// [worth keeping](Queue::is_worth_keeping); see also [`Player::restore`]. Runs
/// before [`Player::watch`] reports the change, and must return immediately.
pub type OnReplaced = Box<dyn Fn(Replaced) + Send + Sync>;

/// A queue that is no longer playing because another one was started.
#[derive(Debug, Clone)]
pub struct Replaced {
    /// If the user had cleared the list, this still has all of its tracks.
    pub left: Paused,
    pub by: ReplacedBy,
    /// The user the queue belongs to.
    pub user: Option<UserId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplacedBy {
    /// Another list, or roaming.
    List,
    /// [`Player::restore`].
    Restoring,
    /// Heartbeat mode, after the user had cleared the list. Otherwise the list
    /// comes back when the mode ends and is not replaced.
    Heartbeat,
}

/// A track that was played, regardless of whether it is reported to the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    /// A library file that matches a catalog song is given as that song.
    pub track: Track,
    /// Actual listening time. At double speed this is half of the played length.
    pub listened: Duration,
    /// Duration of the whole track. Zero if unknown.
    pub duration: Duration,
}

/// The state of the application window, included in playback reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub focused: bool,
    /// The mini player is shown instead of the main window.
    pub mini: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            focused: true,
            mini: false,
        }
    }
}

pub struct Config {
    pub backend: Arc<dyn Playback>,
    /// See [`Player::set_listener`]. Until the account is known, use the listener
    /// from the last session.
    pub listener: Option<Listener>,
    /// If `None`, files are kept in memory while they are played.
    pub cache: Option<CacheConfig>,
    /// If `None`, a [`Track::File`] cannot be played, and downloaded songs are
    /// streamed again.
    pub files: Option<Arc<dyn LocalFiles>>,
    pub on_better: Option<OnBetter>,
    /// For local listening statistics.
    pub on_heard: Option<OnHeard>,
    /// If `None`, all devices use the same settings.
    pub on_device: Option<OnDevice>,
    pub on_replaced: Option<OnReplaced>,
    pub queue: Paused,
    pub settings: Settings,
}

/// How long shutdown waits for the backend to accept the last reports.
const PARTING: Duration = Duration::from_secs(1);

/// Settings that apply to all tracks.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Amplitude, from 0 to 1.
    pub volume: f32,
    /// The maximum quality to request.
    pub quality: Quality,
    /// Loudness normalization.
    pub normalize: bool,
    pub equalizer: Equalizer,
    pub fade: Fade,
    /// The preferred output device, used whenever it is available. `None` follows
    /// the system default.
    pub device: Option<DeviceId>,
    /// Playback speed of episodes, from [`MIN_SPEED`](crate::MIN_SPEED) to
    /// [`MAX_SPEED`](crate::MAX_SPEED). Songs always play at normal speed.
    pub podcast_speed: f32,
    /// Determines what [`Player::play_next`] does.
    pub adding: Adding,
    /// Lowers the volume gradually before [`Player::stop_in`] pauses playback.
    pub timer_fades: bool,
    /// When the time of [`Player::stop_in`] is up, the current track or chapter
    /// still plays to its end. There is no fade in this case.
    pub timer_finishes: bool,
    /// Takes effect with the next shuffle round.
    pub shuffling: Shuffling,
    /// Determines what [`Player::play`] does in heartbeat mode.
    pub picking: Picking,
    pub other_sound: OtherSound,
    /// The programs that `other_sound` does not apply to, by their
    /// [file name](Program::file).
    pub ignored_programs: Arc<[Arc<str>]>,
}

/// What to do while another program plays sound. Short sounds do not count, and
/// neither do those that were already playing when the user started the music.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OtherSound {
    /// Nothing. The player does not listen to other programs at all.
    #[default]
    Ignore,
    Lower,
    Pause,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: 1.0,
            quality: Quality::ExHigh,
            normalize: true,
            equalizer: Equalizer::default(),
            fade: Fade::default(),
            device: None,
            podcast_speed: 1.0,
            adding: Adding::default(),
            timer_fades: true,
            timer_finishes: false,
            shuffling: Shuffling::default(),
            picking: Picking::default(),
            other_sound: OtherSound::default(),
            ignored_programs: Arc::default(),
        }
    }
}

/// Crossfade settings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub duration: Duration,
    pub curve: Curve,
    /// Crossfade when a song ends. Otherwise the next one follows without a gap.
    pub at_end: bool,
    /// Crossfade when the user switches to another song.
    pub on_skip: bool,
    /// Play songs of the same album gaplessly even if `at_end` is set, because
    /// they may form one continuous piece.
    pub keep_albums: bool,
}

impl Default for Fade {
    fn default() -> Self {
        Self {
            duration: Duration::from_secs(5),
            curve: Curve::default(),
            at_end: false,
            on_skip: false,
            keep_albums: true,
        }
    }
}

/// The state of the player. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// After [`ErrorKind::NoOutput`], playback resumes automatically when a
    /// device appears; after [`ErrorKind::Offline`], see [`Player::reconnected`].
    /// Running out of songs while roaming is also reported as a failure;
    /// [`Player::resume`] then requests songs again.
    ///
    /// [`ErrorKind::NoOutput`]: lapis_model::ErrorKind::NoOutput
    /// [`ErrorKind::Offline`]: lapis_model::ErrorKind::Offline
    pub state: PlayState,
    /// The current track, the upcoming ones and the play mode. A queue in a
    /// snapshot never changes: the player replaces it with a new one instead.
    pub queue: Arc<Queue>,
    /// `None` until the source of the current track is known.
    pub stream: Option<Stream>,
    /// The latest setback. It stays until the next one replaces it.
    pub setback: Option<Setback>,
    pub settings: Settings,
    pub devices: Arc<[Device]>,
    /// The device currently in use.
    pub output: Option<Device>,
    /// Playback speed of the current track. Positions and durations do not depend
    /// on it.
    pub speed: f32,
    pub timer: Option<Timer>,
    /// The program that the music is currently lowered or paused for, depending
    /// on [`Settings::other_sound`].
    pub makes_way_for: Option<Program>,
}

/// When playback pauses automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// At the end of the current track. The next track becomes current but stays
    /// paused.
    TrackEnd,
    /// At the end of the current chapter, or of the track if there is none. Used
    /// after the time is up, see [`Settings::timer_finishes`].
    ChapterEnd,
    At(Instant),
}

/// A queue that is not playing: a new one, a saved one, or the one returned when
/// switching accounts.
#[derive(Debug, Clone)]
pub struct Paused {
    pub queue: Arc<Queue>,
    /// The position in its current track.
    pub at: Duration,
}

impl From<Queue> for Paused {
    /// Starts at the beginning of the current track.
    fn from(queue: Queue) -> Self {
        Self {
            queue: queue.into(),
            at: Duration::ZERO,
        }
    }
}

/// A user action that failed without interrupting playback.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setback {
    /// Unique for each setback, so that the interface can tell which ones it has
    /// already shown.
    pub number: u64,
    pub kind: SetbackKind,
    pub error: Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetbackKind {
    /// No songs were found for heartbeat mode. It is off, and the queue is
    /// unchanged.
    Heartbeat,
    /// No songs were found for roaming. The previous playback continues.
    Roam,
    /// The service rejected a dislike.
    Dislike,
    /// The service rejected undoing a dislike.
    UndoDislike,
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.queue, &other.queue)
            && self.state == other.state
            && self.setback == other.setback
            && self.stream == other.stream
            && self.timer == other.timer
            && self.makes_way_for == other.makes_way_for
            && self.settings == other.settings
            && self.devices == other.devices
            && self.output == other.output
    }
}

/// The position in the file being played. For an excerpt, the file is only a part
/// of the song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Position {
    pub at: Duration,
    /// An estimate until the file is open.
    pub length: Option<Duration>,
    /// The range around `at` that can be played without the network.
    pub buffered: Range<Duration>,
}

/// Plays a queue. All methods return immediately: slow work runs in the
/// background, and [`Player::watch`] reports when it changes something.
pub struct Player {
    shared: Arc<Shared>,
    /// Closed to stop the thread.
    running: Sender<()>,
    thread: Option<JoinHandle<()>>,
    executor: Arc<Executor<'static>>,
    cache: Option<Arc<Cache>>,
}

struct Shared {
    core: Mutex<Core>,
    on_heard: Option<OnHeard>,
    on_better: Option<OnBetter>,
    on_replaced: Option<OnReplaced>,
    signal: Signal,
}

impl Shared {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs `work`, then calls the callbacks and notifies watchers of any change.
    fn update<T>(&self, work: impl FnOnce(&mut Core) -> T) -> T {
        let (result, changed, heard, better, replaced) = {
            let mut core = self.core();
            let result = work(&mut core);
            let changed = core.settle();
            (
                result,
                changed,
                core.reporter.take_heard(),
                core.take_better(),
                core.take_replaced(),
            )
        };
        if let Some(on_replaced) = &self.on_replaced {
            replaced.into_iter().for_each(on_replaced);
        }
        if let Some(on_better) = &self.on_better {
            better.into_iter().for_each(on_better);
        }
        if let Some(on_heard) = &self.on_heard {
            heard.into_iter().for_each(on_heard);
        }
        if changed {
            self.signal.notify();
        }
        result
    }
}

impl Player {
    /// Creates a player that uses the audio devices of this computer.
    pub fn new(config: Config) -> Result<Self, OutputError> {
        Self::build(config, Arc::new(SystemClock), |on_device, on_event| {
            Engine::new(on_device, on_event)
        })
    }

    /// Creates a player with custom outputs. `host` is called on the thread that
    /// uses the outputs.
    pub fn with_host<H: Host + 'static>(
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        config: Config,
    ) -> Result<Self, OutputError> {
        Self::build(config, Arc::new(SystemClock), |on_device, on_event| {
            Engine::with_host(host, on_device, on_event)
        })
    }

    /// Creates a player for a test that controls the time, see
    /// [`Engine::with_test_time`].
    #[cfg(feature = "testing")]
    pub fn with_test_time<H: Host + 'static>(
        time: Arc<audio::TestTime>,
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        config: Config,
    ) -> Result<Self, OutputError> {
        let clock = Arc::new(crate::clock::TestClock(time.clone()));
        Self::build(config, clock, |on_device, on_event| {
            Engine::with_test_time(time, host, on_device, on_event)
        })
    }

    /// Returns when the player and its engine have done everything they can do
    /// without waiting for the service, a file or a timer.
    #[cfg(any(test, feature = "testing"))]
    pub fn settle(&self) {
        // The player's thread runs one task after another, and follow-up tasks run
        // in the next round.
        let run = || (0..3).for_each(|_| block_on(self.executor.spawn(async {})));
        run();
        let settled = self.shared.core().engine_settled();
        settled.recv().expect("the engine has stopped");
        run();
    }

    fn build(
        config: Config,
        clock: Arc<dyn Clock>,
        engine: impl FnOnce(
            OnDevice,
            Box<dyn FnMut(audio::Event) + Send>,
        ) -> Result<Engine, OutputError>,
    ) -> Result<Self, OutputError> {
        let (sender, events) = async_channel::unbounded();
        let on_event = move |event| {
            // Fails only while the player is being dropped.
            let _ = sender.try_send(event);
        };
        let on_device = config.on_device.unwrap_or_else(|| Box::new(|_| None));
        let engine = engine(on_device, Box::new(on_event))?;
        let executor = Arc::new(Executor::new());
        let cache = config.cache.map(|cache| Arc::new(Cache::new(cache)));
        if let Some(cache) = cache.clone() {
            executor.spawn(unblock(move || cache.prepare())).detach();
        }
        let (reports, reported) = async_channel::unbounded();
        let (backend, unreported) = (config.backend.clone(), reported.clone());
        // Send reports one at a time, because the service relies on their order.
        let report = async move {
            while let Ok(report) = reported.recv().await {
                if let Err(error) = backend.report(report).await {
                    log::warn!("failed to report playback: {error}");
                }
            }
        };
        let reporting = executor.spawn(report);
        let fetcher = Fetcher {
            backend: config.backend,
            clock: clock.clone(),
            cache: cache.clone(),
            recent: Arc::new(Recent::default()),
            files: config.files,
        };
        let shared = Arc::new_cyclic(|me: &Weak<Shared>| Shared {
            core: Mutex::new(Core::new(
                me.clone(),
                executor.clone(),
                clock.clone(),
                fetcher,
                engine,
                config.listener,
                config.queue,
                config.settings,
                Reporter::new(clock.clone(), reports, unreported),
            )),
            on_heard: config.on_heard,
            on_better: config.on_better,
            on_replaced: config.on_replaced,
            signal: Signal::new(),
        });

        let me = Arc::downgrade(&shared);
        let listen = async move {
            while let Ok(event) = events.recv().await {
                let Some(shared) = me.upgrade() else {
                    return;
                };
                shared.update(|core| core.heard_from_engine(event));
            }
        };
        executor.spawn(listen).detach();

        let (running, stopped) = async_channel::bounded::<()>(1);
        let runner = executor.clone();
        let failure = |error: io::Error| OutputError(error.to_string().into());
        let thread = thread::Builder::new()
            .name("lapis-player".into())
            .spawn(move || {
                // Returns an error when the player closes the channel.
                let _ = block_on(runner.run(stopped.recv()));
                // Give the remaining reports time to be saved.
                let done = future::or(reporting, clock.sleep(PARTING));
                block_on(runner.run(done));
            })
            .map_err(failure)?;
        Ok(Self {
            shared,
            running,
            thread: Some(thread),
            executor,
            cache,
        })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.shared.core().snapshot()
    }

    /// The current playback position. [`Player::watch`] does not report its
    /// progress.
    pub fn position(&self) -> Position {
        self.shared.core().position()
    }

    /// Reports changes of the snapshot from now on.
    pub fn watch(&self) -> Watch {
        self.shared.signal.watch()
    }

    // Navigation.

    /// Starts playing a list; see [`Queue::play`]. Picking a track in heartbeat
    /// mode does what [`Settings::picking`] says.
    pub fn play(
        &self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<(), Refused> {
        self.shared.update(|core| core.play(list, start, source))
    }

    /// Plays a track right away and keeps the queue; see [`Queue::cut_in`].
    pub fn cut_in(&self, track: Candidate, source: Source) -> Result<(), Refused> {
        self.shared.update(|core| core.cut_in(track, source))
    }

    /// See [`Queue::next`].
    pub fn next(&self) {
        self.shared.update(Core::next);
    }

    pub fn previous(&self) {
        self.shared.update(|core| core.step(Queue::previous));
    }

    /// Jumps to a track in the queue; see [`Queue::jump`].
    pub fn jump(&self, section: Section, track: Track) {
        let step = |queue: &mut Queue| queue.jump(section, track);
        self.shared.update(|core| core.step(step));
    }

    /// See [`Queue::replace`].
    pub fn replace(&self, old: Track, new: impl Into<Candidate>) {
        let new = new.into();
        let step = |queue: &mut Queue| queue.replace(old, new);
        self.shared.update(|core| core.step(step));
    }

    /// Returns to a queue that was replaced earlier; see [`Queue::restore`]. It
    /// continues at its saved position, or stays paused if playback is paused. An
    /// episode continues where it was last listened to, even if that was in
    /// another queue. If `keeps_current` is set, the current queue is passed to
    /// [`OnReplaced`] even if it was only tried out.
    pub fn restore(&self, queue: Paused, keeps_current: bool) {
        self.shared
            .update(|core| core.restore(queue, keeps_current));
    }

    pub fn pause(&self) {
        self.shared.update(Core::pause);
    }

    /// Resumes playback. After a failure, retries the current track.
    pub fn resume(&self) {
        self.shared.update(Core::resume);
    }

    /// Call this when the network is back. If the loss of the network stopped
    /// playback less than ten minutes ago, it resumes at the same position, unless
    /// the user has paused, cleared the queue or switched accounts since.
    pub fn reconnected(&self) {
        self.shared.update(Core::reconnected);
    }

    pub fn seek(&self, to: Duration) {
        self.shared.update(|core| core.seek(to));
        // The snapshot does not change, but watchers that track the position need
        // to know.
        self.shared.signal.notify();
    }

    /// Stops playback and calls [`OnHeard`] for the current track. Only for use
    /// before the program exits, because nothing is reported to the service after
    /// this.
    pub fn close(&self) {
        self.shared.update(Core::quit);
    }

    // Previews.

    /// Plays a track in place of the queue until the returned value is dropped.
    /// Replaces the previous preview. The volume, the equalizer and loudness
    /// normalization apply as usual. Uses files on this computer if there are any,
    /// and otherwise loads only what is played, in a low quality.
    pub fn preview(&self, track: Track, start: PreviewStart) -> Preview {
        let signal = Arc::new(Signal::new());
        let told = signal.clone();
        Preview {
            shared: Arc::downgrade(&self.shared),
            number: self.shared.update(|core| core.preview(track, start, told)),
            track,
            signal,
        }
    }

    /// Prepares the track that is likely to be previewed next, so that it starts
    /// sooner.
    pub fn prepare_preview(&self, track: Track) {
        self.shared.update(|core| core.prepare_preview(track));
    }

    // Editing the queue.

    /// Adds tracks according to [`Settings::adding`]: after the current track
    /// ([`Queue::play_next`]) or at the end of the line ([`Queue::line_up`]).
    pub fn play_next(&self, tracks: impl IntoIterator<Item = Candidate>, source: Source) {
        self.shared.update(|core| core.add(tracks, source));
    }

    /// See [`Queue::remove`]. Returns the tracks that were in the section.
    pub fn remove(&self, section: Section, tracks: impl IntoIterator<Item = Track>) -> Removed {
        self.shared.update(|core| core.remove(section, tracks))
    }

    /// Returns removed tracks to their places. Other changes to the queue since
    /// are kept, and the current track keeps playing. Has no effect on tracks for
    /// which [`Player::can_undo`] returns false.
    pub fn undo(&self, removed: &Removed) {
        self.shared.update(|core| core.undo(removed));
    }

    /// Whether [`Player::undo`] would return any track. Not the case if another
    /// list was started or another account has signed in since, or if the tracks
    /// have been added again.
    pub fn can_undo(&self, removed: &Removed) -> bool {
        self.shared.core().can_undo(removed)
    }

    /// See [`Queue::move_upcoming`].
    pub fn move_upcoming(&self, from: Section, track: Track, to: Section, place: usize) {
        let edit = |queue: &mut Queue| queue.move_upcoming(from, track, to, place);
        self.shared.update(|core| core.edit(edit));
    }

    /// See [`Queue::clear`]. Returns the tracks that were removed.
    pub fn clear(&self, section: Section) -> Removed {
        self.shared.update(|core| core.clear(section))
    }

    /// See [`Queue::set_mode`].
    pub fn set_mode(&self, mode: PlayMode) {
        let edit = |queue: &mut Queue| queue.set_mode(mode);
        self.shared.update(|core| core.edit(edit));
    }

    /// Passes on song details as they are loaded. Songs in the queue that turn
    /// out to be blocked are skipped.
    pub fn learn<'a>(&self, songs: impl IntoIterator<Item = &'a Song>) {
        let songs = songs.into_iter().map(|song| (Track::Song(song.id), song));
        self.shared.update(|core| core.learn(songs));
    }

    /// The same for songs in the local music library.
    pub fn learn_files<'a>(&self, files: impl IntoIterator<Item = (FileId, &'a Song)>) {
        let files = files.into_iter().map(|(id, song)| (Track::File(id), song));
        self.shared.update(|core| core.learn(files));
    }

    /// Call this when the local files have changed, because songs that the
    /// service does not provide may have become playable or blocked.
    pub fn files_changed(&self) {
        self.shared.update(Core::files_changed);
    }

    /// Adds when tracks were last heard before this session, in milliseconds since
    /// the epoch, for [`Shuffling::Varied`]. Only the time within [`RECENT`]
    /// matters. [`Player::switch_account`] discards it.
    ///
    /// [`RECENT`]: crate::queue::RECENT
    pub fn recall_heard(&self, heard: impl IntoIterator<Item = (Track, i64)>) {
        self.shared.update(|core| core.recall_heard(heard));
    }

    /// Sets the position a track starts from, for resuming episodes; `None` for
    /// the beginning. Also applies when the queue advances to the track, but does
    /// not move a track that is already playing. The caller has to keep the value
    /// up to date using [`Player::position`].
    pub fn set_start(&self, track: Track, start: Option<Duration>) {
        self.shared.update(|core| core.set_start(track, start));
    }

    /// Sets where the chapters of an episode start, in order. Only those of the
    /// current track are needed. Pass an empty list if there are none or they
    /// cannot be loaded.
    pub fn set_chapters(&self, track: Track, starts: Vec<Duration>) {
        self.shared.update(|core| core.set_chapters(track, starts));
    }

    /// Turns on heartbeat mode; see [`Queue::start_heartbeat`]. Returns false if
    /// that is not possible. The current song keeps playing, and the upcoming
    /// tracks change once the recommendations arrive. If there are none, a
    /// [`Setback`] is reported. Call [`Player::set_mode`] with another mode to
    /// turn it off.
    pub fn start_heartbeat(&self, liked: impl IntoIterator<Item = Candidate>) -> bool {
        self.shared.update(|core| core.start_heartbeat(liked))
    }

    /// See [`Queue::leave_heartbeat`].
    pub fn leave_heartbeat(&self) {
        self.shared.update(|core| core.edit(Queue::leave_heartbeat));
    }

    // Roaming.

    /// See [`Queue::start_roam`]. More songs are requested automatically.
    pub fn start_roam(&self, like: Vec<SongId>) {
        self.shared.update(|core| core.start_roam(like));
    }

    /// Loads the first songs for roaming without playing them, unless there are
    /// some already. `like` must be what roaming will be started with.
    pub fn prepare_roam(&self, like: Vec<SongId>) {
        self.shared.update(|core| core.prepare_roam(like));
    }

    /// See [`Queue::set_roam_repeat`].
    pub fn set_roam_repeat(&self, repeat: bool) {
        let edit = |queue: &mut Queue| queue.set_roam_repeat(repeat);
        self.shared.update(|core| core.edit(edit));
    }

    /// Reports to the service that the user dislikes the current roaming song and
    /// skips to the next one. Returns false if nothing was done, because the
    /// current track is not a roaming song or the last press was too recent. If
    /// the service rejects the dislike, a [`Setback`] is reported.
    pub fn dislike(&self, reason: DislikeReason) -> bool {
        self.shared.update(|core| core.dislike(reason))
    }

    /// Undoes the dislike of a song and returns to it, unless something other
    /// than roaming is playing by now. The service is notified in either case if
    /// the reason is undoable. Returns whether playback went back to the song.
    pub fn undo_dislike(&self, song: SongId) -> bool {
        self.shared.update(|core| core.undo_dislike(song))
    }

    /// The details of a recommended song, if the service included them.
    pub fn picked_song(&self, song: SongId) -> Option<Song> {
        self.shared.core().picked_song(song)
    }

    /// Call this whenever the window state changes.
    pub fn set_window(&self, window: Window) {
        self.shared.update(|core| core.reporter.window = window);
    }

    /// Replaces the queue when another account signs in or the user signs out.
    /// Discards all state of the previous account, including unsent reports.
    /// [`OnHeard`] is called for the current track before this returns. Returns
    /// the previous queue so that it can be saved.
    pub fn switch_account(&self, listener: Option<Listener>, queue: Paused) -> Paused {
        self.shared
            .update(|core| core.switch_account(listener, queue))
    }

    /// Changes the account or membership without interrupting the current track.
    /// Use it when the membership changes, or when a user who can keep the queue
    /// signs in. Cached files that were returned to another listener are not
    /// used.
    pub fn set_listener(&self, listener: Option<Listener>) {
        self.shared.update(|core| core.set_listener(listener));
    }

    /// Pauses at the end of the current track.
    pub fn stop_after_track(&self) {
        self.shared.update(|core| core.set_timer(Timer::TrackEnd));
    }

    /// Pauses after the given time, whether or not anything is playing until then.
    /// See also [`Settings::timer_fades`] and [`Settings::timer_finishes`].
    pub fn stop_in(&self, time: Duration) {
        self.shared.update(|core| core.stop_in(time));
    }

    pub fn cancel_timer(&self) {
        self.shared.update(Core::cancel_timer);
    }

    // The cache.

    /// The size of the complete files in the cache in bytes. The futures of the
    /// cache methods can be awaited on any executor.
    pub fn cache_size(&self) -> impl Future<Output = u64> + Send + use<> {
        self.with_cache(Cache::size)
    }

    /// Removes everything from the cache except files in use, even if the future
    /// is dropped. Returns the remaining size.
    pub fn clear_cache(&self) -> impl Future<Output = u64> + Send + use<> {
        self.with_cache(Cache::clear)
    }

    /// Sets [`CacheConfig::limit`] in bytes and evicts files above it, even if the
    /// future is dropped. Returns the remaining size.
    pub fn set_cache_limit(&self, limit: u64) -> impl Future<Output = u64> + Send + use<> {
        if let Some(cache) = &self.cache {
            cache.set_limit(limit);
        }
        self.with_cache(|cache| {
            cache.prepare();
            cache.size()
        })
    }

    fn with_cache(&self, work: fn(&Cache) -> u64) -> impl Future<Output = u64> + Send + use<> {
        let (sender, answer) = async_channel::bounded(1);
        if let Some(cache) = self.cache.clone() {
            let work = async move {
                let size = unblock(move || work(&cache)).await;
                // Fails if the future was dropped.
                let _ = sender.try_send(size);
            };
            self.executor.spawn(work).detach();
        }
        // The channel is closed if there is no cache or the player is gone.
        async move { answer.recv().await.unwrap_or(0) }
    }

    // Settings.

    pub fn set_volume(&self, volume: f32) {
        self.shared.update(|core| core.set_volume(volume));
    }

    /// Continues at the same position in the new quality once it is loaded.
    pub fn set_quality(&self, quality: Quality) {
        self.shared.update(|core| core.set_quality(quality));
    }

    pub fn set_normalize(&self, normalize: bool) {
        self.shared.update(|core| core.set_normalize(normalize));
    }

    pub fn set_equalizer(&self, equalizer: Equalizer) {
        self.shared.update(|core| core.set_equalizer(equalizer));
    }

    pub fn set_fade(&self, fade: Fade) {
        self.shared.update(|core| core.set_fade(fade));
    }

    pub fn set_adding(&self, adding: Adding) {
        self.shared.update(|core| core.set_adding(adding));
    }

    pub fn set_timer_fades(&self, fades: bool) {
        self.shared.update(|core| core.set_timer_fades(fades));
    }

    pub fn set_timer_finishes(&self, finishes: bool) {
        self.shared.update(|core| core.set_timer_finishes(finishes));
    }

    pub fn set_shuffling(&self, shuffling: Shuffling) {
        self.shared.update(|core| core.set_shuffling(shuffling));
    }

    pub fn set_picking(&self, picking: Picking) {
        self.shared.update(|core| core.set_picking(picking));
    }

    pub fn set_other_sound(&self, other_sound: OtherSound) {
        self.shared.update(|core| core.set_other_sound(other_sound));
    }

    /// Sets [`Settings::ignored_programs`]. If the music is lowered or paused for
    /// one of them, that ends.
    pub fn set_ignored_programs(&self, files: Arc<[Arc<str>]>) {
        self.shared.update(|core| core.set_ignored_programs(files));
    }

    /// Sets the speed for the current and future episodes; see
    /// [`Settings::podcast_speed`].
    pub fn set_podcast_speed(&self, speed: f32) {
        self.shared.update(|core| core.set_podcast_speed(speed));
    }

    pub fn select_device(&self, device: Option<DeviceId>) {
        self.shared.update(|core| core.select_device(device));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.close();
        self.running.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.signal.close();
    }
}
