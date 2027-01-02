//! Tests of the whole crate against a mock service on this machine.
//!
//! Each domain has a file with its tests and a `serve` function, which sets the
//! usual answers of the domain's endpoints.

mod accounts;
mod audio;
mod catalog;
mod client;
pub mod clock;
mod cloud;
mod discovery;
mod library;
mod messages;
mod playback;
#[cfg(feature = "probe")]
mod probe;
mod proxy;
mod reports;
mod search;
mod server;
mod signing;
mod social;
mod wiki;

use std::{
    ops::Deref,
    path::Path,
    sync::{Arc, Mutex, Once, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

use clock::{TestClock, eventually, poll_until, tell, wait_for};
// Not tokio's, because answers must work without it.
use futures_lite::future::block_on;
use lapis_device::Identity;
use lapis_model::{Accounts, LoginStep, MediaRequest, Quality, Scene, SongId, Track};
use server::{Listener, Service};

use crate::{
    Api, Config, Proxy, SignerConfig, Upkeep, client::Tuning, playback::audio::HOST_GROUPS, signer,
};

/// Part of everything that must not appear in logs and errors.
const SECRET: &str = "5EC2E7";

/// How long an expected event may take on a busy machine. Only a failing test
/// waits this long.
const PATIENCE: Duration = Duration::from_secs(60);

static LOG: Mutex<String> = Mutex::new(String::new());

fn collect_logs() {
    struct Collector;
    impl log::Log for Collector {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
            log.push_str(&format!("{}: {}\n", record.target(), record.args()));
        }
        fn flush(&self) {}
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Collector).expect("the only logger");
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn identity() -> Identity {
    Identity {
        device_id: format!("{SECRET}{}", "0".repeat(46)),
        client_sign: format!("{SECRET}@@@DISK@@@@@@uuid"),
        mode: "Model; X1".to_owned(),
    }
}

/// The pause between two rounds of sending reports.
const PAUSE: Duration = Duration::from_secs(10);

/// The limits in real time are too long to ever be reached.
fn tuning(base: &str, clock: &Arc<TestClock>) -> Tuning {
    Tuning {
        clock: clock.clone(),
        base: base.to_owned(),
        machine: identity,
        connect_timeout: PATIENCE,
        // An unanswered request must outlast the test that waits for its end.
        read_timeout: 2 * PATIENCE,
        signer: signer::Patience {
            describe: PATIENCE,
            call: PATIENCE,
        },
        membership_limit: PATIENCE,
        gathering: Duration::ZERO,
        poll_interval: Duration::ZERO,
        refresh_delay: Duration::ZERO,
        silence: PATIENCE,
        host_pause: Duration::ZERO,
        logs: base.to_owned(),
        logs_connect: PATIENCE,
        report_pause: PAUSE,
        files: None,
    }
}

/// Redirects requests for the file hosts to this machine.
pub fn divert(files: reqwest::ClientBuilder, tuning: &Tuning) -> reqwest::ClientBuilder {
    let here = ([127, 0, 0, 1], tuning.files.unwrap_or_default()).into();
    HOST_GROUPS
        .into_iter()
        .flatten()
        .fold(files, |files, host| {
            files.resolve(&format!("{host}.music.126.net"), here)
        })
}

fn config(dir: &Path) -> Config {
    collect_logs();
    Config {
        random_device: false,
        proxy: Proxy::None,
        ways: Default::default(),
        data_dir: dir.to_owned(),
        signer: SignerConfig::default(),
        upkeep: STILL,
    }
}

fn sound(song: u64, quality: Quality, scene: Scene) -> MediaRequest {
    MediaRequest {
        track: Track::Song(SongId(song)),
        quality,
        scene,
    }
}

/// Polls an answer once, without waiting for it.
pub fn glance<T>(answer: &mut (impl Future<Output = T> + Unpin)) -> Option<T> {
    match std::pin::Pin::new(answer).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// Without the refresh, because it would arrive at an unpredictable time.
const STILL: Upkeep = Upkeep {
    refresh: false,
    recover: true,
};

/// Waits for its threads to end when dropped. One of them may be saving the
/// session, which must not happen after the directory was deleted.
struct Running(Api);

impl Running {
    fn start(config: Config, tuning: Tuning) -> Self {
        Self(Api::with_tuning(config, tuning).expect("an API"))
    }

    fn end(&mut self) {
        if let Some(runtime) = self.0.runtime.take() {
            runtime.shutdown_timeout(PATIENCE);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.end();
    }
}

impl Deref for Running {
    type Target = Api;

    fn deref(&self) -> &Api {
        &self.0
    }
}

struct Bench {
    api: Running,
    clock: Arc<TestClock>,
    service: Service,
    dir: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        Self::tuned(|_| ())
    }

    fn tuned(change: impl FnOnce(&mut Tuning)) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let service = Service::start();
        let clock = Arc::default();
        let mut tuning = tuning(&service.base, &clock);
        change(&mut tuning);
        Self {
            api: Running::start(config(dir.path()), tuning),
            clock,
            service,
            dir,
        }
    }

    /// Uses `files` in place of the hosts for uploading and downloading files.
    fn with_files(files: &Listener) -> Self {
        let port = files.base.rsplit(':').next().expect("a port");
        let port = port.parse().expect("a number");
        Self::tuned(|tuning| tuning.files = Some(port))
    }

    fn signed_in() -> Self {
        let bench = Self::new();
        bench.sign_in();
        bench
    }

    fn sign_in(&self) {
        self.service.login([803]);
        let code = block_on(self.api.login_code()).expect("a code");
        let step = block_on(self.api.login_step(&code)).expect("a step");
        assert!(matches!(step, LoginStep::Done(_)));
    }

    fn reopen(&mut self, signer: SignerConfig, upkeep: Upkeep) {
        self.api.end();
        self.clock = Arc::default();
        let config = Config {
            signer,
            upkeep,
            ..config(self.dir.path())
        };
        let tuning = tuning(&self.service.base, &self.clock);
        self.api = Running::start(config, tuning);
    }
}
