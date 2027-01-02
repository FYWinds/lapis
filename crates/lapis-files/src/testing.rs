//! Generated test files, and a fake service that the tests control.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fmt::Debug,
    ops::Range,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Waker},
    time::Duration,
};

use async_channel::Sender;
use async_io::Timer;
use bytes::Bytes;
use futures_core::Stream;
use futures_lite::future::{self, block_on};
use lapis_disk::{Signal, Watch};
use lapis_model::{
    Access, Album, AlbumId, AlbumRef, AlbumSummary, Answer, Artist, ArtistId, ArtistRef, Artwork,
    AudioRequest, AudioStream, Catalog, Cloud, CloudFile, CloudFiles, CloudSpace, Cursor, Download,
    EpisodeLabel, Error, ErrorKind, FileTags, Label, Lyrics, Media, MediaRequest, Page, Playlist,
    PlaylistId, Purpose, Quality, Result, Song, SongId, SongWiki, Sound, Track, Trial, Upload,
    UploadStep, Uploading,
};
use lapis_store::{Database, Schema};
use md5::{Digest, Md5};

use crate::clock::Wait;

pub fn unhex(text: &str) -> Vec<u8> {
    let (digits, _) = text.as_bytes().as_chunks::<2>();
    let digits = digits.iter().map(|pair| std::str::from_utf8(pair).unwrap());
    digits
        .map(|pair| u8::from_str_radix(pair, 16).unwrap())
        .collect()
}

pub fn md5(bytes: &[u8]) -> String {
    crate::text::hex(&Md5::digest(bytes))
}

/// Silence, 128 kbps.
pub fn mp3(seconds: u32) -> Vec<u8> {
    let mut frame = vec![0; 417];
    frame[..4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x64]);
    frame.repeat(seconds as usize * 44_100 / 1152 + 1)
}

/// Has a valid duration, but no real audio.
pub fn flac(seconds: u32) -> Vec<u8> {
    let mut file = b"fLaC\x80\0\0\x22".to_vec();
    file.extend([0x10, 0, 0x10, 0, 0, 0, 0, 0, 0, 0]);
    // 44100 Hz, two channels, 16 bits.
    let samples = u64::from(seconds) * 44_100;
    file.extend((44_100 << 44 | 1 << 41 | 15 << 36 | samples).to_be_bytes());
    file.extend([0; 16]);
    file.extend((0..seconds * 100).map(|n| (n % 251) as u8));
    file
}

/// Loads one of the test files of the decoder.
pub fn audio(name: &str) -> Vec<u8> {
    let tests = concat!(env!("CARGO_MANIFEST_DIR"), "/../lapis-audio/tests/audio");
    std::fs::read(std::path::Path::new(tests).join(name)).unwrap()
}

pub fn find(file: &[u8], what: &[u8]) -> usize {
    let mut places = file.windows(what.len());
    places.position(|window| window == what).unwrap()
}

/// An M4A file with its metadata before the audio, as in a stream.
pub fn m4a() -> Vec<u8> {
    let mut file = audio("first.m4a");
    let (sound, end) = (find(&file, b"mdat") - 4, find(&file, b"moov") - 4);
    file[sound..].rotate_left(end - sound);
    let chunk = find(&file, b"mdat") as u32 + 4;
    let place = find(&file, b"stco") + 12;
    file[place..place + 4].copy_from_slice(&chunk.to_be_bytes());
    file
}

/// A WAV file with a tone in both channels.
pub fn tone(amplitude: f32, seconds: u32) -> Vec<u8> {
    const RATE: u32 = 8000;
    let data = seconds * RATE * 4;
    let mut file = b"RIFF".to_vec();
    file.extend((36 + data).to_le_bytes());
    file.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    file.extend(RATE.to_le_bytes());
    file.extend((RATE * 4).to_le_bytes());
    file.extend(b"\x04\0\x10\0data");
    file.extend(data.to_le_bytes());
    file.extend((0..seconds * RATE).flat_map(|n| {
        let turn = (n * 997 % RATE) as f32 / RATE as f32;
        let sample = amplitude * (turn * std::f32::consts::TAU).sin();
        let [low, high] = ((sample * 32767.0) as i16).to_le_bytes();
        [low, high, low, high]
    }));
    file
}

