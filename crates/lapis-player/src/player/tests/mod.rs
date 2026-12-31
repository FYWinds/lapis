mod caching;
mod failing;
mod files;
mod loading;
mod other_sound;
mod playing;
mod previewing;
mod reporting;
mod returning;
mod roaming;
mod timer;

use std::collections::VecDeque;

use lapis_audio::{Engine, OutputSettings};
use lapis_model::{
    Access, AlbumId, AlbumRef, Artwork, ErrorKind, Origin, PlaylistId, Scene, SongId,
};
use tempfile::TempDir;

use super::*;
use crate::testing::{
    Call, ClockHandle, Desk, DeskHost, RATE, TestBackend, TestClock, is_level, level, md5, number,
    until, wav,
};

/// Bytes per second of the songs created by [`Rig::sell`].
const SECOND: u64 = RATE as u64 * 8;

/// A player in a fake environment.
struct Rig {
    player: Player,
    desk: Arc<Desk>,
    backend: TestBackend,
    clock: Arc<TestClock>,
    /// What was passed to the `on_heard` callback.
    heard: Arc<Mutex<Vec<Heard>>>,
    /// What was passed to the `on_replaced` callback.
    replaced: Arc<Mutex<Vec<Replaced>>>,
}

struct Setup {
    backend: TestBackend,
    listener: Option<Listener>,
    cache: Option<CacheConfig>,
    files: Option<Arc<dyn LocalFiles>>,
    on_better: Option<OnBetter>,
    on_device: Option<OnDevice>,
    queue: Paused,
    settings: Settings,
    devices: Vec<&'static str>,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            backend: TestBackend::new(),
            listener: None,
            cache: None,
            files: None,
            on_better: None,
            on_device: None,
            queue: Queue::new(1).into(),
            // The tests identify songs by their level.
            settings: Settings {
                normalize: false,
                ..Settings::default()
            },
            devices: vec!["speakers"],
        }
    }
}

impl Setup {
    fn cached(backend: &TestBackend, dir: &TempDir) -> Self {
        Self {
            backend: backend.clone(),
            cache: Some(CacheConfig::new(dir.path())),
            ..Self::default()
        }
    }

    fn start(self) -> Rig {
        let clock = TestClock::new();
        let desk = Desk::new(&self.devices);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let told = heard.clone();
        let replaced = Arc::new(Mutex::new(Vec::new()));
        let left = replaced.clone();
        let config = Config {
            backend: Arc::new(self.backend.clone()),
            listener: self.listener,
            cache: self.cache,
            files: self.files,
            on_better: self.on_better,
            on_heard: Some(Box::new(move |heard| told.lock().unwrap().push(heard))),
            on_device: self.on_device,
            on_replaced: Some(Box::new(move |queue| left.lock().unwrap().push(queue))),
            queue: self.queue,
            settings: self.settings,
        };
        let host = DeskHost(desk.clone());
        let handle = Arc::new(ClockHandle(clock.clone()));
        let time = desk.time.clone();
        let player = Player::build(config, handle, |on_device, on_event| {
            Engine::with_test_time(time, move || Ok(host), on_device, on_event)
        });
        Rig {
            player: player.unwrap(),
            desk,
            backend: self.backend,
            clock,
            heard,
            replaced,
        }
    }
}

impl Rig {
    /// Creates a rig with songs of two seconds each in the catalog.
    fn with_songs(songs: impl IntoIterator<Item = u64>) -> Self {
        let rig = Setup::default().start();
        rig.sell(songs, 2.0);
        rig
    }

    fn sell(&self, songs: impl IntoIterator<Item = u64>, seconds: f64) {
        for song in songs {
            let file = wav(level(song), RATE, seconds);
            self.backend.sell(song, Quality::ExHigh, file);
        }
    }

    fn play(&self, songs: impl IntoIterator<Item = u64>) {
        let songs = songs.into_iter().map(|id| SongId(id).into());
        self.player.play(songs, Some(0), source()).unwrap();
    }

    /// Switches to another account with an empty queue.
    fn switch_to(&self, listener: Option<Listener>) -> Paused {
        self.player.switch_account(listener, Queue::new(1).into())
    }

    /// Advances the clock and lets everything run that was waiting for it.
    fn pass(&self, time: Duration) {
        self.clock.pass(time);
        self.settle();
    }

    /// Plays the current song and advances the clock by the same time.
    #[track_caller]
    fn play_for(&self, seconds: f64) {
        let step = 0.01;
        for _ in 0..(seconds / step).round() as u32 {
            self.hear(step);
            self.pass(Duration::from_secs_f64(step));
        }
    }

