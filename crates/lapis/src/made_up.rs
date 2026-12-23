//! The engine and the services on made-up data, for tests of the interface.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use futures_lite::future::block_on;
use gpui::{App, TestAppContext};
use lapis_store::settings::Appearance;
use tempfile::TempDir;

use crate::app::{looks, scale::Scale};
use crate::engine::{Engine, Ground, Notice, Source, Taken};
use crate::services;
use lapis_fixtures::{FakeBackend, Scene};

/// Hold on to it for as long as anything is asked.
pub struct World {
    pub backend: Arc<FakeBackend>,
    /// Everything is kept in there.
    _dir: TempDir,
}

pub fn start(cx: &mut TestAppContext) -> World {
    start_in(Scene::Usual, cx)
}

pub fn start_in(scene: Scene, cx: &mut TestAppContext) -> World {
    let (world, engine, notices) = engine(scene, cx);
    cx.update(|cx| services::install(engine, notices, cx));
    world
}

/// The engine alone, for what is to do without the services.
pub fn engine(scene: Scene, cx: &mut TestAppContext) -> (World, Engine, Receiver<Notice>) {
    // The engine has threads of its own.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("there is a place for files");
    let backend = Arc::<FakeBackend>::default();
    backend.set_scene(scene);
    let source = Source::MadeUp {
        backend: backend.clone(),
        dir: dir.path().join("data"),
    };
    let Ok(Taken::Ours(ground)) = Ground::take(&source) else {
        panic!("the directory is new");
    };
    let opened = block_on(Engine::open(Arc::new(ground), source));
    let (engine, notices) = opened.expect("the engine runs");
    cx.update(|cx| {
        looks::init(&Appearance::default(), cx);
        cx.set_global(Scale::default());
        crate::dev::install(cx);
    });
    (World { backend, _dir: dir }, engine, notices)
}

const STEP: Duration = Duration::from_millis(5);

/// Goes on until something is so. The made-up service takes its time, on
/// threads the test knows nothing of; the timers of the test keep up with it.
#[track_caller]
pub fn until(cx: &mut TestAppContext, what: &str, is: impl Fn(&App) -> bool) {
    let begun = Instant::now();
    loop {
        cx.run_until_parked();
        if cx.read(&is) {
            return;
        }
        assert!(
            begun.elapsed() < Duration::from_secs(20),
            "never came: {what}"
        );
        thread::sleep(STEP);
        cx.executor().advance_clock(STEP);
    }
}
