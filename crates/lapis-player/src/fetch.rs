//! From a track to something that can be played.

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use blocking::unblock;
use lapis_audio::{ByteSource, Loudness, Part};
use lapis_model::{
    Error, ErrorKind, FileId, Media, MediaRequest, Playback, Quality, Result, SongId, Track, Trial,
};

use crate::{
    LocalFiles,
    cache::{Cache, Entry, Hit, Meta, length},
    clock::Clock,
    data::Data,
    download::{Download, Loader},
};

/// How many answers are remembered.
const RECENT: usize = 6;
/// The service gives the gain that brings a song to this loudness, in LUFS.
const GAIN_REFERENCE: f32 = -18.0;

/// The latest answers of the service, for as long as their addresses work.
#[derive(Default)]
pub(crate) struct Recent(Mutex<VecDeque<Answered>>);

struct Answered {
    track: Track,
    asked: Quality,
    media: Media,
    at: Instant,
}

impl Recent {
    pub fn get(&self, request: MediaRequest, now: Instant) -> Option<Media> {
        let recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let fits = |answered: &&Answered| {
            (answered.track, answered.asked) == (request.track, request.quality)
                && now.duration_since(answered.at) < answered.media.valid_for
        };
        recent.iter().find(fits).map(|found| found.media.clone())
    }

    pub fn put(&self, request: MediaRequest, media: &Media, now: Instant) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (track, asked) = (request.track, request.quality);
        recent.retain(|old| (old.track, old.asked) != (track, asked));
        recent.truncate(RECENT - 1);
        recent.push_front(Answered {
            track,
            asked,
            media: media.clone(),
            at: now,
        });
    }

    pub fn clear(&self) {
        let mut recent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        recent.clear();
    }
}

/// What plays, as opposed to what was asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stream {
    pub quality: Quality,
    /// Bits per second.
    pub bitrate: u32,
    /// Only this part of the track plays. Positions count from its start.
    pub trial: Option<Trial>,
}

/// Something the engine can play.
#[derive(Clone)]
pub(crate) struct Sound {
    pub stream: Stream,
    pub size: u64,
    /// Of the whole track, also when only a part of it plays.
    pub duration: Option<Duration>,
    pub loudness: Option<Loudness>,
    pub source: Arc<dyn ByteSource>,
    pub part: Part,
    pub kind: Kind,
}

#[derive(Clone)]
pub(crate) enum Kind {
    Cached(Arc<Entry>),
    Download(Arc<Download>),
    /// Of the user's own. With the song it is in the catalogue.
    File(Option<SongId>),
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
            source: Arc::new(hit.source),
            part: Part::default(),
            kind: Kind::Cached(hit.entry),
        }
    }

    pub fn is_complete(&self) -> bool {
        match &self.kind {
            Kind::Cached(_) | Kind::File(_) => true,
            Kind::Download(download) => download.is_complete(),
        }
    }
}

fn loudness(gain: Option<f32>, peak: Option<f32>) -> Option<Loudness> {
    gain.map(|gain| Loudness {
        integrated: GAIN_REFERENCE - gain,
        peak,
    })
}

/// The level that a file of this many bits per second comes closest to.
fn nearest(bitrate: u32) -> Quality {
    match bitrate {
        0..=150_000 => Quality::Standard,
        150_001..=300_000 => Quality::Higher,
        300_001..=400_000 => Quality::ExHigh,
        400_001..1_999_000 => Quality::Lossless,
        1_999_000.. => Quality::HiRes,
    }
}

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
            let error = "there is no music library";
            return Err(Error::new(ErrorKind::NotFound, error));
        };
        let file = unblock(move || files.open(id)).await?;
        Ok(Sound {
            stream: Stream {
                quality: nearest(file.bitrate),
                bitrate: file.bitrate,
                trial: None,
            },
            size: file.source.size(),
            duration: file.duration,
            loudness: loudness(file.gain, file.peak),
            source: file.source,
            part: file.part,
            kind: Kind::File(file.song),
        })
    }

    /// Finds the sound of a track. With a loader, that has to run for it to be
    /// there. `duration` is that of the track if it is known, and `bad` a file
    /// that turned out not to play.
    pub async fn open(
        &self,
        request: MediaRequest,
        duration: Option<Duration>,
        bad: Option<Arc<Entry>>,
    ) -> Result<(Sound, Option<Loader>)> {
        let now = self.clock.wall();
        let MediaRequest { track, quality, .. } = request;
        if let Some(bad) = bad {
            self.disk(move |cache| {
                cache.remove(&bad);
                None
            })
            .await;
        }
        if let Track::File(id) = track {
            return Ok((self.file(id).await?, None));
        }

        let media = match self.recent.get(request, self.clock.now()) {
            Some(media) => media,
            None => {
                let found = self.disk(move |cache| cache.find(track, quality, now));
                if let Some(hit) = found.await {
                    return Ok((Sound::cached(hit), None));
                }
                match self.backend.media(request).await {
                    Ok(media) => {
                        self.recent.put(request, &media, self.clock.now());
                        media
                    }
                    Err(error) if error.kind == ErrorKind::Offline => {
                        let hit = self.disk(move |cache| cache.find_any(track)).await;
                        return hit.map(|hit| (Sound::cached(hit), None)).ok_or(error);
                    }
                    Err(error) => return Err(error),
                }
            }
        };
        if let Some(meta) = Meta::new(&media, quality, now)
            && let Some(hit) = self.disk(move |cache| cache.find_same(&meta)).await
        {
            return Ok((Sound::cached(hit), None));
        }

        let size = media.size;
        let cache = self.cache.clone();
        let data = unblock(move || match cache {
            Some(cache) => cache.part(size),
            None => Data::memory(size),
        });
        let download = Download::new(size, data.await);
        let sound = Sound {
            stream: Stream {
                quality: media.quality,
                bitrate: media.bitrate,
                trial: media.trial,
            },
            size,
            duration: media.duration,
            loudness: loudness(media.gain, media.peak),
            source: download.clone(),
            part: Part::default(),
            kind: Kind::Download(download.clone()),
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
            request,
            refreshes: Vec::new(),
        };
        Ok((sound, Some(loader)))
    }

    async fn disk(&self, work: impl FnOnce(&Cache) -> Option<Hit> + Send + 'static) -> Option<Hit> {
        let cache = self.cache.clone()?;
        unblock(move || work(&cache)).await
    }

    /// Puts a complete download into the cache.
    pub async fn keep(&self, download: Arc<Download>, media: Media, asked: Quality) {
        let meta = Meta::new(&media, asked, self.clock.wall());
        let (Some(cache), Some(meta)) = (self.cache.clone(), meta) else {
            return;
        };
        unblock(move || match cache.keep(&download.data, meta) {
            Ok(Some(entry)) => {
                let _ = download.kept.set(entry);
            }
            Ok(None) => {}
            Err(error) => log::warn!("an audio file was not kept: {error}"),
        })
        .await;
    }
}