    /// Replaces the devices and waits until the engine knows them.
    fn set_devices(&self, devices: &[&str]) {
        self.desk.set_devices(devices);
        self.settle();
        // Changes are collected for a moment.
        self.desk.time.pass(Duration::from_secs(1));
        self.settle();
    }

    /// Lets the player and the engine finish all pending work.
    fn settle(&self) {
        self.player.settle();
    }

    /// Waits until a condition is true for the player. Every such condition
    /// changes together with the snapshot, or shortly after a call.
    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&Core) -> bool) {
        let core = || self.player.shared.core();
        until(
            || is(&core()),
            || {
                let state = core().snapshot().state;
                format!("{what}. State: {state:?}, calls: {:?}", self.calls())
            },
        );
    }

    #[track_caller]
    fn until_state(&self, state: PlayState) {
        let what = format!("{state:?}");
        self.until(&what, |core| core.snapshot().state == state);
    }

    #[track_caller]
    fn until_failed(&self, kind: ErrorKind) {
        let what = format!("failure with {kind:?}");
        self.until(
            &what,
            |core| matches!(core.snapshot().state, PlayState::Failed(error) if error.kind == kind),
        );
    }

    /// Waits until the current song is playing.
    #[track_caller]
    fn until_playing(&self) {
        // Before the engine has the song, the previous one may still play.
        self.play_until("the song to play", Core::is_given, |core| {
            core.has_started() && core.snapshot().state == PlayState::Playing
        });
    }

    /// Plays a little audio at a time until a condition is true, but only while
    /// `may_play` returns true.
    #[track_caller]
    fn play_until(&self, what: &str, may_play: impl Fn(&Core) -> bool, is: impl Fn(&Core) -> bool) {
        let is_so = || {
            // The engine has to know what was played before more is allowed.
            self.settle();
            let core = self.player.shared.core();
            let is_so = is(&core);
            if !is_so && may_play(&core) && self.desk.is_done() {
                self.desk.allow(Duration::from_millis(10));
            }
            is_so
        };
        until(is_so, || {
            let state = self.player.snapshot().state;
            format!("{what}. State: {state:?}, calls: {:?}", self.calls())
        });
    }

    /// Waits until the engine has opened this song as the next one.
    #[track_caller]
    fn until_next_is(&self, song: u64) {
        self.until_playing();
        self.until(&format!("song {song} to be next"), |core| {
            let next = core.next_in_engine().map(|(next, _)| number(next));
            next == Some(song) && core.is_next_open()
        });
        self.settle();
    }

    fn song(&self) -> u64 {
        now(&self.player.snapshot())
    }

    fn calls(&self) -> Vec<Call> {
        self.backend.0.get().calls.clone()
    }

    #[track_caller]
    fn hear(&self, seconds: f64) {
        // Everything requested before applies to what is heard now.
        self.settle();
        self.desk.hear(Duration::from_secs_f64(seconds));
        self.settle();
    }
}

fn source() -> Source {
    Source {
        origin: Origin::Playlist(PlaylistId(1)),
        name: "a playlist".into(),
        scene: Scene::Liked,
    }
}

fn track(song: u64) -> Track {
    Track::Song(SongId(song))
}

fn now(snapshot: &Snapshot) -> u64 {
    number(snapshot.queue.current().unwrap().track)
}

/// The songs that were played for some time, in order.
fn songs(heard: &[f32]) -> Vec<u64> {
    let mut songs = Vec::new();
    // A fade passes through the levels of other songs without staying there.
    for part in heard.chunk_by(|a, b| (a - b).abs() < 1e-6) {
        let song = (part[0] / level(1)).round() as u64;
        let lasts = part.len() >= 480 && part[0] != 0.0;
        if lasts && is_level(part[0], song) && songs.last() != Some(&song) {
            songs.push(song);
        }
    }
    songs
}

fn details(id: u64, album: u64) -> Song {
    Song {
        id: SongId(id),
        title: "".into(),
        subtitle: None,
        artists: [].into(),
        album: AlbumRef {
            id: AlbumId::nonzero(album),
            name: "".into(),
            artwork: Artwork::None,
        },
        duration: Duration::from_secs(2),
        disc: 0,
        number: 0,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    }
}

fn refusals(kind: ErrorKind, count: usize) -> VecDeque<ErrorKind> {
    [kind].repeat(count).into()
}
