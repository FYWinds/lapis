//! Finds a playable source for a track.

use std::{
    collections::VecDeque,
    io,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};

use async_channel::Receiver;
use blocking::unblock;
use lapis_audio::{ByteSource, Loudness, Part};
use lapis_model::{
    Error, ErrorKind, FileId, Media, MediaRequest, Playback, Quality, Result, Track, Trial,
};

use crate::{
    Listener, LocalFile, LocalFiles,
    cache::{Asked, Cache, Entry, Hit, Meta, length},
    clock::Clock,
    data::Data,
    download::{Download, Loader, storage, unless},
};

/// The number of responses to remember.
const RECENT: usize = 6;
/// The gain provided by the service brings a song to this loudness, in LUFS.
const GAIN_REFERENCE: f32 = -18.0;
/// The loudness assumed when none is known, typical for current releases. Playing
/// too quietly for a moment is better than playing too loudly.
const LIKELY: Loudness = Loudness {
    integrated: -9.0,
    peak: Some(1.0),
};
/// Far larger than any song or episode, in bytes. A larger size is an error of
/// the service and must not fill up the disk.
const LARGEST: u64 = 2 << 30;
/// How long to wait for a better quality if a local file is available.
const PATIENCE: Duration = Duration::from_secs(4);

/// The latest responses of the service, reused while their addresses are valid.
#[derive(Default)]
pub(crate) struct Recent(Mutex<VecDeque<Answered>>);

/// A request to the service, and the account it is made for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Question {
    pub request: MediaRequest,
    pub by: Option<Listener>,
}

impl Question {
    fn is_same(&self, other: &Self) -> bool {
        let key = |of: &Self| (of.request.track, of.request.quality, of.by);
        key(self) == key(other)
    }

    fn asked(&self, now: i64) -> Asked {
        Asked {
            by: self.by,
            quality: self.request.quality,
            at: now,
        }
    }
}

struct Answered {
    question: Question,
    media: Media,
    at: Instant,
}

impl Recent {
    pub fn get(&self, question: &Question, now: Instant) -> Option<Media> {
        let recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let fits = |answered: &&Answered| {
            answered.question.is_same(question)
                && now.duration_since(answered.at) < answered.media.valid_for
        };
        recent.iter().find(fits).map(|found| found.media.clone())
    }

    pub fn put(&self, question: Question, media: &Media, now: Instant) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|old| !old.question.is_same(&question));
        recent.truncate(RECENT - 1);
        recent.push_front(Answered {
            question,
            media: media.clone(),
            at: now,
        });
    }

    pub fn clear(&self) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.clear();
    }
}

/// The stream that is actually played, which can differ from the requested one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stream {
    pub quality: Quality,
    /// Bits per second.
    pub bitrate: u32,
    /// Set if only this part of the track can be played. Positions count from its
    /// start.
    pub trial: Option<Trial>,
}

/// An audio source for the engine, with its metadata.
#[derive(Clone)]
pub(crate) struct Sound {
    pub stream: Stream,
    pub size: u64,
    /// Duration of the whole track, even if only a part of it is played.
    pub duration: Option<Duration>,
    /// `None` if unknown; see [`Sound::likely_loudness`].
    pub loudness: Option<Loudness>,
    /// Delivers the loudness once it has been measured.
    pub measuring: Option<Receiver<Loudness>>,
    pub source: Arc<dyn ByteSource>,
    pub part: Part,
    pub kind: Kind,
    /// As returned by the service.
    md5: Option<Arc<str>>,
    /// The quality of the local file, if this stream replaces it with a better
    /// one.
    pub over: Option<Quality>,
}

/// A song streamed in a better quality than its local file. The data is fully
/// loaded.
pub struct Better {
    pub track: Track,
    /// The quality of the local file.
    pub file: Quality,
    /// The quality of the stream.
    pub quality: Quality,
    pub size: u64,
    pub md5: Option<Arc<str>>,
    source: Arc<dyn ByteSource>,
}

impl Better {
    pub(crate) fn new(track: Track, file: Quality, sound: &Sound) -> Self {
        Self {
            track,
            file,
            quality: sound.stream.quality,
            size: sound.size,
            md5: sound.md5.clone(),
            source: sound.source.clone(),
        }
    }

