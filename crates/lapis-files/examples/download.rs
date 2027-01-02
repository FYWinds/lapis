//! Downloads two of the account's liked songs, one as a plain file and one as an
//! `.ncm` file, using the session created by the `console` example of `lapis-api`.
//! Each download is paused and resumed once. The files are then read back like
//! any other file and decoded completely.
//!
//! Sends nothing without `--live`, and logs every request with it. Stops at the
//! first error and sends nothing after that.

use std::{
    collections::{BTreeSet, HashMap},
    env,
    future::Future,
    io::{self, BufReader, Cursor, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::Poll,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use blocking::unblock;
use bytes::Bytes;
use futures_lite::{StreamExt, future::block_on, stream};
use lapis_api::{Api, Config, Proxy, SignServer, SignerConfig, Upkeep};
use lapis_files::{
    AudioFile, DOWNLOADS_SCHEMA, DownloadSettings, Downloaded, Downloads, DownloadsConfig, Format,
    Item, JobId, JobState, LOUDNESS_SCHEMA, Meter, Note, NoteKind, parse_lyrics,
};
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, AudioRequest, AudioStream, Catalog,
    Cursor as Place, Download, Error, ErrorKind, FileTags, Library, Lyrics, Media, MediaRequest,
    Page, Playability, Playlist, PlaylistId, PlaylistKind, Quality, Result, Song, SongId, SongWiki,
    Sound, Tag, Track,
};
use lapis_store::Database;
use lofty::{
    config::ParseOptions, file::AudioFile as _, flac::FlacFile, mp4::Mp4File, mpeg::MpegFile,
    ogg::OggPictureStorage,
};
use md5::{Digest, Md5};
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    formats::{TrackType, probe::Hint},
    io::MediaSourceStream,
};

const HELP: &str = "\
cargo run -p lapis-files --example download -- [options]

  --live         send requests to the service; nothing is sent without this
  --to <dir>     target folder for the songs; required with --live
  --data <dir>   where the console example of lapis-api keeps the session
                 (default: %LOCALAPPDATA%\\lapis-console)
  --look <file>  only check and decode an existing file; sends nothing

Run the console example first to sign in:
  cargo run -p lapis-api --example console -- --live

To sign requests, set one of these:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

/// Timeout for one song, long enough for slow connections.
const PATIENCE: Duration = Duration::from_secs(600);
/// The largest accepted difference between two durations of the same song.
const TOLERANCE: Duration = Duration::from_secs(2);

struct Options {
    live: bool,
    data: PathBuf,
    to: Option<PathBuf>,
    look: Vec<PathBuf>,
}