/// Simulates a database in which a damaged page is found.
pub fn damage(database: &Database) {
    use lapis_store::rusqlite::{Error, ffi};
    let before = database.generation();
    let found = database.run(|_| {
        let corrupt = ffi::Error::new(ffi::SQLITE_CORRUPT);
        Err::<(), _>(Error::SqliteFailure(corrupt, None))
    });
    assert!(block_on(found).is_err());
    assert!(block_on(database.replaced(before)));
}

// The service.

/// Longer than any busy machine needs. Only a failing test waits this long.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// Waits until `look` succeeds. `watch` must be created before the call, so that
/// no change is missed.
#[track_caller]
pub fn until<T, E: Debug>(
    what: &str,
    mut watch: Watch,
    look: impl Fn() -> std::result::Result<T, E>,
) -> T {
    loop {
        let other = match look() {
            Ok(found) => return found,
            Err(other) => other,
        };
        let late = async {
            Timer::after(PATIENCE).await;
            false
        };
        let told = block_on(future::or(watch.changed(), late));
        assert!(told, "timed out waiting for {what}: {other:?}");
    }
}

/// Pending timers and their durations.
type Waiting = Vec<(Duration, Sender<()>)>;

/// Short timers end immediately, long ones when the test calls [`Clock::pass`].
#[derive(Clone, Default)]
pub struct Clock(Arc<(Mutex<Waiting>, Condvar)>);

impl Clock {
    const SHORT: Duration = Duration::from_secs(5);

    /// Ends all timers with this duration. Waits until there is at least one.
    #[track_caller]
    pub fn pass(&self, time: Duration) {
        let (waiting, more) = &*self.0;
        let is_none = |waiting: &mut Waiting| {
            waiting.retain(|(_, sender)| !sender.is_closed());
            waiting.iter().all(|(length, _)| *length != time)
        };
        let waiting = waiting.lock().unwrap();
        let waited = more.wait_timeout_while(waiting, PATIENCE, is_none);
        let (mut waiting, late) = waited.unwrap();
        assert!(!late.timed_out(), "nothing waits for {time:?}");
        waiting.retain(|(length, _)| *length != time);
    }
}

impl crate::clock::Clock for Clock {
    fn after(&self, time: Duration) -> Wait {
        if time < Self::SHORT {
            return Box::pin(future::ready(()));
        }
        let (sender, over) = async_channel::bounded(1);
        self.0.0.lock().unwrap().push((time, sender));
        self.0.1.notify_all();
        Box::pin(async move {
            let _ = over.recv().await;
        })
    }
}

/// Opens a database without syncing to disk, which only matters if the power
/// fails.
pub fn database(path: PathBuf, schema: Schema) -> Database {
    let database = Database::open(path, [schema]);
    drop(database.run(|file| file.pragma_update(None, "synchronous", "OFF")));
    database
}

pub fn song(id: u64, title: &str) -> Song {
    Song {
        id: SongId(id),
        title: title.into(),
        subtitle: None,
        artists: [ArtistRef {
            id: Some(ArtistId(20)),
            name: "歌手".into(),
        }]
        .into(),
        album: AlbumRef {
            id: Some(AlbumId(30)),
            name: "专辑".into(),
            artwork: Artwork::Remote("https://p1.music.126.net/x/40.jpg".into()),
        },
        duration: Duration::from_secs(61),
        disc: 1,
        number: 3,
        released_at: None,
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    }
}

