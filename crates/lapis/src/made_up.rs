//! The engine and the services on made-up data, for tests of the interface.

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use gpui::{App, TestAppContext};
use lapis_ui::Looks;
use tempfile::TempDir;

use crate::engine::{Engine, Ground, Source, Taken};
use crate::fixtures::FakeBackend;
use crate::services;

/// Everything is kept in the directory, so hold on to it.
pub fn start(cx: &mut TestAppContext) -> TempDir {
    // The engine has threads of its own.
    cx.executor().allow_parking();
    let dir = tempfile::tempdir().expect("there is a place for files");
    let source = Source::MadeUp {
        backend: Arc::<FakeBackend>::default(),
        dir: dir.path().join("data"),
    };
    let Ok(Taken::Ours(ground)) = Ground::take(&source) else {
        panic!("the directory is new");
    };
    let opened = block_on(Engine::open(Arc::new(ground), source));
    let (engine, notices) = opened.expect("the engine runs");
    cx.update(|cx| {
        lapis_ui::init(cx, Looks::default());
        crate::install_experiments(cx);
        services::install(engine, notices, cx);
    });
    dir
}

/// Goes on until something is so. The made-up service takes its time, on
/// threads the test knows nothing of.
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
        thread::sleep(Duration::from_millis(5));
    }
}
