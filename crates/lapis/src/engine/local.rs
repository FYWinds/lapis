//! Local files of songs and episodes, for the player and for checking whether a
//! track has one.

use std::{io, path::Path, sync::Arc};

use async_channel::Receiver;
use blocking::unblock;
use futures_lite::future::block_on;
use lapis_files::{AudioFile, Downloaded, Downloads, Known, Library, LocalSong, Meter};
use lapis_model::{Error, ErrorKind, FileId, Quality, Result, SongId, Track};
use lapis_player::{
    ByteSource, LocalFile, LocalFiles, Loudness, Part,
    queue::{Artists, Credits},
};

use super::{Engine, Metered, lock};

pub struct Files {
    pub library: Arc<Library>,
    pub downloads: Arc<Downloads>,
    pub meter: Arc<Meter>,
}

/// The local file of a song or an episode from the service.
pub enum OwnFile {
    Download(Arc<Downloaded>),
    /// In another of the user's folders.
    Library(Arc<LocalSong>),
}

/// The loudness that the gain brings a song to, in LUFS.
const REFERENCE: f32 = -18.0;

impl OwnFile {
    pub fn quality(&self) -> Quality {
        match self {
            Self::Download(file) => file.quality,
            Self::Library(song) => song.quality,
        }
    }
}

impl Files {
    /// Prefers downloads. Cheap enough to call for every row of a long list.
    pub fn of(&self, track: Track) -> Option<OwnFile> {
        if let Some(file) = self.downloads.state().file_of(track) {
            return Some(OwnFile::Download(file.clone()));
        }
        let Track::Song(id) = track else {
            return None;
        };
        let song = self.library.state().songs.of_online(id).cloned();
        song.map(OwnFile::Library)
    }

    fn open_song(&self, id: FileId) -> Result<LocalFile> {
        let sound = block_on(self.library.sound(id))?;
        let file = LocalFile {
            source: Arc::new(sound.file),
            part: Part {
                start: sound.start,
                end: sound.end,
            },
            duration: sound.duration,
            bitrate: sound.bitrate,
            quality: Some(sound.quality),
            gain: sound.gain,
            peak: sound.peak,
            measuring: None,
            song: sound.online,
        };
        Ok(self.measured(&sound.path, file))
    }

    fn open_download(&self, download: &Downloaded) -> Result<LocalFile> {
        let file = AudioFile::open(&download.path).map_err(|error| {
            let kind = match error.kind() {
                io::ErrorKind::NotFound => ErrorKind::NotFound,
                _ => ErrorKind::Storage,
            };
            Error::new(kind, error.to_string())
        })?;
        let file = LocalFile {
            source: Arc::new(file),
            part: Part::default(),
            duration: None,
            bitrate: download.bitrate,
            quality: Some(download.quality),
            gain: download.gain,
            peak: download.peak,
            measuring: None,
            song: None,
        };
        // The service has already provided the gain, so there is no need to
        // measure.
        if file.gain.is_some() {
            return Ok(file);
        }
        Ok(self.measured(&download.path, file))
    }

    /// Fills in the loudness of a file. A measured value overrides what the file
    /// says about itself.
    pub fn measured(&self, path: &Path, file: LocalFile) -> LocalFile {
        match self.meter.loudness(path) {
            Known::Loudness(Some(loudness)) => LocalFile {
                gain: Some(REFERENCE - loudness.integrated),
                peak: loudness.peak,
                ..file
            },
            Known::Loudness(None) => file,
            Known::Soon(measuring) => LocalFile {
                measuring: Some(measuring),
                ..file
            },
        }
    }
}

impl LocalFiles for Files {
    fn open(&self, id: FileId) -> Result<LocalFile> {
        self.open_song(id)
    }

    fn has_file(&self, track: Track) -> bool {
        self.of(track).is_some()
    }

    fn open_file(&self, track: Track) -> Result<LocalFile> {
        match self.of(track) {
            Some(OwnFile::Download(file)) => self.open_download(&file),
            Some(OwnFile::Library(song)) => self.open_song(song.id),
            None => Err(Error::new(ErrorKind::NotFound, "no local file")),
        }
    }

    fn credits(&self, files: &[FileId]) -> Vec<Option<(Credits, Option<SongId>)>> {
        let state = self.library.state();
        let credits = files.iter().map(|id| {
            let local = state.songs.get(*id)?;
            Some(match local.online.song() {
                Some(online) => {
                    let credits = Credits {
                        title: online.title.clone(),
                        artists: Artists::Catalog(online.artists.clone()),
                    };
                    (credits, Some(online.id))
                }
                None => {
                    let credits = Credits {
                        title: local.tags.title.clone(),
                        artists: Artists::Tags(local.tags.artists.clone()),
                    };
                    (credits, None)
                }
            })
        });
        credits.collect()
    }

    fn loudness(&self, track: Track) -> Option<Loudness> {
        let song = match track {
            Track::File(id) => self.library.state().songs.get(id)?.clone(),
            Track::Song(_) | Track::Episode(_) => match self.of(track)? {
                OwnFile::Library(song) => song,
                OwnFile::Download(file) => {
                    let told = file.gain.map(|gain| Loudness {
                        integrated: REFERENCE - gain,
                        peak: file.peak,
                    });
                    return told.or_else(|| self.meter.known(&file.path));
                }
            },
        };
        if song.cue.is_some() {
            return None;
        }
        self.meter.known(&song.path)
    }

    fn measure(&self, source: Arc<dyn ByteSource>) -> Option<Receiver<Loudness>> {
        Some(self.meter.measure(source))
    }
}

impl Engine {
    /// Returns the loudness correction of a downloaded file in dB, and its peak.
    /// Measures the file with priority if nothing is known. `None` if that is not
    /// possible.
    pub fn loudness_of(
        &self,
        file: &Downloaded,
    ) -> impl Future<Output = Option<(f32, Option<f32>)>> + use<> {
        let told = file.gain.map(|gain| (gain, file.peak));
        let (meter, path) = (self.meter.clone(), file.path.clone());
        async move {
            if told.is_some() {
                return told;
            }
            let loudness = match unblock(move || meter.loudness(&path)).await {
                Known::Loudness(loudness) => loudness?,
                Known::Soon(measured) => measured.recv().await.ok()?,
            };
            Some((REFERENCE - loudness.integrated, loudness.peak))
        }
    }

    /// Measures the loudness of files that have not been measured yet. Call when
    /// the music library or the downloads change, and once at startup.
    pub fn measure_files(&self) {
        // Locked before the states are read, so that the latest ones win.
        let mut metered = lock(&self.metered);
        let (local, downloads) = (self.local.state(), self.downloads.state());
        // Both look empty until they are loaded.
        if !local.loaded || !downloads.loaded {
            return;
        }
        // Most changes only update progress.
        let same = |(songs, files): &Metered| {
            Arc::ptr_eq(songs, &local.songs) && Arc::ptr_eq(files, downloads.files())
        };
        if metered.as_ref().is_some_and(same) {
            return;
        }
        *metered = Some((local.songs.clone(), downloads.files().clone()));
        let downloads = downloads.files().iter().filter(|file| file.gain.is_none());
        let downloads = downloads.map(|file| file.path.clone());
        let songs = local.songs.all().iter().chain(local.songs.away());
        let songs = songs.map(|song| song.path.clone());
        self.meter.set_files(downloads.chain(songs).collect());
    }
}
