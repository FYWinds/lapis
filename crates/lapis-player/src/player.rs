//! The player as everybody else sees it. What it does is in [`core`].

mod core;
#[cfg(test)]
mod tests;

use std::{
    io,
    ops::Range,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::Sender;
use async_executor::Executor;
use blocking::unblock;
use futures_lite::future::{self, block_on};
use lapis_audio::{self as audio, Curve, Device, DeviceId, Engine, Equalizer, Host, OutputError};
use lapis_disk::{Signal, Watch};
use lapis_model::{
    DislikeReason, Error, FileId, PlayMode, PlayState, Playback, Quality, Song, SongId, Track,
};

use self::core::{Core, Reporter};
use crate::{
    Better, CacheConfig, Listener, LocalFiles, Stream,
    cache::Cache,
    clock::{Clock, SystemClock},
    fetch::{Fetcher, Recent},
    queue::{Adding, Candidate, Queue, Refused, Section, Source},
};

/// Told about everything that was heard, once it is over or the account
/// changes. Is called by whoever makes that happen, and has to return at once.
pub type OnHeard = Box<dyn Fn(Heard) + Send + Sync>;

/// Told once all of a song is there that plays in a better quality than the file
/// on this machine has. Has to return at once.
pub type OnBetter = Box<dyn Fn(Better) + Send + Sync>;

/// Something that was heard, whether or not the service is told of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    /// A file of the library that is a song of the catalogue is told as that.
    pub track: Track,
    /// Time with sound. At twice the speed that is half of what was played.
    pub listened: Duration,
    /// Of the whole track. Zero when unknown.
    pub duration: Duration,
}

/// How the window of the program is, for the reports of what was played.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub focused: bool,
    /// The small one has taken its place.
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
    /// As in [`Player::set_listener`]. Before the account is known, the one of
    /// the last time will do.
    pub listener: Option<Listener>,
    /// Without one, files are kept in memory while they are played.
    pub cache: Option<CacheConfig>,
    /// Without it, a [`Track::File`] does not play, and what was downloaded is
    /// loaded again.
    pub files: Option<Arc<dyn LocalFiles>>,
    pub on_better: Option<OnBetter>,
    /// For statistics that are kept on this machine.
    pub on_heard: Option<OnHeard>,
    pub queue: Paused,
    pub settings: Settings,
}

/// How long leaving may take when the backend does not take the last reports.
const PARTING: Duration = Duration::from_secs(1);

/// What stays the same from song to song.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Amplitude, from 0 to 1.
    pub volume: f32,
    /// The most that is asked for.
    pub quality: Quality,
    /// Brings all songs to the same loudness.
    pub normalize: bool,
    pub equalizer: Equalizer,
    pub fade: Fade,
    /// The device to play on whenever it is there; `None` follows the system.
    pub device: Option<DeviceId>,
    /// Of episodes, from [`MIN_SPEED`](crate::MIN_SPEED) to
    /// [`MAX_SPEED`](crate::MAX_SPEED). Songs are never faster or slower.
    pub podcast_speed: f32,
    /// What [`Player::play_next`] does.
    pub adding: Adding,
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
        }
    }
}

/// When one song fades over into the other.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fade {
    pub duration: Duration,
    pub curve: Curve,
    /// When a song comes to its end. Otherwise the next one follows without a
    /// gap.
    pub at_end: bool,
    /// When the user goes to another song.
    pub on_skip: bool,
    /// Songs of the same album follow without a gap even with `at_end`: they
    /// may be one piece.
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

/// How things are. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// With [`ErrorKind::NoOutput`] it goes on by itself when a device appears.
    /// Without songs to roam it is a failure as well, and [`Player::resume`]
    /// asks for them again.
    ///
    /// [`ErrorKind::NoOutput`]: lapis_model::ErrorKind::NoOutput
    pub state: PlayState,
    /// The current track, what follows and the play mode. It never changes:
    /// the player goes on with another one.
    pub queue: Arc<Queue>,
    /// `None` until it is known.
    pub stream: Option<Stream>,
    /// The latest one. It stays until there is another.
    pub setback: Option<Setback>,
    pub settings: Settings,
    pub devices: Arc<[Device]>,
    /// The device that is played on.
    pub output: Option<Device>,
    /// How fast the current track plays. Positions and lengths do not depend on
    /// it.
    pub speed: f32,
    pub timer: Option<Timer>,
}

