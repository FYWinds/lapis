//! Plays songs from one of the account's playlists in the terminal, using the
//! session created by the `lapis-api` console. Without `--aloud`, everything
//! runs as usual except that no sound device is opened.
//!
//! Sends nothing without `--live`, and logs every request with it. Stops at the
//! first error and sends nothing afterwards.
//!
//! `--check-report` checks whether the service accepts a playback report, and
//! whether the song appears in the history.

use std::{
    collections::HashSet,
    env,
    future::Future,
    io::{self, Write},
    path::PathBuf,
    process::{Command, ExitCode},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use futures_lite::{StreamExt, future::block_on};
use lapis_api::{Api, Config as ApiConfig, Proxy, ReportsStatus, SignServer, SignerConfig, Upkeep};
use lapis_audio::{Device, DeviceId, Host, MakeRenderer, OutputError};
use lapis_model::{
    Accounts, Answer, AudioRequest, AudioStream, Catalog, DailySong, Discovery, DislikeReason,
    Download, Error, ErrorKind, Library, Media, MediaRequest, MetIn, Origin, Picks, PlayReport,
    PlayState, Playability, Playlist, PlaylistId, PlaylistKind, Quality, RankingSpan,
    Recommendations, Reporting, Result, Roamed, Scene, Social, Song, SongId, Sound, Tag, Track,
    UserId,
};
use lapis_player::{
    CacheConfig, Config, Listener, Player, Settings,
    queue::{Candidate, Queue, Source},
};

const HELP: &str = "\
cargo run -p lapis-player --example play -- [options]

  --live            send requests to the service; nothing is sent without it
  --data <dir>      where the lapis-api console stores the session
                    (default: %LOCALAPPDATA%\\lapis-console)
  --playlist <n>    play the nth playlist (default: 1)
  --song <n>        start with the nth song of the playlist (default: 1)
  --songs <n>       stop after this many songs (default: 1)
  --seconds <n>     skip to the next song after this time (default: play to end)
  --aloud           use the sound device; playback is silent without it
  --volume <0..1>   amplitude (default: 0.05)
  --quality <name>  standard, higher, exhigh, lossless or hires (default: exhigh)
  --cache           cache the audio files in <data>\\audio
  --titles          show the song titles
  --roam            play songs chosen by the service instead of a playlist; with
                    --seconds, songs are reported as skipped
  --report          report playback to the account's history
  --check-report    requires --live and --report: silently plays one minute of a
                    chart song that the account has not played recently, checks
                    that the service accepts the reports, and looks for the song
                    in the history; the song is selected automatically

Run the console first to sign in:
  cargo run -p lapis-api --example console -- --live

To sign requests, set:
  LAPIS_SIGN_LIBRARY                  absolute path of a signing library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a signing server";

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
    roam: bool,
    report: bool,
    check_report: bool,
}

