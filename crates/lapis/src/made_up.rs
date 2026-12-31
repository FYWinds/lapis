//! Runs the engine and the services on mock data, for interface tests.

use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use futures_lite::future::block_on;
use gpui::{App, TestAppContext, VisualTestContext};
use lapis_store::settings::{Appearance, Motion};
use tempfile::TempDir;

use crate::app::{debug_panel, looks, scale::Scale};
use crate::engine::{Engine, Ground, Notice, Source, Taken};
use crate::services::{self, Services, services};
use crate::shell::{Shell, route::Route};
use lapis_fixtures::{FakeBackend, Scene};

/// Keep this alive for the whole test, and create it before anything that may
/// hold a part of the application, so that it is dropped last.
pub struct World {
    pub backend: Arc<FakeBackend>,
    cx: TestAppContext,
    /// `None` once it is being dropped.
    engine: Option<Arc<Engine>>,
    /// The data directory of the test.
    _dir: TempDir,
}

impl Drop for World {
    /// Quits the application, then closes the engine. The directory cannot be
    /// deleted while a file in it is open.
    fn drop(&mut self) {
        // After a failure the application may be in an inconsistent state.
        if thread::panicking() {
            return;
        }
        let Some(engine) = self.engine.take() else {
            return;
        };
        let cx = &mut self.cx;
        cx.quit();
        until(cx, "the last reference to the engine", |cx| {
            Arc::strong_count(&engine) == 1 + usize::from(cx.has_global::<Services>())
        });
        let closed = engine.closed();
        cx.update(App::clear_globals);
        drop(engine);
        // No task can run without the services. Drop the pending ones, which also
        // releases the records they hold.
        cx.dispatcher.drain_tasks();
        come(cx, "the records to close", closed);
    }
}

pub fn start(cx: &mut TestAppContext) -> World {
    start_in(Scene::Usual, cx)
}

pub fn start_in(scene: Scene, cx: &mut TestAppContext) -> World {
    let (world, engine, notices) = engine(scene, cx);
    cx.update(|cx| services::install(engine, notices, cx));
    world
}

/// Starts only the engine, for tests that do not need the services.
pub fn engine(scene: Scene, cx: &mut TestAppContext) -> (World, Arc<Engine>, Receiver<Notice>) {
    // The engine has its own threads.
    cx.executor().allow_parking();
    lapis_fixtures::answer_at_once();
    let dir = tempfile::tempdir().expect("cannot create a temporary directory");
    let backend = Arc::<FakeBackend>::default();
    backend.set_scene(scene);
    let source = Source::MadeUp {
        backend: backend.clone(),
        dir: dir.path().join("data"),
    };
    let Ok(Taken::Ours(ground)) = Ground::take(&source) else {
        panic!("cannot take a new directory");
    };
    let opened = block_on(Engine::open(Arc::new(ground), source));
    let (engine, notices) = opened.expect("cannot open the engine");
    let engine = Arc::new(engine);
    cx.update(|cx| {
        looks::init(&Appearance::default(), cx);
        cx.set_global(Scale::default());
        crate::dev::install(cx);
    });
    let world = World {
        backend,
        cx: cx.clone(),
        engine: Some(engine.clone()),
        _dir: dir,
    };
    (world, engine, notices)
}

/// Opens the main window without animations. Its shortcuts work.
pub fn shell(cx: &mut TestAppContext) -> &mut VisualTestContext {
    cx.update(|cx| {
        services(cx).engine.preferences().update(|settings| {
            settings.remembered.welcomed = true;
            settings.appearance.motion = Motion::Reduced;
        });
    });
    until(cx, "the settings", |cx| {
        services(cx).settings.read(cx).remembered.welcomed
    });
    let (_, cx) = cx.add_window_view(|window, cx| {
        debug_panel::attach(window, cx);
        Shell::new(Route::Collection, window, cx)
    });
    cx.run_until_parked();
    cx
}

/// Timeout for waiting. Nothing in the tests takes this long normally.
const PATIENCE: Duration = Duration::from_secs(20);

/// Prints what the test was waiting for if it fails.
struct Wanted<'a>(&'a str);

impl Drop for Wanted<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            eprintln!("still waiting for: {}", self.0);
        }
    }
}

/// Runs the application until `is` returns true. It is checked again after every
/// event, including those from threads the test does not control. The test clock
/// does not advance; do that separately if something waits for a timer.
#[track_caller]
pub fn until(cx: &mut TestAppContext, what: &str, is: impl Fn(&App) -> bool) {
    let is_so = poll_fn(|_| {
        if cx.read(&is) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    });
    come(cx, what, is_so);
}

/// Runs the application until `something` completes.
#[track_caller]
fn come(cx: &TestAppContext, what: &str, something: impl Future<Output = ()>) {
    let _wanted = Wanted(what);
    let begun = Instant::now();
    let mut something = pin!(something);
    cx.foreground_executor().block_test(poll_fn(|context| {
        let come = something.as_mut().poll(context);
        assert!(
            come.is_ready() || begun.elapsed() < PATIENCE,
            "timed out waiting for {what}"
        );
        come
    }));
}
