//! Plays songs of one of the account's playlists, on the terminal, with the
//! session that the console of `lapis-api` signed in with. Without `--aloud`
//! everything happens as usual, but no sound device is opened.
//!
//! Sends nothing without `--live`, and logs every request with it. The first
//! thing that goes wrong ends it: from then on nothing is sent.

use std::{
    env,
    future::Future,
    io::{self, Write},
    path::PathBuf,
    process::{Command, ExitCode},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_lite::{StreamExt, future::block_on};
use lapis_api::{Api, Config as ApiConfig, SignServer, SignerConfig, Upkeep, saved_identity};
use lapis_audio::{Device, DeviceId, Host, MakeRenderer, OutputError};
use lapis_device::Identity;
use lapis_model::{
    Account, Answer, AudioRequest, AudioStream, Backend, Error, ErrorKind, LoginCode, LoginStep,
    Media, MediaRequest, PlayState, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, Quality,
    Result, Scene, SessionEnd, Song, SongId,
};
use lapis_player::{
    CacheConfig, Config, Player, Settings,
    queue::{Candidate, Origin, Queue, Source, Track},
};

const HELP: &str = "\
cargo run -p lapis-player --example play -- [options]

  --live            talk to the service; without it nothing is sent
  --data <dir>      where the console of lapis-api keeps the session
                    (default: %LOCALAPPDATA%\\lapis-console)
  --playlist <n>    play the nth playlist (default: 1)
  --song <n>        begin with its nth entry (default: 1)
  --songs <n>       stop after this many songs (default: 1)
  --seconds <n>     go to the next song after this long (default: at its end)
  --aloud           use the sound device; without it nothing is heard
  --volume <0..1>   amplitude (default: 0.05)
  --quality <name>  standard, higher, exhigh, lossless or hires (default: exhigh)
  --cache           keep the files, in <data>\\audio
  --titles          show what the songs are called

Run the console first to sign in:
  cargo run -p lapis-api --example console -- --live

Signed requests, when these are set:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

struct Options {
    live: bool,
    data: PathBuf,
    playlist: usize,
    song: usize,
    songs: usize,
    seconds: Option<Duration>,
    aloud: bool,
    volume: f32,
    quality: Quality,
    cache: bool,
    titles: bool,
}

/// Set by anything that is reported as an error, also in the background.
static FAILED: AtomicBool = AtomicBool::new(false);

type Outcome<T> = std::result::Result<T, Box<dyn std::error::Error>>;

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
    warn_of_the_official_client()?;

    let backend = Arc::new(OneStrike(open(options)?));
    if ask(backend.account())?.is_none() {
        return Err("There is no session. Sign in with the console of lapis-api first.".into());
    }
    let lists = ask(backend.my_playlists())?;
    let list = nth(&lists, options.playlist).ok_or("no such playlist")?;
    let playlist = ask(backend.playlist(list.id))?;
    let first = options.song.checked_sub(1).ok_or("songs count from 1")?;
    if first >= playlist.entries.len() {
        return Err("no such song".into());
    }

    let config = Config {
        backend: backend.clone(),
        cache: options
            .cache
            .then(|| CacheConfig::new(options.data.join("audio"))),
        queue: Queue::new(seed()),
        from: Duration::ZERO,
        settings: Settings {
            volume: options.volume,
            quality: options.quality,
            ..Settings::default()
        },
    };
    let player = if options.aloud {
        Player::new(config)?
    } else {
        Player::with_host(|| Ok(Nowhere), config)?
    };
    let songs = details(&*backend, &playlist, first, options.songs)?;
    player.learn(&songs);
    let entries = playlist.entries.iter().map(|entry| entry.song);
    let source = Source {
        origin: Origin::Playlist(list.id),
        name: list.title.clone(),
        scene: match list.kind {
            PlaylistKind::Liked => Scene::Liked,
            _ => Scene::Elsewhere,
        },
    };
    player
        .play(entries.map(Candidate::from), Some(first), source)
        .map_err(|refused| format!("this song cannot be played: {refused:?}"))?;
    listen(&player, options, &songs)
}

