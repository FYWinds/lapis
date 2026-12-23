//! Code shared by the examples that talk to the service. They stop at the first
//! problem.

use std::{
    env, io,
    io::Write,
    path::PathBuf,
    process::{Command, ExitCode},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub use futures_lite::future::block_on as wait;
use lapis_api::{Api, Config, Proxy, SignServer, SignerConfig, Upkeep};
use lapis_model::{Answer, ErrorKind};

pub type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

/// Set when the client logs an error, including in background tasks.
static FAILED: AtomicBool = AtomicBool::new(false);
static WATCH: OnceLock<fn(&str)> = OnceLock::new();

/// Ends the program with the result.
pub fn finish(outcome: Outcome<()>) -> ExitCode {
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Requests in progress were canceled together with the client.
            eprintln!("\nSTOPPED, nothing more is sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

/// Logs every request from now on, and opens the session saved in `data`.
/// `watch` is called for every warning.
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
        random_device: false,
        proxy: Proxy::System,
        ways: Default::default(),
        data_dir: data,
        signer: SignerConfig {
            library: env::var_os("LAPIS_SIGN_LIBRARY").map(PathBuf::from),
            server,
        },
        upkeep: Upkeep {
            refresh,
            // The first refusal should be reported and not handled.
            recover: false,
        },
    })?)
}

/// Waits for an answer and fails at the first problem.
pub fn ask<T>(answer: Answer<T>) -> Outcome<T> {
    let value = wait(answer).map_err(|error| {
        let hint = match error.kind {
            ErrorKind::SignedOut => "The service does not accept the session.",
            ErrorKind::Verification => "The service requires human verification first.",
            ErrorKind::Offline => "The service cannot be reached.",
            ErrorKind::Protocol => "This client does not understand the answer.",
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

/// The service would see both clients as the same device, and it is not known
/// how it handles two sessions on one device.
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
