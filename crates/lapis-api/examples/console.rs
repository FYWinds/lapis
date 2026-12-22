//! Signs in, starts again with the saved session, lists the account's
//! playlists, opens one and gets the address of one song, on the terminal.
//!
//! Sends nothing without `--live`, and logs every request with it.

use std::{
    env, io,
    io::Write,
    path::PathBuf,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use lapis_api::{Api, Config, SignServer, SignerConfig, saved_identity};
use lapis_device::Identity;
use lapis_model::{
    Account, Backend, LoginCode, LoginStep, Media, MediaRequest, Playability, PlaylistKind,
    PlaylistSummary, Quality, Scene, Song,
};
use qrcode::{QrCode, render::unicode::Dense1x2};

const HELP: &str = "\
cargo run -p lapis-api --example console -- [options]

  --live            talk to the service; without it nothing is sent
  --data <dir>      where the session and the device identity are kept
                    (default: lapis-console in the temporary directory)
  --playlist <n>    open the nth playlist (default: 1)
  --song <n>        get the address of its nth playable song (default: 1)
  --quality <name>  standard, higher, exhigh, lossless or hires (default: exhigh)
  --sign-out        forget the saved session and stop

Signed requests, when these are set:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

struct Options {
    live: bool,
    data: PathBuf,
    playlist: usize,
    song: usize,
    quality: Quality,
    sign_out: bool,
}

/// A saved session is refreshed some seconds after a start. Leaving in the
/// middle of that could lose the new one.
const REFRESHED_AFTER: Duration = Duration::from_secs(10);

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options = options()?;
    if !options.live {
        println!("{HELP}\n\nNothing was sent. Add --live to talk to the service.");
        return Ok(());
    }
    log::set_logger(&Stderr).map_err(|error| error.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);

    let mut api = open(&options)?;
    if options.sign_out {
        wait(api.sign_out())?;
        println!("Signed out.");
        return Ok(());
    }
    let account = match wait(api.account())? {
        Some(account) => {
            println!("There is a saved session.");
            account
        }
        None => {
            let account = sign_in(&api)?;
            println!("Signed in. Starting again with the saved session.");
            drop(api);
            api = open(&options)?;
            if wait(api.account())?.as_ref() != Some(&account) {
                return Err("the session was not kept".into());
            }
            account
        }
    };
    let started = Instant::now();
    println!("{} ({:?})\n", account.user.name, account.membership);

    let result = browse(&api, &options);
    println!("\nWaiting for the session to be refreshed.");
    thread::sleep(REFRESHED_AFTER.saturating_sub(started.elapsed()));
    result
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
    })
}

fn browse(api: &Api, options: &Options) -> Result<(), Box<dyn std::error::Error>> {
    // The first request that needs the account: it fails if the service does
    // not take the session.
    let lists = wait(api.my_playlists())?;
    for (at, list) in lists.iter().enumerate() {
        println!("{}", list_line(at + 1, list));
    }
    let Some(chosen) = nth(&lists, options.playlist) else {
        return Err("no such playlist".into());
    };

    let playlist = wait(api.playlist(chosen.id))?;
    let mut songs = playlist.songs;
    if songs.is_empty() {
        let first = playlist.entries.iter().take(30);
        songs = wait(api.songs(first.map(|entry| entry.song).collect()))?;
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
    let media = wait(api.media(MediaRequest {
        song: song.id,
        quality: options.quality,
        scene: match chosen.kind {
            PlaylistKind::Liked => Scene::Liked,
            _ => Scene::Elsewhere,
        },
    }))?;
    println!("\n{}\n{}", song.title, media_line(&media));
    Ok(())
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        live: false,
        data: env::temp_dir().join("lapis-console"),
        playlist: 1,
        song: 1,
        quality: Quality::ExHigh,
        sign_out: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let number = |text: String| text.parse().map_err(|_| format!("{text} is no number"));
        match arg.as_str() {
            "--live" => options.live = true,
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
            "--sign-out" => options.sign_out = true,
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    Ok(options)
}

fn sign_in(api: &Api) -> Result<Account, Box<dyn std::error::Error>> {
    loop {
        let code = wait(api.login_code())?;
        show(&code)?;
        let mut last = None;
        loop {
            let step = wait(api.login_step(&code))?;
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
        io::stdout().flush()?;
        if io::stdin().read_line(&mut String::new())? == 0 {
            return Err("not signed in".into());
        }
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