/// Set by any error, including those in the background.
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
        println!("{HELP}\n\nNothing was sent. Add --live to send requests to the service.");
        return ExitCode::SUCCESS;
    }
    match run(&options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Dropping the client has canceled all pending requests.
            eprintln!("\nSTOPPED. No more requests are sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Outcome<()> {
    log::set_logger(&Stderr).map_err(|error| error.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    warn_of_the_official_client()?;

    let backend = Arc::new(OneStrike {
        api: open(options)?,
        report: options.report,
        only: OnceLock::new(),
    });
    let Some(account) = ask(backend.pass(Api::account))? else {
        return Err("No session found. Sign in with the lapis-api console first.".into());
    };
    let config = Config {
        backend: backend.clone(),
        listener: Some(Listener {
            user: account.user.id,
            membership: account.membership,
        }),
        cache: options
            .cache
            .then(|| CacheConfig::new(options.data.join("audio"))),
        files: None,
        on_better: None,
        on_heard: None,
        on_device: None,
        on_replaced: None,
        queue: Queue::new(seed()).into(),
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
    if options.check_report {
        let result = check_report(&backend, player, account.user.id);
        println!("{:?}", backend.api.reports_status());
        return result;
    }
    if options.report {
        ask(backend.pass(|api| api.set_reporting(true)))?;
    }
    if options.roam {
        player.start_roam(Vec::new());
        return listen(&player, options, &[]);
    }

    let lists = ask(backend.pass(Api::my_playlists))?;
    let list = nth(&lists, options.playlist).ok_or("no such playlist")?;
    let playlist = ask(backend.pass(|api| api.playlist(list.id)))?;
    let first = options.song.checked_sub(1).ok_or("songs start at 1")?;
    if first >= playlist.entries.len() {
        return Err("no such song".into());
    }
    let songs = details(&backend, &playlist, first, options.songs)?;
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

/// An output that consumes samples in real time and discards them.
struct Nowhere;

struct Running(Arc<AtomicBool>);

impl lapis_audio::Stream for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl Host for Nowhere {
    fn devices(&mut self) -> std::result::Result<Vec<Device>, OutputError> {
        Ok(vec![Device {
            id: DeviceId("nowhere".into()),
            name: "nowhere".into(),
            is_default: true,
        }])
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

/// Prints the state every second until enough songs have been played.
fn listen(player: &Player, options: &Options, songs: &[Song]) -> Outcome<()> {
    let mut current = None;
    let mut count = 0;
    let mut since = Instant::now();
    let mut told = None;
    loop {
        check()?;
        let snapshot = player.snapshot();
        if let PlayState::Failed(error) = &snapshot.state {
            return Err(format!("the song cannot be played: {error}").into());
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
            let title = match track {
                Some(Track::Song(id)) => songs
                    .iter()
                    .find(|song| song.id == id)
                    .map(|song| song.title.clone())
                    .or_else(|| Some(player.picked_song(id)?.title)),
                _ => None,
            };
            match title.filter(|_| options.titles) {
                Some(title) => println!(": {title}"),
                None => println!(),
            }
        }
        if snapshot.state == PlayState::Paused {
            println!("Playback paused: the list has ended, or the device was disconnected.");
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
                "{:?}  {:6.1} s of {:.1}, buffered {:.1} to {:.1}",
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

/// How long to play the song.
const A_MINUTE: Duration = Duration::from_secs(60);
/// How long to wait for the reports. They are sent every ten seconds.
const SENDING: Duration = Duration::from_secs(60);
/// How long the service needs to add a report to the history.
const SETTLING: Duration = Duration::from_secs(20);

fn check_report(backend: &OneStrike, player: Player, user: UserId) -> Outcome<()> {
    let recent = ask(backend.pass(Api::recent_songs))?;
    let ranking = ask(backend.pass(|api| api.listening_ranking(user, RankingSpan::Week)))?;
    println!(
        "Before: {} recently played songs, {} in the weekly ranking.",
        recent.len(),
        ranking.len()
    );
    let mut played: HashSet<SongId> = recent.iter().map(|played| played.item.id).collect();
    played.extend(ranking.iter().map(|ranked| ranked.song.id));

    let groups = ask(backend.pass(Api::charts))?;
    let mut charts = groups.iter().flat_map(|group| &group.charts);
    let chart = charts.next().ok_or("no charts found")?;
    let playlist = ask(backend.pass(|api| api.playlist(chart.id)))?;
    let fits = |song: &&Song| {
        !played.contains(&song.id)
            && song.access.play == Playability::Playable
            && song.access.tag != Some(Tag::Trial)
            && song.duration >= A_MINUTE + Duration::from_secs(30)
    };
    // Playlists of other users do not include the song details.
    let first = playlist.entries.iter().take(100).map(|entry| entry.song);
    let songs = ask(backend.pass(|api| api.songs(first.collect())))?;
    let song = songs.iter().find(fits);
    let song = song.ok_or("the chart has no suitable song")?.id;
    let entries: Vec<SongId> = playlist.entries.iter().map(|entry| entry.song).collect();
    let place = entries.iter().position(|entry| *entry == song);
    let place = place.ok_or("the song is not on the chart")?;
    println!("Using number {} of the first chart.", place + 1);

    let _ = backend.only.set(song);
    ask(backend.pass(|api| api.set_reporting(true)))?;
    let old = reports_go_well(backend)?.waiting;
    if old > 0 {
        println!("{old} reports from an earlier run are pending. Sending them first.");
        all_taken(backend, old)?;
        println!("The service accepted them.");
    }

    // Play the whole chart, starting with this song.
    let (before, rest) = entries.split_at(place);
    let list = rest.iter().chain(before).copied().map(Candidate::from);
    let source = Source {
        origin: Origin::Playlist(playlist.summary.id),
        name: playlist.summary.title.clone(),
        scene: Scene::Elsewhere,
    };
    player.learn(&songs);
    let begun = now();
    player
        .play(list, None, source)
        .map_err(|refused| format!("the chart cannot be played: {refused:?}"))?;
    play_a_minute(backend, &player)?;
    player.next();
    // Dropping the player hands over the remaining reports.
    drop(player);

    println!("Playback finished. Waiting for both reports to be accepted.");
    all_taken(backend, old + 2)?;
    println!("The service accepted both reports.");

    thread::sleep(SETTLING);
    let recent = ask(backend.pass(Api::recent_songs))?;
    match recent.iter().position(|played| played.item.id == song) {
        Some(at) => println!(
            "The song is number {} in the history, {} s after it was started, on {:?}.",
            at + 1,
            (recent[at].at - begun) / 1000,
            recent[at].device
        ),
        None => println!("The song is NOT in the history."),
    }
    let ranking = ask(backend.pass(|api| api.listening_ranking(user, RankingSpan::Week)))?;
    match ranking.iter().find(|ranked| ranked.song.id == song) {
        Some(ranked) => println!(
            "The weekly ranking lists the song with {} plays.",
            ranked.play_count
        ),
        None => println!("The song is not in the weekly ranking."),
    }
    Ok(())
}

/// Waits until the service has accepted this many reports of this run.
fn all_taken(backend: &OneStrike, count: usize) -> Outcome<()> {
    let start = Instant::now();
    loop {
        let status = reports_go_well(backend)?;
        if status.waiting == 0 && status.taken >= count {
            return Ok(());
        }
        if start.elapsed() > SENDING {
            return Err(format!(
                "Timed out while sending: {} reports are pending. They will be sent by the next \
                 run with --report.",
                status.waiting
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn play_a_minute(backend: &OneStrike, player: &Player) -> Outcome<()> {
    let asked = Instant::now();
    let mut since = None;
    loop {
        reports_go_well(backend)?;
        let snapshot = player.snapshot();
        match snapshot.state {
            PlayState::Playing => {
                if snapshot.stream.is_some_and(|stream| stream.trial.is_some()) {
                    return Err("only an excerpt can be played".into());
                }
                if since.get_or_insert_with(Instant::now).elapsed() >= A_MINUTE {
                    return Ok(());
                }
            }
            PlayState::Loading if asked.elapsed() < 2 * A_MINUTE => {}
            other => return Err(format!("the song cannot be played: {other:?}").into()),
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Disables reporting as soon as the service rejects a report.
fn reports_go_well(backend: &OneStrike) -> Outcome<ReportsStatus> {
    let status = backend.api.reports_status();
    if status.refused > 0 {
        // Do not use `pass`, because this also has to work after a failure.
        block_on(backend.api.set_reporting(false))?;
        return Err("The service rejected a report. Reporting is now disabled.".into());
    }
    if status.failures > 0 {
        return Err(format!(
            "The service did not respond, and there is no retry: {} reports are pending. They \
             will be sent by the next run with --report.",
            status.waiting
        )
        .into());
    }
    check()?;
    Ok(status)
}

/// The details of the songs to play, and of the one after them.
fn details(
    backend: &OneStrike,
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
    ask(backend.pass(|api| api.songs(wanted)))
}

/// Forwards all calls until the first failure. After that, it returns an error
/// itself, so that neither the player nor other code can retry.
struct OneStrike {
    api: Api,
    /// Whether to report playback to the service.
    report: bool,
    /// If set, reports about other songs are discarded.
    only: OnceLock<SongId>,
}

const OUT: &str = "no requests are sent after a failure";

impl OneStrike {
    fn pass<T: Send + 'static>(&self, ask: impl FnOnce(&Api) -> Answer<T>) -> Answer<T> {
        if FAILED.load(Ordering::Relaxed) {
            return Box::pin(async { Err(Error::new(ErrorKind::Server, OUT)) });
        }
        let answer = ask(&self.api);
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

impl Sound for OneStrike {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        self.pass(|api| api.media(request))
    }

    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        self.pass(|api| api.download(track, quality))
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let answer = self.pass(|api| api.audio(request));
        Box::pin(async move {
            let stream: AudioStream = Box::pin(answer.await?.map(note));
            Ok(stream)
        })
    }
}

impl Recommendations for OneStrike {
    fn heartbeat(&self, seed: SongId) -> Answer<Picks> {
        self.pass(|api| api.heartbeat(seed))
    }

    fn roam(&self, like: Vec<SongId>) -> Answer<Picks> {
        self.pass(|api| api.roam(like))
    }

    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()> {
        self.pass(|api| api.skip_roamed(skipped, listened))
    }

    fn dislike_reasons(&self, song: SongId, met: MetIn) -> Answer<Vec<DislikeReason>> {
        self.pass(|api| api.dislike_reasons(song, met))
    }

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()> {
        self.pass(|api| api.dislike_roamed(song, reason))
    }

    fn dislike_daily(
        &self,
        song: SongId,
        met: MetIn,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Answer<Option<DailySong>> {
        self.pass(|api| api.dislike_daily(song, met, alg, reason))
    }

    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()> {
        self.pass(|api| api.undo_dislike(song, reason))
    }
}

impl Reporting for OneStrike {
    fn report(&self, report: PlayReport) -> Answer<()> {
        let only = self.only.get();
        let is_other = only.is_some_and(|only| report.track != Track::Song(*only));
        if !self.report || is_other {
            return Box::pin(async { Ok(()) });
        }
        self.pass(|api| api.report(report))
    }

    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()> {
        if !self.report {
            return Box::pin(async { Ok(()) });
        }
        self.pass(|api| api.count_playlist_play(id))
    }

    fn set_reporting(&self, on: bool) -> Answer<()> {
        self.pass(|api| api.set_reporting(on))
    }
}

fn ask<T>(answer: impl Future<Output = Result<T>>) -> Outcome<T> {
    let value = block_on(answer).map_err(|error| {
        let hint = match error.kind {
            ErrorKind::SignedOut => "The service does not accept the session.",
            ErrorKind::Verification => "The service requires a CAPTCHA or similar verification.",
            ErrorKind::Offline => "The service cannot be reached.",
            ErrorKind::Protocol => "The client could not parse the response.",
            _ => "The service rejected the request.",
        };
        format!("{hint} Find out the cause before running this again.\n{error}")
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

/// The service would see both clients as the same device. It is unknown how it
/// handles two sessions there.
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
            "The official client ({NAME}) is running with the same device identity. \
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
        ways: Default::default(),
        random_device: false,
        proxy: Proxy::System,
        data_dir: options.data.clone(),
        signer: SignerConfig {
            library: env::var_os("LAPIS_SIGN_LIBRARY").map(PathBuf::from),
            server,
        },
        upkeep: Upkeep {
            refresh: false,
            // Show the first rejection instead of recovering from it.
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
        roam: false,
        report: false,
        check_report: false,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        let number = |text: String| text.parse().map_err(|_| format!("{text} is not a number"));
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
                    .ok_or(format!("{text} is not between 0 and 1"))?;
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
            "--roam" => options.roam = true,
            "--report" => options.report = true,
            "--check-report" => options.check_report = true,
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    if options.check_report {
        if options.live && !options.report {
            return Err("--check-report adds to the history and requires --report".into());
        }
        if options.aloud || options.roam || options.titles {
            return Err("--check-report cannot be used with --aloud, --roam or --titles".into());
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

/// Milliseconds since the epoch, as used by the service.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as i64)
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