/// Set when any error is logged, including errors in the background.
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
    let outcome = if !options.look.is_empty() {
        options.look.iter().try_for_each(|path| {
            println!("\n{}", path.file_name().unwrap_or_default().display());
            look(path).map(drop)
        })
    } else if options.live {
        run(&options)
    } else {
        println!("{HELP}\n\nNothing was sent. Use --live to send requests.");
        Ok(())
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Dropping the client has canceled all running requests.
            eprintln!("\nSTOPPED, no more requests are sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Outcome<()> {
    let to = options.to.as_deref().ok_or("--live requires --to <dir>")?;
    let to = std::path::absolute(to)?;
    log::set_logger(&Stderr).map_err(|error| error.to_string())?;
    log::set_max_level(log::LevelFilter::Debug);
    warn_of_the_official_client()?;

    let service = Arc::new(OneStrike {
        api: Arc::new(open(options)?),
        seen: Arc::default(),
    });
    let lists = ask(service.pass(Api::my_playlists))?;
    let mut lists = lists.iter();
    let liked = lists.find(|list| list.kind == PlaylistKind::Liked);
    let liked = liked.ok_or("The account has no list of liked songs.")?.id;
    let songs = ask(service.pass(|api| api.playlist(liked)))?.songs;

    // Only the response with the download URL tells for certain whether a song
    // is encrypted, and requesting it may count toward a quota. Encrypted songs
    // are the ones for members.
    let pick = |tag: Option<Tag>| {
        let mut songs = songs.iter().filter(|song| {
            song.access.play == Playability::Playable
                && song.access.tag == tag
                && !song.in_cloud
                && song.duration < Duration::from_secs(600)
        });
        songs.next().cloned()
    };
    let plain = pick(None).ok_or("None of the first liked songs is free.")?;
    let sealed = pick(Some(Tag::Vip));

    let scratch = tempfile::tempdir()?;
    let schemas = [DOWNLOADS_SCHEMA, LOUDNESS_SCHEMA];
    let database = Database::open(scratch.path().join("lapis.db"), schemas);
    let agent = picture_client()?;
    let downloads = Downloads::open(DownloadsConfig {
        meter: Arc::new(Meter::open(database.clone())),
        database,
        sound: service.clone(),
        catalog: service.clone(),
        // Only used for cloud files, which this example does not download.
        cloud: service.api.clone(),
        pictures: Arc::new(move |address| picture(agent.clone(), address)),
        settings: DownloadSettings {
            at_once: 1,
            ..DownloadSettings::new(to)
        },
    });
    download(&downloads, &service, &plain, false)?;
    match sealed {
        Some(song) => download(&downloads, &service, &song, true)?,
        None => println!("\nNone of the first liked songs is for members: no .ncm file."),
    }
    println!("\nDone.");
    Ok(())
}

// Downloading.

/// Downloads one song with a pause in the middle and checks the result.
fn download(downloads: &Downloads, service: &OneStrike, song: &Song, sealed: bool) -> Outcome<()> {
    println!(
        "\n{}",
        if sealed {
            "The second song, one for members"
        } else {
            "The first song, a free one"
        }
    );
    *service.seen() = Seen {
        only_sealed: sealed,
        ..Seen::default()
    };
    let known: BTreeSet<_> = downloads.state().files().iter().map(|f| f.id).collect();
    let item = Item::Song(song.clone());
    let added = ask(downloads.add(vec![item], Quality::ExHigh))?;
    let job = *added.jobs.first().ok_or("the song was not queued")?;

    let stalled = until(downloads, service, job, || {
        service.seen().stalled || is_failed(downloads, job)
    });
    if service.seen().not_sealed {
        println!("  Skipped, because the service provides it as a plain file.");
        downloads.cancel(vec![job]);
        return Ok(());
    }
    stalled?;
    downloads.pause(vec![job]);
    until(downloads, service, job, || {
        state_of(downloads, job) == Some(JobState::Paused)
    })?;
    let kept = downloads.progress().get(&job).map_or(0, |now| now.done);
    downloads.resume(vec![job]);
    until(downloads, service, job, || {
        state_of(downloads, job).is_none()
    })?;
    check()?;

    let state = downloads.state();
    let mut files = state.files().iter();
    let file = files.find(|file| !known.contains(&file.id));
    let file = file.ok_or("the song is neither queued nor downloaded")?;
    println!("  file: {}", file.path.display());
    let seen = std::mem::take(&mut *service.seen());
    tell_transfer(&seen, kept)?;
    verify(file, song, &seen)
}

fn state_of(downloads: &Downloads, job: JobId) -> Option<JobState> {
    let state = downloads.state();
    let mut jobs = state.jobs.iter();
    jobs.find(|other| other.id == job)
        .map(|job| job.state.clone())
}

fn is_failed(downloads: &Downloads, job: JobId) -> bool {
    matches!(state_of(downloads, job), Some(JobState::Failed(_)))
}

fn until(
    downloads: &Downloads,
    service: &OneStrike,
    job: JobId,
    is: impl Fn() -> bool,
) -> Outcome<()> {
    let start = Instant::now();
    loop {
        let state = downloads.state();
        let stopped = state.stopped.clone();
        let failed = match state_of(downloads, job) {
            Some(JobState::Failed(failure)) => Some(failure),
            _ => stopped,
        };
        if let Some(failure) = failed {
            return Err(format!(
                "the download failed: {:?}: {}",
                failure.kind, failure.detail
            )
            .into());
        }
        if !service.seen().not_sealed {
            check()?;
        }
        if is() {
            return Ok(());
        }
        if start.elapsed() > PATIENCE {
            return Err("timed out".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn tell_transfer(seen: &Seen, kept: u64) -> Outcome<()> {
    let media = seen.media.as_ref().ok_or("no download URL was requested")?;
    println!(
        "  from the service: {:?}, {} bytes, {} kbps, {:?}, URL requested {}x",
        media.container,
        media.size,
        media.bitrate / 1000,
        media.quality,
        seen.addresses
    );
    let [first, second] = &seen.ranges[..] else {
        return Err(format!("expected 2 transfers, got {}", seen.ranges.len()).into());
    };
    if first.start != 0 || second.start == 0 || second.start != kept {
        return Err(format!("the download was not resumed correctly: {:?}", seen.ranges).into());
    }
    println!("  resumed at byte {} after a pause: yes", second.start);
    let digest = hex(&Md5::digest(&seen.received));
    match &media.md5 {
        Some(expected) if digest.eq_ignore_ascii_case(expected) => println!("  md5 matches: yes"),
        Some(_) => return Err("the MD5 does not match".into()),
        None => println!("  md5: not provided by the service"),
    }
    Ok(())
}

/// Compares the finished file with the data from the service.
fn verify(file: &Downloaded, song: &Song, seen: &Seen) -> Outcome<()> {
    if file.untagged {
        return Err("the tags could not be written".into());
    }
    let looked = look(&file.path)?;
    if looked.sealed != file.sealed {
        return Err("the file has the wrong container".into());
    }
    let noted = looked.note.as_ref().and_then(Note::song);
    if noted.map(|noted| noted.id) != Some(song.id) {
        return Err("the note does not match the song".into());
    }
    if looked.length.abs_diff(song.duration) > TOLERANCE {
        let detail = format!("{:?} instead of {:?}", looked.length, song.duration);
        return Err(format!("the duration does not match the song: {detail}").into());
    }
    println!(
        "  duration in the catalog: {:.3} s",
        song.duration.as_secs_f64()
    );
    match (sound(&seen.received), sound(&looked.bytes)) {
        (Some(sent), Some(kept)) if sent == kept => {
            println!("  audio is identical to the data from the service: yes");
        }
        (Some(_), Some(_)) => return Err("the audio was changed".into()),
        _ => println!("  audio not compared: only supported for MP3 and FLAC"),
    }
    if !looked.has_cover {
        return Err("the file has no cover".into());
    }
    if file.lyrics {
        let text = std::fs::read_to_string(file.path.with_extension("lrc"))?;
        let sheet = parse_lyrics(&text);
        println!("  lyrics file: {} lines", sheet.lines.len());
    } else {
        println!("  lyrics file: none");
    }
    Ok(())
}

/// Returns the audio data of a file without tags and pictures.
fn sound(file: &[u8]) -> Option<&[u8]> {
    let mut rest = file;
    if let [b'I', b'D', b'3', _, _, flags, size @ ..] = file {
        let size = size.first_chunk::<4>()?;
        let size = size
            .iter()
            .fold(0, |sum, byte| sum << 7 | usize::from(*byte));
        let footer = if flags & 0x10 != 0 { 10 } else { 0 };
        rest = file.get(10 + size + footer..)?;
    }
    if let Some(mut blocks) = rest.strip_prefix(b"fLaC") {
        loop {
            let [kind, a, b, c, after @ ..] = blocks else {
                return None;
            };
            let length = u32::from_be_bytes([0, *a, *b, *c]) as usize;
            blocks = after.get(length..)?;
            if kind & 0x80 != 0 {
                return Some(blocks);
            }
        }
    }
    let start = rest.iter().position(|byte| *byte != 0)?;
    let rest = &rest[start..];
    if !matches!(rest, [0xFF, second, ..] if second & 0xE0 == 0xE0) {
        return None;
    }
    let end = rest.len().saturating_sub(128);
    let has_old_tag = rest[end..].starts_with(b"TAG");
    Some(if has_old_tag { &rest[..end] } else { rest })
}

// Checking a file.

struct Looked {
    sealed: bool,
    note: Option<Note>,
    has_cover: bool,
    length: Duration,
    /// The audio file, even if it is inside an `.ncm` file.
    bytes: Vec<u8>,
}

/// Reads a file back and decodes it. Prints which tags exist, but not their
/// contents.
fn look(path: &Path) -> Outcome<Looked> {
    let info = lapis_files::read(path)?;
    if let Some(problem) = info.problem {
        return Err(format!("the file cannot be played: {problem:?}").into());
    }
    let file = AudioFile::open(path)?;
    println!(
        "  container: {:?}{}, {} bytes, {} kbps",
        info.format,
        if info.sealed { " in .ncm" } else { "" },
        std::fs::metadata(path)?.len(),
        info.bitrate / 1000
    );
    println!("  tags: {}", tag_names(&file, info.format)?.join(", "));
    let there = [
        ("title", !info.tags.title.is_empty()),
        ("artists", !info.tags.artists.is_empty()),
        ("album", !info.tags.album.is_empty()),
        ("number", info.tags.number > 0),
        ("disc", info.tags.disc > 0),
        ("gain", info.gain.is_some()),
    ];
    let there = there.iter().filter(|(_, there)| *there);
    let there: Vec<_> = there.map(|(name, _)| *name).collect();
    println!("  read back: {}", there.join(", "));
    let note = info.note.as_deref().and_then(Note::parse);
    match &note {
        Some(note) if note.kind == NoteKind::Song && note.song().is_some() => {
            println!("  163 key: {}", keys(&note.json)?.join(", "));
        }
        Some(_) => println!("  163 key: not for a song"),
        None => println!("  163 key: none"),
    }
    let cover = lapis_files::cover(path)?;
    match &cover {
        Some(cover) => println!("  cover: {}, {} bytes", picture_kind(cover), cover.len()),
        None => println!("  cover: none"),
    }

    let mut bytes = vec![0; usize::try_from(file.size())?];
    if file.read_at(0, &mut bytes)? != bytes.len() {
        return Err("the file ends early".into());
    }
    if let Some(ncm) = file.ncm() {
        println!("  .ncm: opened, contains {} bytes of audio", ncm.size());
    }
    let decoded = decode(bytes.clone())?;
    println!("  decoded to the end: {:.3} s", decoded.as_secs_f64());
    if let Some(told) = info.duration
        && told.abs_diff(decoded) > TOLERANCE
    {
        return Err(format!("the file declares {told:?}, but lasts {decoded:?}").into());
    }
    Ok(Looked {
        sealed: info.sealed,
        note,
        has_cover: cover.is_some(),
        length: decoded,
        bytes,
    })
}

/// Returns the names of the tags as they are stored in the file.
fn tag_names(file: &AudioFile, format: Format) -> Outcome<Vec<String>> {
    let options = ParseOptions::new().read_properties(false).to_owned();
    let mut from = BufReader::new(file.reader());
    let mut names = Vec::new();
    match format {
        Format::Mp3 => {
            let file = MpegFile::read_from(&mut from, options)?;
            for frame in file.id3v2().into_iter().flatten() {
                names.push(frame.id().as_str().to_owned());
            }
            names.extend(file.id3v1().map(|_| "ID3v1".to_owned()));
        }
        Format::Flac => {
            let file = FlacFile::read_from(&mut from, options)?;
            let comments = file.vorbis_comments().into_iter();
            names.extend(comments.flat_map(|c| c.items()).map(|(key, _)| key.into()));
            names.extend(file.pictures().iter().map(|_| "PICTURE".to_owned()));
        }
        Format::M4a => {
            let file = Mp4File::read_from(&mut from, options)?;
            for atom in file.ilst().into_iter().flatten() {
                names.push(format!("{:?}", atom.ident()));
            }
        }
        _ => {}
    }
    Ok(names)
}

fn keys(json: &str) -> Outcome<Vec<String>> {
    let note: serde_json::Map<String, serde_json::Value> = serde_json::from_str(json)?;
    Ok(note.into_iter().map(|(key, _)| key).collect())
}

fn picture_kind(picture: &[u8]) -> &'static str {
    match picture {
        [0xFF, 0xD8, 0xFF, ..] => "JPEG",
        [0x89, b'P', b'N', b'G', ..] => "PNG",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "WebP",
        _ => "unknown format",
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Decoding.

/// Decodes a file completely and returns its duration. Unlike a player, this fails
/// on damaged data instead of skipping it.
fn decode(bytes: Vec<u8>) -> Outcome<Duration> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let probe = symphonia::default::get_probe();
    let mut reader = probe.probe(&Hint::new(), stream, Default::default(), Default::default())?;
    let track = reader.default_track(TrackType::Audio);
    let track = track.ok_or("no audio track")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio());
    // Some files contain a checksum of their samples.
    let options = AudioDecoderOptions::default().verify(true);
    let codecs = symphonia::default::get_codecs();
    let mut decoder = codecs.make_audio_decoder(params.ok_or("no audio track")?, &options)?;
    let (mut samples, mut rate) = (0, 0);
    while let Some(packet) = reader.next_packet()? {
        if packet.track_id == id {
            let decoded = decoder.decode(&packet)?;
            samples += decoded.frames() as u64;
            rate = decoded.spec().rate();
        }
    }
    if decoder.finalize().verify_ok == Some(false) {
        return Err("the checksum of the decoded samples does not match".into());
    }
    if rate == 0 {
        return Err("the file contains no audio".into());
    }
    Ok(Duration::from_secs_f64(samples as f64 / f64::from(rate)))
}

// The service.

/// The recorded requests for the current song.
#[derive(Default)]
struct Seen {
    /// Abort unless the service provides the song as an `.ncm` file.
    only_sealed: bool,
    not_sealed: bool,
    addresses: usize,
    media: Option<Media>,
    ranges: Vec<Range<u64>>,
    received: Vec<u8>,
    /// The first transfer has reached its middle and waits there.
    stalled: bool,
}

/// Forwards all requests until one fails. After that, it answers with an error
/// itself, so that nothing is retried.
struct OneStrike {
    api: Arc<Api>,
    seen: Arc<Mutex<Seen>>,
}

const OUT: &str = "no more requests are sent after a failure";

fn lock(seen: &Mutex<Seen>) -> MutexGuard<'_, Seen> {
    seen.lock().unwrap_or_else(PoisonError::into_inner)
}

impl OneStrike {
    fn seen(&self) -> MutexGuard<'_, Seen> {
        lock(&self.seen)
    }

    fn pass<T: Send + 'static>(&self, ask: impl FnOnce(&Api) -> Answer<T>) -> Answer<T> {
        if FAILED.load(Ordering::Relaxed) {
            return Box::pin(async { Err(Error::new(ErrorKind::Server, OUT)) });
        }
        let answer = ask(&self.api);
        Box::pin(async { note(answer.await) })
    }

    /// For requests that a download does not need.
    fn never<T: Send + 'static>(&self) -> Answer<T> {
        let error = Error::new(ErrorKind::Refused, "this request is not part of a download");
        Box::pin(async { note(Err(error)) })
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
    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        let answer = self.pass(|api| api.download(track, quality));
        let seen = self.seen.clone();
        Box::pin(async move {
            let download = answer.await?;
            let mut seen = lock(&seen);
            seen.addresses += 1;
            seen.media = Some(download.media.clone());
            if seen.only_sealed && !download.label.sealed {
                seen.not_sealed = true;
                return Err(Error::new(ErrorKind::Refused, "not an encrypted song"));
            }
            Ok(download)
        })
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let is_first = self.seen().ranges.is_empty();
        let stop = is_first.then_some(request.media.size / 2);
        {
            let mut seen = self.seen();
            seen.ranges.push(request.range.clone());
            // Data that was not written to the file is transferred again.
            let start = usize::try_from(request.range.start).unwrap_or(usize::MAX);
            seen.received.truncate(start);
        }
        let answer = self.pass(|api| api.audio(request));
        let seen = self.seen.clone();
        Box::pin(async move {
            let mut from = answer.await?;
            let transfer = stream::poll_fn(move |cx| {
                let mut seen = lock(&seen);
                if stop.is_some_and(|stop| seen.received.len() as u64 >= stop) {
                    // The transfer waits here until the download is paused.
                    seen.stalled = true;
                    return Poll::Pending;
                }
                let bytes = from.poll_next(cx).map(|bytes| bytes.map(note));
                if let Poll::Ready(Some(Ok(bytes))) = &bytes {
                    seen.received.extend_from_slice(bytes);
                }
                bytes
            });
            let transfer: AudioStream = Box::pin(transfer);
            Ok(transfer)
        })
    }

    fn media(&self, _: MediaRequest) -> Answer<Media> {
        self.never()
    }
}