/// When playing pauses by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    /// At the end of the track that plays then. The next one is ready to be
    /// played.
    TrackEnd,
    At(Instant),
}

/// A queue that does not play: a new one, one that was saved, or one that made
/// way for that of another account.
#[derive(Debug, Clone)]
pub struct Paused {
    pub queue: Arc<Queue>,
    /// Where in its current track it goes on.
    pub at: Duration,
}

impl From<Queue> for Paused {
    /// At the beginning of its current track.
    fn from(queue: Queue) -> Self {
        Self {
            queue: queue.into(),
            at: Duration::ZERO,
        }
    }
}

/// Something the user asked for that did not work out, while playing goes on
/// as before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setback {
    /// Another one each time, to tell it from one that was shown already.
    pub number: u64,
    pub kind: SetbackKind,
    pub error: Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetbackKind {
    /// The heartbeat mode has no songs. It is off, and the queue as it was.
    Heartbeat,
    /// There are no songs to roam. What played before goes on.
    Roam,
    /// The service did not take a dislike.
    Dislike,
    /// Or did not take it back.
    UndoDislike,
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.queue, &other.queue)
            && self.state == other.state
            && self.setback == other.setback
            && self.stream == other.stream
            && self.timer == other.timer
            && self.settings == other.settings
            && self.devices == other.devices
            && self.output == other.output
    }
}

/// In the file that plays, which for an excerpt is not the whole song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Position {
    pub at: Duration,
    /// An estimate until the file is open.
    pub length: Option<Duration>,
    /// What plays around `at` without the network.
    pub buffered: Range<Duration>,
}

/// Plays a queue. All calls return at once: what takes time happens on threads
/// of its own, and [`Player::watch`] tells when something came of it.
pub struct Player {
    shared: Arc<Shared>,
    /// Closed to end the thread.
    running: Sender<()>,
    thread: Option<JoinHandle<()>>,
    executor: Arc<Executor<'static>>,
    cache: Option<Arc<Cache>>,
}

struct Shared {
    core: Mutex<Core>,
    on_heard: Option<OnHeard>,
    on_better: Option<OnBetter>,
    signal: Signal,
}

impl Shared {
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Does something and tells everybody if that made a difference.
    fn update<T>(&self, work: impl FnOnce(&mut Core) -> T) -> T {
        let (result, changed, heard, better) = {
            let mut core = self.core();
            let result = work(&mut core);
            let changed = core.settle();
            (
                result,
                changed,
                core.reporter.take_heard(),
                core.take_better(),
            )
        };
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
    /// Plays on the sound devices of this computer.
    pub fn new(config: Config) -> Result<Self, OutputError> {
        Self::build(config, Arc::new(SystemClock), |on_event| {
            Engine::new(on_event)
        })
    }

    /// Plays on other outputs than the ones of this computer. `host` is called
    /// on the thread that the outputs are used from.
    pub fn with_host<H: Host + 'static>(
        host: impl FnOnce() -> Result<H, OutputError> + Send + 'static,
        config: Config,
    ) -> Result<Self, OutputError> {
        Self::build(config, Arc::new(SystemClock), |on_event| {
            Engine::with_host(host, on_event)
        })
    }

