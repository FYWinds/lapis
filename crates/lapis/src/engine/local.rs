//! The files on this machine, for the player.

use std::{
    io,
    sync::Arc,
    task::{Context, Poll},
};

use futures_lite::future::block_on;
use lapis_files::{AudioFile, Downloads, Library};
use lapis_model::{Error, ErrorKind, FileId, Result, Track};
use lapis_player::{ByteSource, LocalFile, LocalFiles, Part};

pub struct Files {
    pub library: Arc<Library>,
    pub downloads: Arc<Downloads>,
}

/// A file from any place on, as the player reads it.
struct Sound(AudioFile);

impl ByteSource for Sound {
    fn size(&self) -> u64 {
        self.0.size()
    }

    fn poll_read_at(
        &self,
        _: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        Poll::Ready(self.0.read_at(offset, buf))
    }
}

impl LocalFiles for Files {
    fn open(&self, id: FileId) -> Result<LocalFile> {
        let sound = block_on(self.library.sound(id))?;
        Ok(LocalFile {
            source: Arc::new(Sound(sound.file)),
            part: Part {
                start: sound.start,
                end: sound.end,
            },
            duration: sound.duration,
            bitrate: sound.bitrate,
            quality: None,
            gain: sound.gain,
            peak: sound.peak,
            song: sound.online,
        })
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
        Ok(LocalFile {
            source: Arc::new(Sound(file)),
            part: Part::default(),
            duration: None,
            bitrate: download.bitrate,
            quality: Some(download.quality),
            gain: download.gain,
            peak: download.peak,
            song: None,
        })
    }
}