    /// Reads data starting at an offset. Blocks on disk I/O.
    pub fn read_at(&self, at: u64, buffer: &mut [u8]) -> io::Result<usize> {
        let mut cx = Context::from_waker(Waker::noop());
        match self.source.poll_read_at(&mut cx, at, buffer) {
            Poll::Ready(result) => result,
            Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

#[derive(Clone)]
pub(crate) enum Kind {
    Cached(Arc<Entry>),
    Download(Arc<Download>),
    /// A local file, with the matching track of the service if there is one.
    File(Option<Track>),
}

/// A source that turned out not to be playable.
pub(crate) enum Bad {
    Cached(Arc<Entry>),
    /// The user's own file. It is not deleted, only skipped.
    File,
    /// The stream from the service.
    Online,
}

/// A request to open a track for playback.
pub(crate) struct Order {
    /// `question` can contain a different ID if the service provides the audio
    /// under another one.
    pub track: Track,
    pub question: Question,
    /// The minimum quality a local file needs to be used directly; `None` accepts
    /// any.
    pub worth: Option<Quality>,
    pub duration: Option<Duration>,
}

impl Sound {
    fn cached(hit: Hit) -> Self {
        let meta = &hit.entry.meta;
        Self {
            stream: Stream {
                quality: meta.quality,
                bitrate: meta.bitrate,
                trial: None,
            },
            size: hit.source.size(),
            duration: meta.duration,
            loudness: loudness(meta.gain, meta.peak),
            measuring: None,
            source: Arc::new(hit.source),
            part: Part::default(),
            md5: Some(meta.md5.clone()),
            over: None,
            kind: Kind::Cached(hit.entry),
        }
    }

    fn local(file: LocalFile, known: Option<Track>) -> Self {
        Self {
            stream: Stream {
                quality: file
                    .quality
                    .or_else(|| Quality::of_rate(file.bitrate))
                    .unwrap_or(Quality::Standard),
                bitrate: file.bitrate,
                trial: None,
            },
            size: file.source.size(),
            duration: file.duration,
            loudness: loudness(file.gain, file.peak),
            measuring: file.measuring,
            source: file.source,
            part: file.part,
            kind: Kind::File(known),
            md5: None,
            over: None,
        }
    }

    pub fn is_complete(&self) -> bool {
        match &self.kind {
            Kind::Cached(_) | Kind::File(_) => true,
            Kind::Download(download) => download.is_complete(),
        }
    }

    pub fn likely_loudness(&self) -> Loudness {
        self.loudness.unwrap_or(LIKELY)
    }
}

fn loudness(gain: Option<f32>, peak: Option<f32>) -> Option<Loudness> {
    gain.map(|gain| Loudness {
        integrated: GAIN_REFERENCE - gain,
        peak,
    })
}

#[derive(Clone)]
pub(crate) struct Fetcher {
    pub backend: Arc<dyn Playback>,
    pub clock: Arc<dyn Clock>,
    pub cache: Option<Arc<Cache>>,
    pub recent: Arc<Recent>,
    pub files: Option<Arc<dyn LocalFiles>>,
}

impl Fetcher {
    async fn file(&self, id: FileId) -> Result<Sound> {
        let Some(files) = self.files.clone() else {
            let error = "no music library is available";
            return Err(Error::new(ErrorKind::NotFound, error));
        };
        let file = unblock(move || files.open(id)).await?;
        let known = file.song.map(Track::Song);
        Ok(Sound::local(file, known))
    }

    /// Opens the local file of a track of the service, if there is one.
    async fn on_this_machine(&self, track: Track) -> Option<Sound> {
        let files = self.files.clone()?;
        if !files.has_file(track) {
            return None;
        }
        match unblock(move || files.open_file(track)).await {
            Ok(file) => Some(Sound::local(file, Some(track))),
            Err(error) => {
                log::warn!("failed to open the local file of a track: {error}");
                None
            }
        }
    }

    /// Finds a source for a track. If a loader is returned, it has to run for the
    /// data to arrive. `bad` is the source that turned out not to be playable.
    pub async fn open(&self, order: Order, bad: Option<Bad>) -> Result<(Sound, Option<Loader>)> {
        if let Track::File(id) = order.track {
            return Ok((self.file(id).await?, None));
        }
        let file = match bad {
            Some(Bad::File) => None,
            _ => self.on_this_machine(order.track).await,
        };
        if let Some(Bad::Cached(entry)) = bad {
            self.disk(move |cache| {
                cache.remove(&entry);
                None
            })
            .await;
        } else if matches!(bad, Some(Bad::Online))
            && let Some(file) = file
        {
            return Ok((file, None));
        }
        let Some(file) = file else {
            return self.online(order.question, order.duration).await;
        };
        let quality = file.stream.quality;
        // Episodes are usually played only once, so any local file is good enough.
        let is_song = matches!(order.track, Track::Song(_));
        if !is_song || order.worth.is_none_or(|worth| quality >= worth) {
            return Ok((file, None));
        }
        let online = self.online(order.question, order.duration);
        match unless(self.clock.sleep(PATIENCE), online).await {
            Some(Ok((mut sound, loader)))
                if sound.stream.quality > quality && sound.stream.trial.is_none() =>
            {
                sound.over = Some(quality);
                return Ok((sound, loader));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => log::info!("using the local file of a song: {error}"),
            None => log::info!("using the local file of a song: the service timed out"),
        }
        Ok((file, None))
    }

    /// Like [`open`](Self::open), but accepts any file of the track that can be
    /// played without the network.
    pub async fn sample(&self, order: Order, bad: Option<Bad>) -> Result<(Sound, Option<Loader>)> {
        if bad.is_none() && !matches!(order.track, Track::File(_)) {
            if let Some(file) = self.on_this_machine(order.track).await {
                return Ok((file, None));
            }
            let Question { request, by } = order.question;
            let hit = self.disk(move |cache| cache.find_any(request.track, by));
            if let Some(hit) = hit.await {
                return Ok((Sound::cached(hit), None));
            }
        }
        self.open(order, bad).await
    }

    /// Finds a source for a track of the service, in the cache or online.
    async fn online(
        &self,
        question: Question,
        duration: Option<Duration>,
    ) -> Result<(Sound, Option<Loader>)> {
        let now = self.clock.wall();
        let Question { request, by } = question;
        let MediaRequest { track, quality, .. } = request;
        let media = match self.recent.get(&question, self.clock.now()) {
            Some(media) => media,
            None => {
                let found = self.disk(move |cache| cache.find(track, quality, by, now));
                if let Some(hit) = found.await {
                    return Ok((Sound::cached(hit), None));
                }
                match self.backend.media(request).await {
                    Ok(media) if media.size > LARGEST => {
                        let error = format!("invalid audio file size: {} bytes", media.size);
                        return Err(Error::new(ErrorKind::Protocol, error));
                    }
                    Ok(media) => {
                        self.recent.put(question, &media, self.clock.now());
                        media
                    }
                    Err(error) if error.kind == ErrorKind::Offline => {
                        let hit = self.disk(move |cache| cache.find_any(track, by)).await;
                        return hit.map(|hit| (Sound::cached(hit), None)).ok_or(error);
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        let asked = question.asked(now);
        if let Some(meta) = Meta::new(&media)
            && let Some(hit) = self.disk(move |cache| cache.find_same(&meta, asked)).await
        {
            return Ok((Sound::cached(hit), None));
        }

        let size = media.size;
        let cache = self.cache.clone();
        let data = unblock(move || match cache {
            Some(cache) => cache.part(size),
            None => Data::memory(size),
        });
        let data = data.await.map_err(|error| storage(&error))?;
        let download = Download::new(size, data);
        let sound = Sound {
            stream: Stream {
                quality: media.quality,
                bitrate: media.bitrate,
                trial: media.trial,
            },
            size,
            duration: media.duration,
            loudness: loudness(media.gain, media.peak),
            measuring: None,
            source: download.clone(),
            part: Part::default(),
            kind: Kind::Download(download.clone()),
            md5: media.md5.clone(),
            over: None,
        };
        let plays = match media.trial {
            Some(trial) => trial.end.checked_sub(trial.start),
            None => sound.duration.or(duration),
        };
        let loader = Loader {
            download,
            backend: self.backend.clone(),
            clock: self.clock.clone(),
            recent: self.recent.clone(),
            duration: plays.or(length(size, media.bitrate)).unwrap_or_default(),
            media,
            question,
            refreshes: Vec::new(),
        };
        Ok((sound, Some(loader)))
    }

    async fn disk(&self, work: impl FnOnce(&Cache) -> Option<Hit> + Send + 'static) -> Option<Hit> {
        let cache = self.cache.clone()?;
        unblock(move || work(&cache)).await
    }

    /// Adds a complete download to the cache.
    pub async fn keep(&self, download: Arc<Download>, media: Media, question: Question) {
        let meta = Meta::new(&media);
        let (Some(cache), Some(meta)) = (self.cache.clone(), meta) else {
            return;
        };
        let asked = question.asked(self.clock.wall());
        unblock(move || match cache.keep(&download.data, meta, asked) {
            Ok(Some(entry)) => {
                let _ = download.kept.set(entry);
            }
            Ok(None) => {}
            Err(error) => log::warn!("failed to cache an audio file: {error}"),
        })
        .await;
    }
}