    fn build(
        config: Config,
        clock: Arc<dyn Clock>,
        engine: impl FnOnce(Box<dyn FnMut(audio::Event) + Send>) -> Result<Engine, OutputError>,
    ) -> Result<Self, OutputError> {
        let (sender, events) = async_channel::unbounded();
        let engine = engine(Box::new(move |event| {
            // Fails only when the player is about to be gone.
            let _ = sender.try_send(event);
        }))?;
        let executor = Arc::new(Executor::new());
        let cache = config.cache.map(|cache| Arc::new(Cache::new(cache)));
        if let Some(cache) = cache.clone() {
            executor.spawn(unblock(move || cache.prepare())).detach();
        }
        let (reports, reported) = async_channel::unbounded();
        let (backend, unreported) = (config.backend.clone(), reported.clone());
        // One after the other: the service goes by the order.
        let report = async move {
            while let Ok(report) = reported.recv().await {
                if let Err(error) = backend.report(report).await {
                    log::warn!("something played goes unreported: {error}");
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
                // Ends with an error when the player closes its end.
                let _ = block_on(runner.run(stopped.recv()));
                // What was played before that must not be lost.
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

    /// Where the current track is at this moment. It moves without
    /// [`Player::watch`] telling so.
    pub fn position(&self) -> Position {
        self.shared.core().position()
    }

    /// Tells about changes of the snapshot from now on.
    pub fn watch(&self) -> Watch {
        self.shared.signal.watch()
    }

    // Going from track to track.

    /// Starts a list; see [`Queue::play`].
    pub fn play(
        &self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<(), Refused> {
        self.shared.update(|core| core.play(list, start, source))
    }

    /// See [`Queue::next`].
    pub fn next(&self) {
        self.shared.update(Core::next);
    }

    pub fn previous(&self) {
        self.shared.update(|core| core.step(Queue::previous));
    }

    /// Goes to a track that is in the queue; see [`Queue::jump`].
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

    pub fn pause(&self) {
        self.shared.update(Core::pause);
    }

    /// Goes on, also after a failure: then the track is tried again.
    pub fn resume(&self) {
        self.shared.update(Core::resume);
    }

    pub fn seek(&self, to: Duration) {
        self.shared.update(|core| core.seek(to));
        // The snapshot is the same, but whoever keeps the place has to know.
        self.shared.signal.notify();
    }

    // Changing the queue.

    /// As [`Settings::adding`] says: right after the current track, as in
    /// [`Queue::play_next`], or at the end of the line, as in [`Queue::line_up`].
    pub fn play_next(&self, tracks: impl IntoIterator<Item = Candidate>, source: Source) {
        self.shared.update(|core| core.add(tracks, source));
    }

    /// See [`Queue::remove`].
    pub fn remove(&self, section: Section, tracks: impl IntoIterator<Item = Track>) {
        let edit = |queue: &mut Queue| queue.remove(section, tracks);
        self.shared.update(|core| core.edit(edit));
    }

    /// See [`Queue::move_upcoming`].
    pub fn move_upcoming(&self, from: Section, track: Track, to: Section, place: usize) {
        let edit = |queue: &mut Queue| queue.move_upcoming(from, track, to, place);
        self.shared.update(|core| core.edit(edit));
    }

    /// See [`Queue::clear`].
    pub fn clear(&self, section: Section) {
        self.shared
            .update(|core| core.edit(|queue| queue.clear(section)));
    }

    /// See [`Queue::set_mode`].
    pub fn set_mode(&self, mode: PlayMode) {
        let edit = |queue: &mut Queue| queue.set_mode(mode);
        self.shared.update(|core| core.edit(edit));
    }

    /// Tells the details of songs as they become known. Songs in the queue that
    /// turn out blocked are passed over.
    pub fn learn<'a>(&self, songs: impl IntoIterator<Item = &'a Song>) {
        let songs = songs.into_iter().map(|song| (Track::Song(song.id), song));
        self.shared.update(|core| core.learn(songs));
    }

    /// The same for songs in the music library of this machine.
    pub fn learn_files<'a>(&self, files: impl IntoIterator<Item = (FileId, &'a Song)>) {
        let files = files.into_iter().map(|(id, song)| (Track::File(id), song));
        self.shared.update(|core| core.learn(files));
    }

    /// To be called when there are other files on this machine than before: that
    /// decides about songs the service does not give.
    pub fn files_changed(&self) {
        self.shared.update(Core::files_changed);
    }

    /// Where a track starts from now on, for episodes that were not heard to
    /// their end; `None` for the beginning. Also counts when the queue comes to
    /// the track by itself, but moves nothing that plays already. It is up to
    /// the caller to keep it current by [`Player::position`].
    pub fn set_start(&self, track: Track, start: Option<Duration>) {
        self.shared.update(|core| core.set_start(track, start));
    }

    /// Turns the heartbeat mode on; see [`Queue::start_heartbeat`]. False if
    /// that cannot be. The current song plays on in any case, and what comes
    /// after it changes when the songs are there. If there are none, a
    /// [`Setback`] tells. [`Player::set_mode`] with another mode turns it off.
    pub fn start_heartbeat(&self, liked: impl IntoIterator<Item = Candidate>) -> bool {
        self.shared.update(|core| core.start_heartbeat(liked))
    }

    /// See [`Queue::leave_heartbeat`].
    pub fn leave_heartbeat(&self) {
        self.shared.update(|core| core.edit(Queue::leave_heartbeat));
    }

    // Roaming.

    /// See [`Queue::start_roam`]. More songs are asked for in time.
    pub fn start_roam(&self, like: Vec<SongId>) {
        self.shared.update(|core| core.start_roam(like));
    }

    /// Gets the first songs to roam, if there are none, without playing them.
    /// `like` is what it will be started with.
    pub fn prepare_roam(&self, like: Vec<SongId>) {
        self.shared.update(|core| core.prepare_roam(like));
    }

    /// See [`Queue::set_roam_repeat`].
    pub fn set_roam_repeat(&self, repeat: bool) {
        let edit = |queue: &mut Queue| queue.set_roam_repeat(repeat);
        self.shared.update(|core| core.edit(edit));
    }

    /// Tells the service that the user does not like the roamed song that
    /// plays, and goes on to the next one. False if nothing was done: there is
    /// no such song, or it is too soon after the last press. If the service
    /// does not take it, a [`Setback`] tells.
    pub fn dislike(&self, reason: DislikeReason) -> bool {
        self.shared.update(|core| core.dislike(reason))
    }

    /// Takes back the dislike of a song, and goes back to it if that can be:
    /// not while something else plays. The service is told in any case if the
    /// reason is one that can be taken back. Whether it went back.
    pub fn undo_dislike(&self, song: SongId) -> bool {
        self.shared.update(|core| core.undo_dislike(song))
    }

    /// The details of a song the service chose, if they came along.
    pub fn picked_song(&self, song: SongId) -> Option<Song> {
        self.shared.core().picked_song(song)
    }

    /// To be called whenever that changes.
    pub fn set_window(&self, window: Window) {
        self.shared.update(|core| core.reporter.window = window);
    }

    /// Puts what plays aside for another account, or nobody, and gets out what
    /// that one had. Nothing of the account that was there stays, also not what
    /// was played and not reported yet. What was heard is told before this
    /// returns. Gives back what is to be saved.
    pub fn switch_account(&self, listener: Option<Listener>, queue: Paused) -> Paused {
        self.shared
            .update(|core| core.switch_account(listener, queue))
    }

    /// Who is signed in, and with what membership, when the current track is to
    /// go on: the membership is another one, or somebody signs in who can take
    /// over the queue. Files in the cache that somebody else was given are not
    /// played.
    pub fn set_listener(&self, listener: Option<Listener>) {
        self.shared.update(|core| core.set_listener(listener));
    }

    /// Pauses at the end of the current track.
    pub fn stop_after_track(&self) {
        self.shared.update(|core| core.set_timer(Timer::TrackEnd));
    }

    /// Pauses after some time, whether or not it plays until then.
    pub fn stop_in(&self, time: Duration) {
        self.shared.update(|core| core.stop_in(time));
    }

    pub fn cancel_timer(&self) {
        self.shared.update(Core::cancel_timer);
    }

    // The cache.

    /// How many bytes the complete files in the cache have. Can be awaited on
    /// any executor, like the other two.
    pub fn cache_size(&self) -> impl Future<Output = u64> + Send + use<> {
        self.with_cache(Cache::size)
    }

    /// Removes everything from the cache but what plays, whether or not anybody
    /// waits for that. Gives the size that is left.
    pub fn clear_cache(&self) -> impl Future<Output = u64> + Send + use<> {
        self.with_cache(Cache::clear)
    }

    /// Bytes, as [`CacheConfig::limit`]. Removes what is too much, whether or
    /// not anybody waits for that. Gives the size that is left.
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
                // Fails when nobody waits.
                let _ = sender.try_send(size);
            };
            self.executor.spawn(work).detach();
        }
        // Without a cache, and without a player, there is nothing in it.
        async move { answer.recv().await.unwrap_or(0) }
    }

    // Settings.

    pub fn set_volume(&self, volume: f32) {
        self.shared.update(|core| core.set_volume(volume));
    }

    /// Goes on at the same place in the new quality once that is loaded.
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

    /// Of episodes, now and from now on; see [`Settings::podcast_speed`].
    pub fn set_podcast_speed(&self, speed: f32) {
        self.shared.update(|core| core.set_podcast_speed(speed));
    }

    pub fn select_device(&self, device: Option<DeviceId>) {
        self.shared.update(|core| core.select_device(device));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.update(Core::quit);
        self.running.close();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shared.signal.close();
    }
}