/// The state of the fake service.
#[derive(Default)]
pub struct Shop {
    /// How often a URL was requested.
    pub asked: HashMap<Track, usize>,
    /// The ranges that were requested.
    pub ranges: HashMap<Track, Vec<Range<u64>>>,
    pub files: HashMap<Track, Arc<[u8]>>,
    /// The next errors for URL requests. After that, requests succeed.
    pub refuse: HashMap<Track, VecDeque<Error>>,
    /// The transfer stops at this offset until this is changed.
    pub stop_at: HashMap<Track, u64>,
    /// The transfer fails at these offsets, once for each.
    pub break_at: HashMap<Track, VecDeque<u64>>,
    /// URLs up to this number have expired.
    pub expired: u64,
    pub offline: bool,
    /// Checksums to report instead of the real one, each used once.
    pub digests: HashMap<Track, VecDeque<Option<String>>>,
    /// Sizes to report instead of the real ones.
    pub sizes: HashMap<Track, u64>,
    pub labels: HashMap<Track, Label>,
    pub trial: bool,
    /// The best available quality. `None` means that all are available.
    pub most: Option<Quality>,
    pub lyrics: HashMap<SongId, String>,
    /// How often an album was requested.
    pub albums: usize,
    /// Albums cannot be loaded.
    pub fail_albums: bool,
    /// Songs that [`Catalog::identify`] recognizes, by title.
    pub known: HashMap<Arc<str>, Song>,
    /// The files in the cloud drive, and its capacity.
    pub drive: Vec<CloudFile>,
    pub capacity: u64,
    pub uploads: Vec<Upload>,
    /// The next errors for uploads, by file name.
    pub refuse_uploads: HashMap<Arc<str>, VecDeque<Error>>,
    /// The upload stops at this offset until this is changed. At the size of the
    /// file, the service has all the data and never finishes processing it.
    pub stop_uploads: HashMap<Arc<str>, u64>,
    /// The next errors for `identify`. After that, requests succeed.
    pub fail_identify: VecDeque<Error>,
    /// The number of songs in each `identify` request.
    pub identified: Vec<usize>,
    /// Transfers that have reached the offset where they stop.
    pub stopped: HashSet<Track>,
    pub stopped_uploads: HashSet<Arc<str>>,
    addresses: Vec<Arc<[u8]>>,
    wakers: Vec<Waker>,
}

impl Shop {
    fn media(&mut self, track: Track, quality: Quality) -> Result<Media> {
        *self.asked.entry(track).or_default() += 1;
        if self.offline {
            return Err(error(ErrorKind::Offline));
        }
        if let Some(error) = self.refuse.get_mut(&track).and_then(VecDeque::pop_front) {
            return Err(error);
        }
        let file = self.files.get(&track).ok_or(error(ErrorKind::NotFound))?;
        self.addresses.push(file.clone());
        let size_told = self.sizes.get(&track).copied();
        let digest = self.digests.get_mut(&track).and_then(VecDeque::pop_front);
        Ok(Media {
            track,
            url: self.addresses.len().to_string().into(),
            quality: self.most.map_or(quality, |most| most.min(quality)),
            container: None,
            size: size_told.unwrap_or(file.len() as u64),
            bitrate: 128_000,
            gain: Some(-1.5),
            peak: Some(0.5),
            md5: digest.unwrap_or_else(|| Some(md5(file))).map(Into::into),
            valid_for: Duration::from_secs(1200),
            duration: Some(Duration::from_secs(61)),
            trial: self.trial.then_some(Trial {
                start: Duration::ZERO,
                end: Duration::from_secs(30),
            }),
        })
    }
}

fn error(kind: ErrorKind) -> Error {
    Error::new(kind, "simulated failure")
}

#[derive(Clone)]
pub struct Service(Arc<(Mutex<Shop>, Signal)>);

impl Service {
    pub fn new() -> Self {
        Self(Arc::default())
    }

    pub fn change<R>(&self, change: impl FnOnce(&mut Shop) -> R) -> R {
        let mut shop = self.0.0.lock().unwrap();
        let result = change(&mut shop);
        shop.wakers.drain(..).for_each(Waker::wake);
        drop(shop);
        self.0.1.notify();
        result
    }

    pub fn see<R>(&self, look: impl FnOnce(&Shop) -> R) -> R {
        look(&self.0.0.lock().unwrap())
    }

    /// Waits until the condition is true.
    #[track_caller]
    pub fn until(&self, what: &str, is: impl Fn(&Shop) -> bool) {
        let watch = self.0.1.watch();
        until(what, watch, || self.see(&is).then_some(()).ok_or("not yet"));
    }

    fn answer<T: Send + 'static>(&self, answer: impl FnOnce(&mut Shop) -> Result<T>) -> Answer<T> {
        let answer = self.change(answer);
        Box::pin(async { answer })
    }
}

struct Transfer {
    service: Service,
    track: Track,
    file: Arc<[u8]>,
    range: Range<u64>,
}

