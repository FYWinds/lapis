mod caching;
mod failing;
mod files;
mod loading;
mod playing;
mod reporting;
mod roaming;

use std::{cell::Cell, collections::VecDeque};

use lapis_audio::Engine;
use lapis_model::{
    Access, AlbumId, AlbumRef, Artwork, ErrorKind, Origin, PlaylistId, Scene, SongId,
};
use tempfile::TempDir;

use super::*;
use crate::testing::{
    Call, ClockHandle, Desk, DeskHost, RATE, TestBackend, TestClock, is_level, level, md5, number,
    until, wav,
};

/// Bytes of a second of the songs that `Rig` sells.
const SECOND: u64 = RATE as u64 * 8;

/// A player with everything around it made up.
struct Rig {
    player: Player,
    desk: Arc<Desk>,
    backend: TestBackend,
    clock: Arc<TestClock>,
    /// What the statistics were told.
    heard: Arc<Mutex<Vec<Heard>>>,
}

struct Setup {
    backend: TestBackend,
    listener: Option<Listener>,
    cache: Option<CacheConfig>,
    files: Option<Arc<dyn LocalFiles>>,
    on_better: Option<OnBetter>,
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
            queue: Queue::new(1).into(),
            // Songs are told apart by how loud they are.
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
        let config = Config {
            backend: Arc::new(self.backend.clone()),
            listener: self.listener,
            cache: self.cache,
            files: self.files,
            on_better: self.on_better,
            on_heard: Some(Box::new(move |heard| told.lock().unwrap().push(heard))),
            queue: self.queue,
            settings: self.settings,
        };
        let host = DeskHost(desk.clone());
        let handle = Arc::new(ClockHandle(clock.clone()));
        let player = Player::build(config, handle, |on_event| {
            Engine::with_host(move || Ok(host), on_event)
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
        }
    }
}

impl Rig {
    /// With songs of two seconds each that can be bought.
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

    /// Puts another account in place, with nothing to play.
    fn switch_to(&self, listener: Option<Listener>) -> Paused {
        self.player.switch_account(listener, Queue::new(1).into())
    }

    /// Makes time pass, and lets everything happen that was waiting for it.
    fn pass(&self, time: Duration) {
        self.clock.pass(time);
        self.settle();
    }

    /// Lets the player do all there is to do for it now. Its thread takes one
    /// after the other, and what that leads to comes in the next round.
    fn settle(&self) {
        for _ in 0..3 {
            block_on(self.player.executor.spawn(async {}));
        }
    }

    /// Waits until something is true of the player. Everything it can be true
    /// of comes with a change of the snapshot, or shortly after a call.
    #[track_caller]
    fn until(&self, what: &str, is: impl Fn(&Core) -> bool) {
        let core = || self.player.shared.core();
        until(
            || is(&core()),
            || {
                let state = core().snapshot().state;
                format!("{what}. Now {state:?}, {:?}", self.calls())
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
        let what = format!("failed because of {kind:?}");
        self.until(
            &what,
            |core| matches!(core.snapshot().state, PlayState::Failed(error) if error.kind == kind),
        );
    }

    /// Lets a little be heard at a time until the current song is known to
    /// play. At first that may still be the end of the one before.
    #[track_caller]
    fn until_playing(&self) {
        let looks = Cell::new(0);
        self.until("the song plays", |core| {
            // Word of what was heard takes a moment to come here.
            looks.set(looks.get() + 1);
            if self.desk.is_done() && looks.get() % 5 == 1 {
                self.desk.allow(Duration::from_millis(10));
            }
            core.has_started() && core.snapshot().state == PlayState::Playing
        });
    }

    /// Waits until the engine knows what comes next and is ready for it.
    #[track_caller]
    fn until_next_is(&self, song: u64) {
        self.until_playing();
        self.until(&format!("song {song} is next"), |core| {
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

/// The songs that were heard for some time, one after the other.
fn songs(heard: &[f32]) -> Vec<u64> {
    let mut songs = Vec::new();
    // A fade comes past the levels of others, but does not stay there.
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
