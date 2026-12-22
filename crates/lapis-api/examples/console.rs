//! Signs in, starts again with the saved session, lists the account's
//! playlists, opens one, gets the address of one song and downloads it if asked
//! to, on the terminal.
//!
//! Sends nothing without `--live`, and logs every request with it.

use std::{
    env,
    fs::File,
    io,
    io::Write,
    path::{Path, PathBuf},
    pin::pin,
    process::{Command, ExitCode},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_util::StreamExt;
use lapis_api::{Api, Config, SignServer, SignerConfig, Upkeep, saved_identity};
use lapis_device::Identity;
use lapis_model::{
    Account, Answer, AudioRequest, Backend, ErrorKind, LoginCode, LoginStep, Media, MediaRequest,
    Playability, PlaylistKind, PlaylistSummary, Purpose, Quality, Scene, Song,
};
use md5::{Digest, Md5};
use qrcode::{QrCode, render::unicode::Dense1x2};

const HELP: &str = "\
cargo run -p lapis-api --example console -- [options]

  --live            talk to the service; without it nothing is sent
  --refresh         with --live: also exchange the saved session for a new one,
                    which happens some seconds after the start
  --data <dir>      where the session and the device identity are kept
                    (default: %LOCALAPPDATA%\\lapis-console)
  --playlist <n>    open the nth playlist (default: 1)
  --song <n>        get the address of its nth playable song (default: 1)
  --quality <name>  standard, higher, exhigh, lossless or hires (default: exhigh)
  --save <file>     also download that song and check it; the file must not exist
  --sign-out        forget the saved session and stop

Signed requests, when these are set:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

struct Options {
    live: bool,
    refresh: bool,
    data: PathBuf,
    playlist: usize,
    song: usize,
    quality: Quality,
    save: Option<PathBuf>,
    sign_out: bool,
}

/// When the refresh of a saved session is over. Leaving in the middle of it
/// could lose the new one.
const REFRESHED_AFTER: Duration = Duration::from_secs(10);

/// Set by anything the client reports as an error, also from the background.
static FAILED: AtomicBool = AtomicBool::new(false);

type Outcome<T> = Result<T, Box<dyn std::error::Error>>;

fn main() -> ExitCode {
    let options = match options() {
        Ok(options) => options,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    if !options.live {
        println!("{HELP}\n\nNothing was sent. Add --live to talk to the service.");
        return ExitCode::SUCCESS;
    }
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Everything that is still under way went with the client.
            eprintln!("\nSTOPPED, nothing more is sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Outcome<()> {
    log::set_logger(&Stderr).map_err(|error| error.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    if let Some(path) = options.save.as_ref().filter(|path| path.exists()) {
        return Err(format!("{} exists already", path.display()).into());
    }
    if !options.sign_out {
        warn_of_the_official_client()?;
    }

    let mut api = open(options)?;
    if options.sign_out {
        ask(api.sign_out())?;
        println!("Signed out here. The service still counts this device as signed in.");
        return Ok(());
    }
    let account = match ask(api.account())? {
        Some(account) => {
            println!("There is a saved session.");
            account
        }
        None => {
            let account = sign_in(&api)?;
            println!("Signed in. Starting again with the saved session.");
            drop(api);
            api = open(options)?;
            if ask(api.account())?.as_ref() != Some(&account) {
                return Err("the session was not kept".into());
            }
            account
        }
    };
    let started = Instant::now();
    println!("{} ({:?})\n", account.user.name, account.membership);

    browse(&api, options)?;
    if options.refresh {
        println!("\nWaiting for the session to be refreshed.");
        thread::sleep(REFRESHED_AFTER.saturating_sub(started.elapsed()));
        check()?;
    }
    Ok(())
}

/// Waits for an answer and stops at the first thing that is wrong.
fn ask<T>(answer: Answer<T>) -> Outcome<T> {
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

fn check() -> Result<(), &'static str> {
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

fn confirm() -> Outcome<()> {
    io::stdout().flush()?;
    if io::stdin().read_line(&mut String::new())? == 0 {
        return Err("no answer".into());
    }
    Ok(())
}

fn open(options: &Options) -> io::Result<Api> {
    let server = env::var("LAPIS_SIGN_URL").ok().map(|url| SignServer {
        url,
        token: env::var("LAPIS_SIGN_TOKEN").unwrap_or_default(),
    });
    Api::new(Config {
        identity: saved_identity(&options.data, Identity::from_machine)?,
        data_dir: options.data.clone(),
        signer: SignerConfig {
            library: env::var_os("LAPIS_SIGN_LIBRARY").map(PathBuf::from),
            server,
        },
        upkeep: Upkeep {
            refresh: options.refresh,
            // The first refusal is to be seen, not answered.
            recover: false,
        },
    })
}

fn browse(api: &Api, options: &Options) -> Outcome<()> {
    // The first request that needs the account: it fails if the service does
    // not take the session.
    let lists = ask(api.my_playlists())?;
    for (at, list) in lists.iter().enumerate() {
        println!("{}", list_line(at + 1, list));
    }
    let Some(chosen) = nth(&lists, options.playlist) else {
        return Err("no such playlist".into());
    };

    let playlist = ask(api.playlist(chosen.id))?;
    let mut songs = playlist.songs;
    if songs.is_empty() {
        let first = playlist.entries.iter().take(30);
        songs = ask(api.songs(first.map(|entry| entry.song).collect()))?;
    }
    println!(
        "\n{}: {} entries, {} songs so far",
        playlist.summary.title,
        playlist.entries.len(),
        songs.len()
    );
    for (at, song) in songs.iter().take(30).enumerate() {
        println!("{}", song_line(at + 1, song));
    }

    let playable: Vec<&Song> = songs
        .iter()
        .filter(|song| song.access.play == Playability::Playable)
        .collect();
    let Some(song) = nth(&playable, options.song) else {
        return Err("no such song".into());
    };
    let media = ask(api.media(MediaRequest {
        song: song.id,
        quality: options.quality,
        scene: match chosen.kind {
            PlaylistKind::Liked => Scene::Liked,
            _ => Scene::Elsewhere,
        },
    }))?;
    println!("\n{}\n{}", song.title, media_line(&media));
    if let Some(path) = &options.save {
        save(api, media, song, path)?;
    }
    Ok(())
}

/// Downloads the whole file in one go.
fn save(api: &Api, media: Media, song: &Song, path: &Path) -> Outcome<()> {
    let mut file = File::create_new(path)
        .map_err(|error| format!("{} cannot be created: {error}", path.display()))?;
    let expected = media.md5.clone();
    let started = Instant::now();
    let mut stream = ask(api.audio(AudioRequest {
        range: 0..media.size,
        media,
        duration: song.duration,
        purpose: Purpose::Play,
    }))?;
    let mut digest = Md5::new();
    let mut size = 0;
    while let Some(piece) = wait(stream.next()) {
        let piece = piece.map_err(|error| format!("after {size} bytes: {error}"))?;
        digest.update(&piece);
        file.write_all(&piece)?;
        size += piece.len();
    }
    file.sync_all()?;

    let digest: String = digest
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if expected.as_deref() != Some(&*digest) {
        return Err("the file is complete, but its MD5 is not the one announced".into());
    }
    println!(
        "Saved {size} bytes in {} ms to {}; the MD5 is right.",
        started.elapsed().as_millis(),
        path.display()
    );
    Ok(())
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        live: false,
        refresh: false,
        data: PathBuf::new(),
        playlist: 1,
        song: 1,
        quality: Quality::ExHigh,
        save: None,
        sign_out: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let number = |text: String| text.parse().map_err(|_| format!("{text} is no number"));
        match arg.as_str() {
            "--live" => options.live = true,
            "--refresh" => options.refresh = true,
            "--data" => options.data = value()?.into(),
            "--playlist" => options.playlist = number(value()?)?,
            "--song" => options.song = number(value()?)?,
            "--quality" => {
                options.quality = match value()?.as_str() {
                    "standard" => Quality::Standard,
                    "higher" => Quality::Higher,
                    "exhigh" => Quality::ExHigh,
                    "lossless" => Quality::Lossless,
                    "hires" => Quality::HiRes,
                    other => return Err(format!("unknown quality {other}")),
                }
            }
            "--save" => options.save = Some(value()?.into()),
            "--sign-out" => options.sign_out = true,
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    if options.data.as_os_str().is_empty() {
        let local = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set; use --data")?;
        options.data = PathBuf::from(local).join("lapis-console");
    }
    Ok(options)
}

fn sign_in(api: &Api) -> Outcome<Account> {
    loop {
        let code = ask(api.login_code())?;
        show(&code)?;
        let mut last = None;
        loop {
            let step = ask(api.login_step(&code))?;
            if last.as_ref() == Some(&step) {
                continue;
            }
            match &step {
                LoginStep::Waiting => println!("Scan the code with the app."),
                LoginStep::Scanned { name, .. } => println!("Hello {name}. Confirm on the phone."),
                LoginStep::Done(account) => return Ok(account.clone()),
                LoginStep::Expired => break,
            }
            last = Some(step);
        }
        print!("The code expired or was turned down. Enter for a new one: ");
        confirm()?;
    }
}

fn show(code: &LoginCode) -> Result<(), String> {
    let picture = QrCode::new(code.content.as_bytes())
        .map_err(|error| error.to_string())?
        .render::<Dense1x2>()
        // Terminals are dark: what is printed is the light part.
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build();
    println!("{picture}");
    Ok(())
}

fn nth<T>(items: &[T], number: usize) -> Option<&T> {
    items.get(number.checked_sub(1)?)
}

fn list_line(number: usize, list: &PlaylistSummary) -> String {
    let private = if list.private { ", private" } else { "" };
    format!(
        "{number:3}  {} ({:?}, {} songs{private})",
        list.title, list.kind, list.song_count
    )
}

fn song_line(number: usize, song: &Song) -> String {
    let artists: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
    let seconds = song.duration.as_secs();
    let mut line = format!(
        "{number:3}  {} - {}  {}:{:02}",
        song.title,
        artists.join(" / "),
        seconds / 60,
        seconds % 60
    );
    if let Some(tag) = song.access.tag {
        line.push_str(&format!("  [{tag:?}]"));
    }
    if let Playability::Blocked(why) = song.access.play {
        line.push_str(&format!("  ({why:?})"));
    }
    line
}

/// The address itself works for anybody who has it, so only its host is shown.
fn media_line(media: &Media) -> String {
    let host = media.url.split('/').nth(2).unwrap_or_default();
    let mut line = format!(
        "{host}  {:?} {:?}  {} kbps  {} bytes",
        media.quality,
        media.container,
        media.bitrate / 1000,
        media.size
    );
    if let Some(trial) = media.trial {
        line.push_str(&format!("  excerpt {:?} to {:?}", trial.start, trial.end));
    }
    line
}

fn wait<T>(answer: impl Future<Output = T>) -> T {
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
