//! The services over a made-up account, for tests of what the interface knows.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use gpui::{App, TestAppContext};
use lapis_store::settings::Appearance;
use tempfile::TempDir;

use crate::engine::{Engine, Ground, Source, Taken};
use crate::fixtures::{FakeBackend, Scene};
use crate::services::{self, Services};

const PATIENCE: Duration = Duration::from_secs(20);

/// The services are gone when it is dropped.
pub struct World {
    pub backend: Arc<FakeBackend>,
    pub cx: TestAppContext,
    /// Goes last.
    _dir: TempDir,
}

impl World {
    pub fn new(scene: Scene, cx: &TestAppContext) -> Self {
        let cx = cx.clone();
        let dir = tempfile::tempdir().expect("a directory");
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
        let (engine, notices) = opened.expect("the engine");
        // The service and the database answer from threads of their own.
        cx.executor().allow_parking();
        cx.update(|cx| {
            lapis_ui::init(cx, services::looks(&Appearance::default()));
            services::install(engine, notices, cx);
        });
        Self {
            backend,
            cx,
            _dir: dir,
        }
    }

    #[track_caller]
    pub fn until(&mut self, what: &str, is: impl Fn(&App) -> bool) {
        let begun = Instant::now();
        loop {
            self.cx.run_until_parked();
            if self.cx.read(&is) {
                return;
            }
            assert!(begun.elapsed() < PATIENCE, "never came: {what}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let engine = self.cx.update(|cx| {
            let engine = services::engine(cx);
            cx.remove_global::<Services>();
            engine
        });
        Engine::close(engine.expect("nobody else ends it"));
    }
}
