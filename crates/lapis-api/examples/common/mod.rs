//! What the examples that talk to the service have in common: they stop at the
//! first thing that is wrong.

use std::{
    env, io,
    io::Write,
    path::PathBuf,
    pin::pin,
    process::{Command, ExitCode},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{SystemTime, UNIX_EPOCH},
};

use lapis_api::{Api, Config, SignServer, SignerConfig, Upkeep, saved_identity};
use lapis_device::Identity;
use lapis_model::{Answer, ErrorKind};

pub type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

/// Set by anything the client reports as an error, also from the background.
static FAILED: AtomicBool = AtomicBool::new(false);
static WATCH: OnceLock<fn(&str)> = OnceLock::new();

/// Ends the program with what became of it.
pub fn finish(outcome: Outcome<()>) -> ExitCode {
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Everything that is still under way went with the client.
            eprintln!("\nSTOPPED, nothing more is sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

/// Logs every request from here on, and opens the session kept in `data`.
/// `watch` gets to see the warnings as well.
pub fn start(data: Option<PathBuf>, refresh: bool, watch: fn(&str)) -> Outcome<Api> {
    WATCH.set(watch).map_err(|_| "started twice")?;
    log::set_logger(&Stderr).map_err(|error| error.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    warn_of_the_official_client()?;
    open(data, refresh)
}

pub fn open(data: Option<PathBuf>, refresh: bool) -> Outcome<Api> {
    let data = match data {
        Some(data) => data,
        None => {
            let local = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set; use --data")?;
            PathBuf::from(local).join("lapis-console")
        }
    };
    let server = env::var("LAPIS_SIGN_URL").ok().map(|url| SignServer {
        url,
        token: env::var("LAPIS_SIGN_TOKEN").unwrap_or_default(),
    });
    Ok(Api::new(Config {
        identity: saved_identity(&data, Identity::from_machine)?,
        data_dir: data,
        signer: SignerConfig {
            library: env::var_os("LAPIS_SIGN_LIBRARY").map(PathBuf::from),
            server,
        },
        upkeep: Upkeep {
            refresh,
            // The first refusal is to be seen, not answered.
            recover: false,
        },
    })?)
}

/// Waits for an answer and stops at the first thing that is wrong.
pub fn ask<T>(answer: Answer<T>) -> Outcome<T> {
    let value = wait(answer).map_err(|error| {
        let hint = match error.kind {
            ErrorKind::SignedOut => "The service does not accept the session.",
            ErrorKind::Verification => "The service wants a human check first.",
            ErrorKind::Offline => "The service cannot be reached.",
            ErrorKind::Protocol => "The answer makes no sense to this client.",
            _ => "The service refused.",
        };
        format!("{hint} Find out why before running this again.\n{error}")
    })?;
    check()?;
    Ok(value)
}

pub fn check() -> Result<(), &'static str> {
    if FAILED.load(Ordering::Relaxed) {
        return Err("Something failed in the background; see the log above.");
    }
    Ok(())
}

/// Both would be the same device to the service. Nobody knows what it makes of
/// two sessions there.
fn warn_of_the_official_client() -> Outcome<()> {
    const NAME: &str = "cloudmusic.exe";
    let list = Command::new("tasklist")
        .args(["/NH", "/FO", "CSV", "/FI", &format!("IMAGENAME eq {NAME}")])
        .output()?;
    let running = String::from_utf8_lossy(&list.stdout)
        .to_ascii_lowercase()
        .contains(NAME);
    if running {
        print!(
            "The official client ({NAME}) is running as the same device. \
             Close it, then press Enter: "
        );
        confirm()?;
    }
    Ok(())
}

pub fn confirm() -> Outcome<()> {
    io::stdout().flush()?;
    if io::stdin().read_line(&mut String::new())? == 0 {
        return Err("no answer".into());
    }
    Ok(())
}

pub fn wait<T>(answer: impl Future<Output = T>) -> T {
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut answer = pin!(answer);
    loop {
        match answer.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(value) => return value,
            Poll::Pending => thread::park(),
        }
    }
}

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("lapis")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            if record.level() == log::Level::Error {
                FAILED.store(true, Ordering::Relaxed);
            }
            if record.level() == log::Level::Warn
                && let Some(watch) = WATCH.get()
            {
                watch(&record.args().to_string());
            }
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default();
            let seconds = now.as_secs() % (24 * 60 * 60);
            eprintln!(
                "{:02}:{:02}:{:02}.{:03}Z {:5} {}",
                seconds / 3600,
                seconds / 60 % 60,
                seconds % 60,
                now.subsec_millis(),
                record.level(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}