impl Stream for Transfer {
    type Item = Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        const CHUNK: u64 = 16 * 1024;
        let this = &mut *self;
        let at = this.range.start;
        if this.range.is_empty() {
            return Poll::Ready(None);
        }
        let mut shop = this.service.0.0.lock().unwrap();
        if shop.offline {
            return Poll::Ready(Some(Err(error(ErrorKind::Offline))));
        }
        let mut end = this.range.end.min(at + CHUNK);
        if let Some(stop) = shop.stop_at.get(&this.track).copied() {
            if stop <= at {
                shop.stopped.insert(this.track);
                shop.wakers.push(cx.waker().clone());
                this.service.0.1.notify();
                return Poll::Pending;
            }
            end = end.min(stop);
        }
        let breaks = shop.break_at.entry(this.track).or_default();
        if let Some(broken) = breaks.front().copied().filter(|b| (at..end).contains(b)) {
            if broken == at {
                breaks.pop_front();
                return Poll::Ready(Some(Err(error(ErrorKind::Server))));
            }
            end = broken;
        }
        this.range.start = end;
        let bytes = &this.file[at as usize..end as usize];
        Poll::Ready(Some(Ok(Bytes::copy_from_slice(bytes))))
    }
}

struct Sending {
    service: Service,
    name: Arc<str>,
    size: u64,
    sent: u64,
    processing: bool,
}

impl Stream for Sending {
    type Item = Result<UploadStep>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        let mut shop = this.service.0.0.lock().unwrap();
        if shop.offline {
            return Poll::Ready(Some(Err(error(ErrorKind::Offline))));
        }
        let refusals = shop.refuse_uploads.get_mut(&this.name);
        if let Some(refusal) = refusals.and_then(VecDeque::pop_front) {
            return Poll::Ready(Some(Err(refusal)));
        }
        let stop = shop.stop_uploads.get(&this.name).copied();
        let end = stop.unwrap_or(this.size + 1);
        if this.sent < this.size.min(end) {
            this.sent = this.size.min(end);
            return Poll::Ready(Some(Ok(UploadStep::Sent(this.sent))));
        }
        if end >= this.size && !std::mem::replace(&mut this.processing, true) {
            return Poll::Ready(Some(Ok(UploadStep::Processing)));
        }
        if stop.is_some() {
            shop.stopped_uploads.insert(this.name.clone());
            shop.wakers.push(cx.waker().clone());
            this.service.0.1.notify();
            return Poll::Pending;
        }
        let file = cloud_file(shop.drive.len() as u64 + 1, &this.name, this.size);
        shop.drive.push(file.clone());
        Poll::Ready(Some(Ok(UploadStep::Done(Box::new(file)))))
    }
}

pub fn cloud_file(id: u64, name: &str, size: u64) -> CloudFile {
    CloudFile {
        song: song(id, name),
        matched: false,
        name: name.into(),
        size,
        bitrate: 128_000,
        added_at: None,
    }
}

impl Sound for Service {
    fn download(&self, track: Track, quality: Quality) -> Answer<Download> {
        self.answer(|shop| {
            Ok(Download {
                media: shop.media(track, quality)?,
                label: shop.labels.get(&track).cloned().unwrap_or_default(),
                episode: matches!(track, Track::Episode(_)).then(|| EpisodeLabel {
                    sound: SongId(8),
                    brand: "牌子".into(),
                    serial: 4,
                    podcast_description: "说明".into(),
                    category: 9,
                    category_name: "分类".into(),
                    podcast_fee: 0,
                    podcast_fee_scope: 0,
                }),
            })
        })
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let service = self.clone();
        self.answer(|shop| {
            assert_eq!(request.purpose, Purpose::Download);
            let track = request.media.track;
            let ranges = shop.ranges.entry(track).or_default();
            ranges.push(request.range.clone());
            if shop.offline {
                return Err(error(ErrorKind::Offline));
            }
            let address: u64 = request.media.url.parse().unwrap();
            if address <= shop.expired {
                return Err(error(ErrorKind::Expired));
            }
            let stream: AudioStream = Box::pin(Transfer {
                service,
                track,
                file: shop.addresses[address as usize - 1].clone(),
                range: request.range,
            });
            Ok(stream)
        })
    }

