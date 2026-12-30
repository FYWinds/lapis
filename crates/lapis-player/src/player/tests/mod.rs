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

use std::{cell::Cell, collections::VecDeque};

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
        let player = Player::build(config, handle, |on_device, on_event| {
            Engine::with_host(move || Ok(host), on_device, on_event)
        });
        let player = player.unwrap();
        let (executor, shared) = (player.executor.clone(), Arc::downgrade(&player.shared));
        let nudge = move || {
            let shared = shared.clone();
            let work = async move {
                if let Some(shared) = shared.upgrade() {
                    shared.core().nudge_engine();
                }
            };
            executor.spawn(work).detach();
        };
        let _ = desk.on_played.set(Box::new(nudge));
        Rig {
            player,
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

    /// Lets the player finish all pending work. Its thread runs one task after
    /// another, and follow-up tasks run in the next round.
    fn settle(&self) {
        for _ in 0..3 {
            block_on(self.player.executor.spawn(async {}));
        }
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

    /// Plays a little audio at a time until the current song is known to be
    /// playing. At first, this may still be the end of the previous one.
    #[track_caller]
    fn until_playing(&self) {
        let looks = Cell::new(0);
        self.until("the song to play", |core| {
            // The state is updated slightly after the audio was played.
            looks.set(looks.get() + 1);
            if self.desk.is_done() && looks.get() % 5 == 1 {
                self.desk.allow(Duration::from_millis(10));
            }
            core.has_started() && core.snapshot().state == PlayState::Playing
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
    }

    fn song(&self) -> u64 {
        now(&self.player.snapshot())
    }

    fn calls(&self) -> Vec<Call> {
        self.backend.0.get().calls.clone()
    }

    #[track_caller]
    fn hear(&self, seconds: f64) {
        self.desk.hear(Duration::from_secs_f64(seconds));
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