/// An output that takes the samples as fast as they would be heard and throws
/// them away.
struct Nowhere;

struct Running(Arc<AtomicBool>);

impl lapis_audio::Stream for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl Host for Nowhere {
    fn devices(&mut self) -> Vec<Device> {
        vec![Device {
            id: DeviceId("nowhere".into()),
            name: "nowhere".into(),
            is_default: true,
        }]
    }

    fn watch(&mut self, _: Box<dyn Fn() + Send + Sync>) {}

    fn open(
        &mut self,
        _: &DeviceId,
        renderer: MakeRenderer<'_>,
        _: Box<dyn Fn() + Send>,
    ) -> std::result::Result<Box<dyn lapis_audio::Stream>, OutputError> {
        const RATE: u32 = 48_000;
        const FRAMES: u32 = 480;
        let mut renderer = renderer(RATE);
        let running = Arc::new(AtomicBool::new(true));
        let goes_on = running.clone();
        thread::spawn(move || {
            let mut block = [0.0; 2 * FRAMES as usize];
            let mut due = Instant::now();
            while goes_on.load(Ordering::Relaxed) {
                renderer.render(&mut block, 2, Duration::ZERO);
                due += Duration::from_secs(1) * FRAMES / RATE;
                thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        });
        Ok(Box::new(Running(running)))
    }
}

/// Prints how it goes every second until enough was played.
fn listen(player: &Player, options: &Options, songs: &[Song]) -> Outcome<()> {
    let mut current = None;
    let mut count = 0;
    let mut since = Instant::now();
    let mut told = None;
    loop {
        check()?;
        let snapshot = player.snapshot();
        if let PlayState::Failed(error) = &snapshot.state {
            return Err(format!("the song does not play: {error}").into());
        }
        let track = snapshot.queue.current().map(|entry| entry.track);
        if track != current {
            (current, since) = (track, Instant::now());
            count += 1;
            if count > options.songs {
                println!("Done.");
                return Ok(());
            }
            print!("song {count} of {}", options.songs);
            let title = songs
                .iter()
                .find(|song| Some(Track::Song(song.id)) == track);
            match title.filter(|_| options.titles) {
                Some(song) => println!(": {}", song.title),
                None => println!(),
            }
        }
        if snapshot.state == PlayState::Paused {
            println!("It paused: the list is over, or the device is gone.");
            return Ok(());
        }
        if options.seconds.is_some_and(|time| since.elapsed() >= time) {
            if count == options.songs {
                println!("Done.");
                return Ok(());
            }
            player.next();
            continue;
        }
        if told.is_none_or(|told: Instant| told.elapsed() >= Duration::from_secs(1)) {
            told = Some(Instant::now());
            let position = player.position();
            let mut line = format!(
                "{:?}  {:6.1} s of {:.1}, {:.1} to {:.1} are there",
                snapshot.state,
                position.at.as_secs_f64(),
                position.length.unwrap_or_default().as_secs_f64(),
                position.buffered.start.as_secs_f64(),
                position.buffered.end.as_secs_f64(),
            );
            if let Some(stream) = snapshot.stream {
                let excerpt = if stream.trial.is_some() {
                    ", excerpt"
                } else {
                    ""
                };
                line.push_str(&format!(
                    "  {:?}, {} kbps{excerpt}",
                    stream.quality,
                    stream.bitrate / 1000
                ));
            }
            println!("{line}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// The details of the songs that will be played, and of the one after them.
fn details(
    backend: &dyn Backend,
    playlist: &Playlist,
    first: usize,
    count: usize,
) -> Outcome<Vec<Song>> {
    let entries = playlist.entries.iter().skip(first).take(count + 1);
    let wanted: Vec<SongId> = entries.map(|entry| entry.song).collect();
    let known = |id: &SongId| playlist.songs.iter().any(|song| song.id == *id);
    if wanted.iter().all(known) {
        return Ok(playlist.songs.clone());
    }
    ask(backend.songs(wanted))
}

/// Passes everything on until something fails. After that it answers by
/// itself: neither the player nor anybody else gets to try again.
struct OneStrike(Api);

const OUT: &str = "nothing is sent after a failure";

impl OneStrike {
    fn pass<T: Send + 'static>(&self, ask: impl FnOnce(&Api) -> Answer<T>) -> Answer<T> {
        if FAILED.load(Ordering::Relaxed) {
            return Box::pin(async { Err(Error::new(ErrorKind::Server, OUT)) });
        }
        let answer = ask(&self.0);
        Box::pin(async { note(answer.await) })
    }
}

fn note<T>(result: Result<T>) -> Result<T> {
    if let Err(error) = &result {
        FAILED.store(true, Ordering::Relaxed);
        eprintln!("FAILED: {error}");
    }
    result
}

impl Backend for OneStrike {
    fn account(&self) -> Answer<Option<Account>> {
        self.pass(Api::account)
    }

    fn login_code(&self) -> Answer<LoginCode> {
        self.pass(Api::login_code)
    }

    fn login_step(&self, code: &LoginCode) -> Answer<LoginStep> {
        self.pass(|api| api.login_step(code))
    }

    fn sign_out(&self) -> Answer<()> {
        self.pass(Api::sign_out)
    }

    fn session_ended(&self) -> Answer<SessionEnd> {
        self.pass(Api::session_ended)
    }

    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        self.pass(Api::my_playlists)
    }

    fn playlist(&self, id: PlaylistId) -> Answer<Playlist> {
        self.pass(|api| api.playlist(id))
    }

    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>> {
        self.pass(|api| api.songs(ids))
    }

    fn media(&self, request: MediaRequest) -> Answer<Media> {
        self.pass(|api| api.media(request))
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let answer = self.pass(|api| api.audio(request));
        Box::pin(async move {
            let stream: AudioStream = Box::pin(answer.await?.map(note));
            Ok(stream)
        })
    }
}

fn ask<T>(answer: impl Future<Output = Result<T>>) -> Outcome<T> {
    let value = block_on(answer).map_err(|error| {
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

fn check() -> std::result::Result<(), &'static str> {
    if FAILED.load(Ordering::Relaxed) {
        return Err("Something failed; see the log above.");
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
        io::stdout().flush()?;
        if io::stdin().read_line(&mut String::new())? == 0 {
            return Err("no answer".into());
        }
    }
    Ok(())
}

fn open(options: &Options) -> io::Result<Api> {
    let server = env::var("LAPIS_SIGN_URL").ok().map(|url| SignServer {
        url,
        token: env::var("LAPIS_SIGN_TOKEN").unwrap_or_default(),
    });
    Api::new(ApiConfig {
        identity: saved_identity(&options.data, Identity::from_machine)?,
        data_dir: options.data.clone(),
        signer: SignerConfig {
            library: env::var_os("LAPIS_SIGN_LIBRARY").map(PathBuf::from),
            server,
        },
        upkeep: Upkeep {
            refresh: false,
            // The first refusal is to be seen, not answered.
            recover: false,
        },
    })
}

fn options() -> std::result::Result<Options, String> {
    let mut options = Options {
        live: false,
        data: PathBuf::new(),
        playlist: 1,
        song: 1,
        songs: 1,
        seconds: None,
        aloud: false,
        volume: 0.05,
        quality: Quality::ExHigh,
        cache: false,
        titles: false,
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
            "--songs" => options.songs = number(value()?)?,
            "--seconds" => {
                let seconds = number(value()?)?;
                options.seconds = Some(Duration::from_secs(seconds as u64));
            }
            "--aloud" => options.aloud = true,
            "--volume" => {
                let text = value()?;
                let volume = text.parse().ok();
                options.volume = volume
                    .filter(|volume| (0.0..=1.0).contains(volume))
                    .ok_or(format!("{text} is not from 0 to 1"))?;
            }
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
            "--cache" => options.cache = true,
            "--titles" => options.titles = true,
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    if options.data.as_os_str().is_empty() {
        let local = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set; use --data")?;
        options.data = PathBuf::from(local).join("lapis-console");
    }
    Ok(options)
}

fn nth<T>(items: &[T], number: usize) -> Option<&T> {
    items.get(number.checked_sub(1)?)
}

fn seed() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_nanos() as u64)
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
