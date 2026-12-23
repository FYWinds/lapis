//! The files on this machine, for the player.

use std::{io, path::Path, sync::Arc};

use async_channel::Receiver;
use futures_lite::future::block_on;
use lapis_files::{AudioFile, Downloads, Known, Library, Meter};
use lapis_model::{Error, ErrorKind, FileId, Result, Track};
use lapis_player::{ByteSource, LocalFile, LocalFiles, Loudness, Part};

use super::{Engine, Metered, lock};

pub struct Files {
    pub library: Arc<Library>,
    pub downloads: Arc<Downloads>,
    pub meter: Arc<Meter>,
}

impl Files {
    /// Puts in how loud a file is. What was measured is right, whatever the file
    /// says about itself.
    pub fn measured(&self, path: &Path, file: LocalFile) -> LocalFile {
        /// What the gain is meant to bring a song to, in LUFS.
        const REFERENCE: f32 = -18.0;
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
        let sound = block_on(self.library.sound(id))?;
        let file = LocalFile {
            source: Arc::new(sound.file),
            part: Part {
                start: sound.start,
                end: sound.end,
            },
            duration: sound.duration,
            bitrate: sound.bitrate,
            quality: None,
            gain: sound.gain,
            peak: sound.peak,
            measuring: None,
            song: sound.online,
        };
        Ok(self.measured(&sound.path, file))
    }

    fn has_download(&self, track: Track) -> bool {
        self.downloads.state().file_of(track).is_some()
    }

    fn open_download(&self, track: Track) -> Result<LocalFile> {
        let state = self.downloads.state();
        let download = state
            .file_of(track)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "it was not downloaded"))?;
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
        // The service knows as well, and at once.
        if file.gain.is_some() {
            return Ok(file);
        }
        Ok(self.measured(&download.path, file))
    }

    fn measure(&self, source: Arc<dyn ByteSource>) -> Option<Receiver<Loudness>> {
        Some(self.meter.measure(source))
    }
}

impl Engine {
    /// Has the files measured that nobody has measured yet. To be called when the
    /// music library or the downloads tell about a change, and once at the
    /// start.
    pub fn measure_files(&self) {
        // Held from before the states are read: the later ones are to win.
        let mut metered = lock(&self.metered);
        let (local, downloads) = (self.local.state(), self.downloads.state());
        // Until then it would look as if there were none.
        if !local.loaded || !downloads.loaded {
            return;
        }
        // Most changes are about how far something has come.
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
