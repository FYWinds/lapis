//! The whole crate against a pretend service on this machine.
//!
//! Each domain has a file with its tests and with `serve`, which tells the
//! pretend service what the endpoints of the domain usually answer.

mod accounts;
mod audio;
mod catalog;
mod client;
mod cloud;
mod discovery;
mod library;
mod playback;
mod podcasts;
#[cfg(feature = "probe")]
mod probe;
mod proxy;
mod reports;
mod search;
mod server;
mod signing;
mod social;

use std::{
    path::Path,
    sync::{Arc, Mutex, Once, PoisonError},
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use lapis_device::Identity;
use lapis_model::{Accounts, LoginStep, MediaRequest, Quality, Scene, SongId, Track};
use server::{Listener, Service};

use crate::{
    Api, Config, Proxy, SignerConfig, Upkeep, client::Tuning, playback::audio::HOST_GROUPS, signer,
};

/// Part of everything that must not show up in logs and errors.
const SECRET: &str = "5EC2E7";

fn block_on<T>(mut answer: impl Future<Output = T> + Unpin) -> T {
    // Not tokio's: answers have to work without it.
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(value) = std::pin::Pin::new(&mut answer).poll(&mut cx) {
            return value;
        }
        thread::park();
    }
}

/// What does happen may take this long on a machine that has a lot else to do.
/// Only a failing test waits for it.
const PATIENCE: Duration = Duration::from_secs(60);

fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < limit, "never happened: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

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

fn tuning(base: &str) -> Tuning {
    Tuning {
        base: base.to_owned(),
        machine: identity,
        connect_timeout: PATIENCE,
        // An unanswered request outlasts whoever waits for its end.
        read_timeout: 2 * PATIENCE,
        signer: signer::Patience {
            describe: PATIENCE,
            call: PATIENCE,
        },
        membership_limit: PATIENCE,
        gathering: Duration::from_millis(20),
        poll_interval: Duration::from_millis(20),
        refresh_delay: Duration::ZERO,
        silence: PATIENCE,
        host_pause: Duration::from_millis(1),
        logs: base.to_owned(),
        logs_connect: PATIENCE,
        report_pause: Duration::from_millis(20),
        files: None,
    }
}

/// Sends what is meant for the hosts of files to this machine.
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
        data_dir: dir.to_owned(),
        signer: SignerConfig::default(),
        upkeep: STILL,
    }
}

fn open(dir: &Path, base: &str, signer: SignerConfig, upkeep: Upkeep) -> Api {
    let config = Config {
        signer,
        upkeep,
        ..config(dir)
    };
    Api::with_tuning(config, tuning(base)).expect("an API")
}

fn sound(song: u64, quality: Quality, scene: Scene) -> MediaRequest {
    MediaRequest {
        track: Track::Song(SongId(song)),
        quality,
        scene,
    }
}

/// Looks at an answer once, without waiting for it.
fn glance<T>(answer: &mut (impl Future<Output = T> + Unpin)) -> Option<T> {
    match std::pin::Pin::new(answer).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// Without the refresh, whose time of arrival nobody can tell.
const STILL: Upkeep = Upkeep {
    refresh: false,
    recover: true,
};

struct Bench {
    api: Api,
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
        let mut tuning = tuning(&service.base);
        change(&mut tuning);
        let api = Api::with_tuning(config(dir.path()), tuning).expect("an API");
        Self { api, service, dir }
    }

    /// With somebody else in the place of the hosts files go to and come from.
    fn with_files(files: &Listener) -> Self {
        let port = files.base.rsplit(':').next().expect("a port");
        let port = port.parse().expect("a number");
        Self::tuned(|tuning| tuning.files = Some(port))
    }

    /// Goes on as somebody who soon gives up a service that is silent.
    fn lose_patience(&mut self) {
        let tuning = Tuning {
            read_timeout: Duration::from_secs(1),
            ..tuning(&self.service.base)
        };
        self.api = Api::with_tuning(config(self.dir.path()), tuning).expect("an API");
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
        self.api = open(self.dir.path(), &self.service.base, signer, upkeep);
    }
}