    fn media(&self, _: MediaRequest) -> Answer<Media> {
        unused()
    }
}

impl Catalog for Service {
    fn choruses(&self, _: Vec<SongId>) -> Answer<HashMap<SongId, Duration>> {
        unused()
    }

    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>> {
        self.answer(|shop| {
            if shop.offline {
                return Err(error(ErrorKind::Offline));
            }
            shop.identified.push(files.len());
            if let Some(error) = shop.fail_identify.pop_front() {
                return Err(error);
            }
            let known = files
                .iter()
                .map(|file| shop.known.get(&file.title).cloned());
            Ok(known.collect())
        })
    }

    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>> {
        self.answer(|shop| Ok(shop.lyrics.get(&song).map(|text| text.as_str().into())))
    }

    fn album(&self, id: AlbumId) -> Answer<Album> {
        self.answer(|shop| {
            shop.albums += 1;
            if shop.fail_albums {
                return Err(error(ErrorKind::Server));
            }
            Ok(Album {
                summary: AlbumSummary {
                    id,
                    title: "专辑".into(),
                    artwork: Artwork::None,
                    artists: [ArtistRef {
                        id: Some(ArtistId(21)),
                        name: "群星".into(),
                    }]
                    .into(),
                    kind: None,
                    released_at: None,
                },
                description: None,
                company: None,
                songs: Vec::new(),
                stats: None,
                unreleased: 0,
                bought: None,
            })
        })
    }

    fn playlist(&self, _: PlaylistId) -> Answer<Playlist> {
        unused()
    }

    fn songs(&self, _: Vec<SongId>) -> Answer<Vec<Song>> {
        unused()
    }

    fn artist(&self, _: ArtistId) -> Answer<Artist> {
        unused()
    }

    fn artist_songs(&self, _: ArtistId, _: Option<Cursor>) -> Answer<Page<Song>> {
        unused()
    }

    fn artist_albums(&self, _: ArtistId, _: Option<Cursor>) -> Answer<Page<AlbumSummary>> {
        unused()
    }

    fn lyrics(&self, _: SongId) -> Answer<Lyrics> {
        unused()
    }

    fn song_wiki(&self, _: SongId) -> Answer<SongWiki> {
        unused()
    }
}

impl Cloud for Service {
    fn cloud_download(&self, file: &CloudFile) -> Answer<Download> {
        let track = Track::Song(file.song.id);
        self.answer(|shop| {
            let media = shop.media(track, Quality::Standard)?;
            Ok(Download {
                media: Media { md5: None, ..media },
                label: shop.labels.get(&track).cloned().unwrap_or_default(),
                episode: None,
            })
        })
    }

    fn cloud_files(&self, from: Option<Cursor>) -> Answer<CloudFiles> {
        const PAGE: usize = 2;
        self.answer(|shop| {
            if shop.offline {
                return Err(error(ErrorKind::Offline));
            }
            let start: usize = from.map_or(0, |from| from.as_str().parse().unwrap());
            let end = shop.drive.len().min(start + PAGE);
            Ok(CloudFiles {
                page: Page {
                    items: shop.drive[start..end].to_vec(),
                    total: None,
                    next: (end < shop.drive.len()).then(|| Cursor::new(end.to_string())),
                },
                space: CloudSpace {
                    used: shop.drive.iter().map(|file| file.size).sum(),
                    capacity: shop.capacity,
                },
            })
        })
    }

    fn delete_cloud_files(&self, _: Vec<SongId>) -> Answer<Vec<SongId>> {
        unused()
    }

    fn cloud_lyrics(&self, _: SongId) -> Answer<Lyrics> {
        unused()
    }

    fn upload(&self, upload: Upload) -> Uploading {
        let size = std::fs::metadata(&upload.path).unwrap().len();
        let name: Arc<str> = upload.path.file_name().unwrap().to_str().unwrap().into();
        self.change(|shop| shop.uploads.push(upload));
        Box::pin(Sending {
            service: self.clone(),
            name,
            size,
            sent: 0,
            processing: false,
        })
    }
}

fn unused<T>() -> T {
    unreachable!("the tests do not use this")
}