impl Catalog for OneStrike {
    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>> {
        self.pass(|api| api.lyric_text(song))
    }

    fn playlist(&self, _: PlaylistId) -> Answer<Playlist> {
        self.never()
    }

    fn songs(&self, _: Vec<SongId>) -> Answer<Vec<Song>> {
        self.never()
    }

    fn choruses(&self, _: Vec<SongId>) -> Answer<HashMap<SongId, Duration>> {
        self.never()
    }

    fn album(&self, id: AlbumId) -> Answer<Album> {
        self.pass(|api| api.album(id))
    }

    fn artist(&self, _: ArtistId) -> Answer<Artist> {
        self.never()
    }

    fn artist_songs(&self, _: ArtistId, _: Option<Place>) -> Answer<Page<Song>> {
        self.never()
    }

    fn artist_albums(&self, _: ArtistId, _: Option<Place>) -> Answer<Page<AlbumSummary>> {
        self.never()
    }

    fn lyrics(&self, _: SongId) -> Answer<Lyrics> {
        self.never()
    }

    fn song_wiki(&self, _: SongId) -> Answer<SongWiki> {
        self.never()
    }

    fn identify(&self, _: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        self.never()
    }
}

/// Covers are public, so loading them does not reveal the account.
fn picture_client() -> reqwest::Result<reqwest::blocking::Client> {
    // The user agent of the official client.
    const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 \
        (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 \
        NeteaseMusicDesktop/3.1.43.205627";
    reqwest::blocking::Client::builder()
        .user_agent(AGENT)
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Loads the picture at exactly this URL, which already contains the size.
fn picture(client: reqwest::blocking::Client, address: Arc<str>) -> Answer<Bytes> {
    let load = move || {
        if FAILED.load(Ordering::Relaxed) {
            return Err(Error::new(ErrorKind::Server, OUT));
        }
        let started = Instant::now();
        let reply = client
            .get(&*address)
            .send()
            .and_then(|reply| reply.error_for_status());
        let error = |error: reqwest::Error| {
            let error = error.without_url();
            let kind = match error.is_connect() || error.is_timeout() {
                true => ErrorKind::Offline,
                false => ErrorKind::Server,
            };
            Error::new(kind, format!("cover request failed: {error}"))
        };
        let reply = reply.map_err(error)?;
        let status = reply.status();
        let bytes = reply.bytes().map_err(error)?;
        log::debug!(
            "cover: {status}, {} bytes, {} ms",
            bytes.len(),
            started.elapsed().as_millis()
        );
        if !status.is_success() || picture_kind(&bytes) == "unknown format" {
            return Err(Error::new(
                ErrorKind::Protocol,
                "the cover is not a picture",
            ));
        }
        Ok(bytes)
    };
    Box::pin(async { note(unblock(load).await) })
}

fn ask<T>(answer: impl Future<Output = Result<T>>) -> Outcome<T> {
    let value = block_on(answer).map_err(|error| {
        let hint = match error.kind {
            ErrorKind::SignedOut => "The service does not accept the session.",
            ErrorKind::Verification => "The service requires human verification.",
            ErrorKind::Offline => "The service cannot be reached.",
            ErrorKind::Protocol => "The response could not be parsed.",
            _ => "The service refused the request.",
        };
        format!("{hint} Find the cause before running this again.\n{error}")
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

/// Both clients would appear as the same device. How the service handles two
/// sessions on one device is unknown.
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
            "The official client ({NAME}) is running and uses the same device identity. \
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
    Api::new(Config {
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
            // The first rejection has to be visible, so do not recover from it.
            recover: false,
        },
    })
}

fn options() -> std::result::Result<Options, String> {
    let mut options = Options {
        live: false,
        data: PathBuf::new(),
        to: None,
        look: Vec::new(),
    };
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        let mut value = || args.next().ok_or(format!("{arg} requires a value"));
        match &*arg {
            "--live" => options.live = true,
            "--data" => options.data = value()?.into(),
            "--to" => options.to = Some(value()?.into()),
            "--look" => options.look.push(value()?.into()),
            _ => return Err(format!("unknown option {arg}\n\n{HELP}")),
        }
    }
    if options.data.as_os_str().is_empty() {
        let local = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set; use --data")?;
        options.data = PathBuf::from(local).join("lapis-console");
    }
    Ok(options)
}

struct Stderr;

impl log::Log for Stderr {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("lapis") || metadata.target().starts_with("download")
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
