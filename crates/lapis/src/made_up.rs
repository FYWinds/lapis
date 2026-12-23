//! The engine and the services on made-up data, for tests of the interface.

use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::thread;
use std::time::{Duration, Instant};

use async_channel::Receiver;
use futures_lite::future::block_on;
use gpui::{App, TestAppContext};
use lapis_store::settings::Appearance;
use tempfile::TempDir;

use crate::app::{looks, scale::Scale};
use crate::engine::{Engine, Ground, Notice, Source, Taken};
use crate::services::{self, Services};
use lapis_fixtures::{FakeBackend, Scene};

/// Hold on to it for as long as anything is asked, and get it before whatever
/// may hold on to a part of the application.
pub struct World {
    pub backend: Arc<FakeBackend>,
    cx: TestAppContext,
    /// Until the end.
    engine: Option<Arc<Engine>>,
    /// Everything is kept in there.
    _dir: TempDir,
}

impl Drop for World {
    /// Ends the application and then the engine: the directory stays if a file in
    /// it is still open.
    fn drop(&mut self) {
        // A failure may have left the application in the middle of something.
        if thread::panicking() {
            return;
        }
        let Some(engine) = self.engine.take() else {
            return;
        };
        let cx = &mut self.cx;
        cx.quit();
        until(cx, "the last who uses the engine", |cx| {
            Arc::strong_count(&engine) == 1 + usize::from(cx.has_global::<Services>())
        });
        let closed = engine.closed();
        cx.update(App::clear_globals);
        drop(engine);
        // Nothing may go on without the services. What was going to is dropped,
        // with the records it had.
        cx.dispatcher.drain_tasks();
        come(cx, "the end of the records", closed);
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

/// The engine alone, for what is to do without the services.
pub fn engine(scene: Scene, cx: &mut TestAppContext) -> (World, Arc<Engine>, Receiver<Notice>) {
    // The engine has threads of its own.
    cx.executor().allow_parking();
    lapis_fixtures::answer_at_once();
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

/// Only something that never ends takes this long.
const PATIENCE: Duration = Duration::from_secs(20);

/// Says what did not come when the test ends over it.
struct Wanted<'a>(&'a str);

impl Drop for Wanted<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            eprintln!("never came: {}", self.0);
        }
    }
}

/// Goes on until something is so. It is looked at again whenever anything has
/// happened, also on threads the test knows nothing of. No time passes: what
/// waits for a timer needs the clock of the test to be advanced.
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

/// Goes on until something has come.
#[track_caller]
fn come(cx: &TestAppContext, what: &str, something: impl Future<Output = ()>) {
    let _wanted = Wanted(what);
    let begun = Instant::now();
    let mut something = pin!(something);
    cx.foreground_executor().block_test(poll_fn(|context| {
        let come = something.as_mut().poll(context);
        assert!(
            come.is_ready() || begun.elapsed() < PATIENCE,
            "it goes on without an end"
        );
        come
    }));
}
