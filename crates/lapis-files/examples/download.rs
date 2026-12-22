//! Downloads two of the account's liked songs, one that is kept as a plain file
//! and one that goes into an `.ncm` file, with the session that the console of
//! `lapis-api` signed in with. Each is interrupted once on the way. Then it
//! looks at the files like anybody else would, and decodes them to the end.
//!
//! Sends nothing without `--live`, and logs every request with it. The first
//! thing that goes wrong ends it: from then on nothing is sent.

use std::{
    collections::BTreeSet,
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
    Item, JobId, JobState, Note, NoteKind, parse_lyrics,
};
use lapis_model::{
    Album, AlbumId, AlbumSummary, Answer, Artist, ArtistId, AudioRequest, AudioStream, Catalog,
    Cursor as Place, DislikeReason, Download, Error, ErrorKind, FileTags, Library, Lyrics, Media,
    MediaRequest, Page, Picks, PlayReport, Playability, Playback, Playlist, PlaylistId,
    PlaylistKind, Quality, Result, Roamed, Song, SongId, Tag, Track,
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

  --live         talk to the service; without it nothing is sent
  --to <dir>     where the songs go; needed with --live
  --data <dir>   where the console of lapis-api keeps the session
                 (default: %LOCALAPPDATA%\\lapis-console)
  --look <file>  only look at a file that is there already and decode it; sends
                 nothing

Run the console first to sign in:
  cargo run -p lapis-api --example console -- --live

Signed requests, when these are set:
  LAPIS_SIGN_LIBRARY                  absolute path of a sign library
  LAPIS_SIGN_URL, LAPIS_SIGN_TOKEN    a sign server";

/// For one song. Slow lines take their time.
const PATIENCE: Duration = Duration::from_secs(600);
/// Two lengths that differ by more are not of the same song.
const TOLERANCE: Duration = Duration::from_secs(2);

struct Options {
    live: bool,
    data: PathBuf,
    to: Option<PathBuf>,
    look: Vec<PathBuf>,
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
    let outcome = if !options.look.is_empty() {
        options.look.iter().try_for_each(|path| {
            println!("\n{}", path.file_name().unwrap_or_default().display());
            look(path).map(drop)
        })
    } else if options.live {
        run(&options)
    } else {
        println!("{HELP}\n\nNothing was sent. Add --live to talk to the service.");
        Ok(())
    };
    match outcome {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Everything that is still under way went with the client.
            eprintln!("\nSTOPPED, nothing more is sent.\n{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(options: &Options) -> Outcome<()> {
    let to = options.to.as_deref().ok_or("--live needs --to <dir>")?;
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
    let liked = liked.ok_or("There is no list of liked songs.")?.id;
    let songs = ask(service.pass(|api| api.playlist(liked)))?.songs;

    // The service only tells for sure along with the address, and asking for
    // that may count. Songs for members are the ones that are sealed.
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
    let database = Database::open(scratch.path().join("lapis.db"), [DOWNLOADS_SCHEMA]);
    let agent = picture_client()?;
    let downloads = Downloads::open(DownloadsConfig {
        database,
        playback: service.clone(),
        catalog: service.clone(),
        // Only for the user's own files, of which there are none here.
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
        None => println!("\nNo song for members among the first liked ones: no .ncm file."),
    }
    println!("\nDone.");
    Ok(())
}

// Downloading.

/// Loads one song with an interruption in the middle, and looks at what came.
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
    let job = *added.jobs.first().ok_or("it was not added")?;

    let stalled = until(downloads, service, job, || {
        service.seen().stalled || is_failed(downloads, job)
    });
    if service.seen().not_sealed {
        println!("  The service gives it as a plain file, so it is left out.");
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
    let file = file.ok_or("it is neither on its way nor here")?;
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
            return Err("this takes too long".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn tell_transfer(seen: &Seen, kept: u64) -> Outcome<()> {
    let media = seen.media.as_ref().ok_or("nobody asked for an address")?;
    println!(
        "  from the service: {:?} of {} bytes, {} kbps, {:?}, asked for the address {}x",
        media.container,
        media.size,
        media.bitrate / 1000,
        media.quality,
        seen.addresses
    );
    let [first, second] = &seen.ranges[..] else {
        return Err(format!("not two transfers but {}", seen.ranges.len()).into());
    };
    if first.start != 0 || second.start == 0 || second.start != kept {
        return Err(format!("it did not go on where it was: {:?}", seen.ranges).into());
    }
    println!("  resumed at byte {} after a pause: yes", second.start);
    let digest = hex(&Md5::digest(&seen.received));
    match &media.md5 {
        Some(expected) if digest.eq_ignore_ascii_case(expected) => println!("  md5 matches: yes"),
        Some(_) => return Err("the md5 is another one".into()),
        None => println!("  md5: the service gave none"),
    }
    Ok(())
}

/// Compares the finished file with what the service sent and said.
fn verify(file: &Downloaded, song: &Song, seen: &Seen) -> Outcome<()> {
    if file.untagged {
        return Err("the tags could not be written".into());
    }
    let looked = look(&file.path)?;
    if looked.sealed != file.sealed {
        return Err("it is not in the container it should be in".into());
    }
    let noted = looked.note.as_ref().and_then(Note::song);
    if noted.map(|noted| noted.id) != Some(song.id) {
        return Err("the note is not that of the song".into());
    }
    if looked.length.abs_diff(song.duration) > TOLERANCE {
        let detail = format!("{:?} instead of {:?}", looked.length, song.duration);
        return Err(format!("the length is not that of the song: {detail}").into());
    }
    println!(
        "  length in the catalogue: {:.3} s",
        song.duration.as_secs_f64()
    );
    match (sound(&seen.received), sound(&looked.bytes)) {
        (Some(sent), Some(kept)) if sent == kept => {
            println!("  sound is what the service sent, byte for byte: yes");
        }
        (Some(_), Some(_)) => return Err("the sound was changed".into()),
        _ => println!("  sound not compared: only done for MP3 and FLAC"),
    }
    if !looked.has_cover {
        return Err("there is no cover".into());
    }
    if file.lyrics {
        let text = std::fs::read_to_string(file.path.with_extension("lrc"))?;
        let sheet = parse_lyrics(&text);
        println!("  lyrics beside it: {} lines", sheet.lines.len());
    } else {
        println!("  lyrics beside it: none");
    }
    Ok(())
}

/// The part of a file that is neither tag nor picture.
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

// Looking at a file.

struct Looked {
    sealed: bool,
    note: Option<Note>,
    has_cover: bool,
    length: Duration,
    /// Of the audio file, also when that is in an `.ncm` file.
    bytes: Vec<u8>,
}

/// Reads a file back and decodes it. Prints what there is, but not what it says.
fn look(path: &Path) -> Outcome<Looked> {
    let info = lapis_files::read(path)?;
    if let Some(problem) = info.problem {
        return Err(format!("the file does not read: {problem:?}").into());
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
        Some(_) => println!("  163 key: not of a song"),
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
        println!("  .ncm: opened, {} bytes of sound inside", ncm.size());
    }
    let decoded = decode(bytes.clone())?;
    println!("  decoded to the end: {:.3} s", decoded.as_secs_f64());
    if let Some(told) = info.duration
        && told.abs_diff(decoded) > TOLERANCE
    {
        return Err(format!("the file says {told:?} and has {decoded:?}").into());
    }
    Ok(Looked {
        sealed: info.sealed,
        note,
        has_cover: cover.is_some(),
        length: decoded,
        bytes,
    })
}

/// What the tags are called in the file itself.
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
        _ => "of an unknown kind",
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

// Decoding.

/// Decodes a file to its end and tells how much there was. Stricter than a
/// player, which passes over what is damaged.
fn decode(bytes: Vec<u8>) -> Outcome<Duration> {
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let probe = symphonia::default::get_probe();
    let mut reader = probe.probe(&Hint::new(), stream, Default::default(), Default::default())?;
    let track = reader.default_track(TrackType::Audio);
    let track = track.ok_or("no sound track")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio());
    // Some files have a digest of their samples.
    let options = AudioDecoderOptions::default().verify(true);
    let codecs = symphonia::default::get_codecs();
    let mut decoder = codecs.make_audio_decoder(params.ok_or("no sound track")?, &options)?;
    let (mut samples, mut rate) = (0, 0);
    while let Some(packet) = reader.next_packet()? {
        if packet.track_id == id {
            let decoded = decoder.decode(&packet)?;
            samples += decoded.frames() as u64;
            rate = decoded.spec().rate();
        }
    }
    if decoder.finalize().verify_ok == Some(false) {
        return Err("the samples are not those that were encoded".into());
    }
    if rate == 0 {
        return Err("there is no sound in it".into());
    }
    Ok(Duration::from_secs_f64(samples as f64 / f64::from(rate)))
}

// The service.

/// What went on about the current song.
#[derive(Default)]
struct Seen {
    /// The song is only wanted if it is one that is sealed.
    only_sealed: bool,
    not_sealed: bool,
    addresses: usize,
    media: Option<Media>,
    ranges: Vec<Range<u64>>,
    received: Vec<u8>,
    /// The first transfer has come to its middle and stays there.
    stalled: bool,
}

/// Passes everything on until something fails. After that it answers by
/// itself: nobody gets to try again.
struct OneStrike {
    api: Arc<Api>,
    seen: Arc<Mutex<Seen>>,
}

const OUT: &str = "nothing is sent after a failure";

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

    /// For what a download has no use for.
    fn never<T: Send + 'static>(&self) -> Answer<T> {
        let error = Error::new(ErrorKind::Refused, "nothing but downloads here");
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

impl Playback for OneStrike {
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
                return Err(Error::new(ErrorKind::Refused, "not a sealed one"));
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
            // What did not get into the file comes again.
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
                    // Only a pause ends this.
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

    fn heartbeat(&self, _: SongId) -> Answer<Picks> {
        self.never()
    }

    fn roam(&self, _: Vec<SongId>) -> Answer<Picks> {
        self.never()
    }

    fn skip_roamed(&self, _: Roamed, _: Duration) -> Answer<()> {
        self.never()
    }

    fn dislike_reasons(&self, _: SongId) -> Answer<Vec<DislikeReason>> {
        self.never()
    }

    fn dislike_roamed(&self, _: Roamed, _: DislikeReason) -> Answer<()> {
        self.never()
    }

    fn undo_dislike(&self, _: SongId, _: DislikeReason) -> Answer<()> {
        self.never()
    }

    fn report(&self, _: PlayReport) -> Answer<()> {
        self.never()
    }

    fn count_playlist_play(&self, _: PlaylistId) -> Answer<()> {
        self.never()
    }

    fn set_reporting(&self, _: bool) -> Answer<()> {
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

    fn album(&self, _: AlbumId) -> Answer<Album> {
        self.never()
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

    fn identify(&self, _: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        self.never()
    }
}

/// Pictures are there for everybody: whoever loads them says nothing about the
/// account.
fn picture_client() -> reqwest::Result<reqwest::blocking::Client> {
    // What the client sends with all of its requests.
    const AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; WOW64) AppleWebKit/537.36 \
        (KHTML, like Gecko) Safari/537.36 Chrome/91.0.4472.164 \
        NeteaseMusicDesktop/3.1.43.205627";
    reqwest::blocking::Client::builder()
        .user_agent(AGENT)
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Loads what is at exactly this address: it has the size in it already.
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
            Error::new(kind, format!("a cover: {error}"))
        };
        let reply = reply.map_err(error)?;
        let status = reply.status();
        let bytes = reply.bytes().map_err(error)?;
        log::debug!(
            "a cover: {status}, {} bytes, {} ms",
            bytes.len(),
            started.elapsed().as_millis()
        );
        if !status.is_success() || picture_kind(&bytes) == "of an unknown kind" {
            return Err(Error::new(
                ErrorKind::Protocol,
                "a cover that is no picture",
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
    Api::new(Config {
        random_device: false,
        proxy: Proxy::System,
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
        to: None,
        look: Vec::new(),
    };
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let arg = arg.to_string_lossy();
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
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
