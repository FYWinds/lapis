use std::{sync::Arc, time::Duration};

use lapis_audio::{ByteSource, Part};
use lapis_model::{FileId, Result, SongId};

/// The music library of this machine, as far as playing needs it.
pub trait LocalFiles: Send + Sync + 'static {
    /// Opens a file each time it is about to play. May wait for the disk. Fails
    /// with [`NotFound`](lapis_model::ErrorKind::NotFound) for a file that is
    /// no longer there; the player goes on with the next track then.
    fn open(&self, id: FileId) -> Result<LocalFile>;
}

/// A file, open to be played.
pub struct LocalFile {
    pub source: Arc<dyn ByteSource>,
    /// What of it is the song, when a sheet cuts it into several.
    pub part: Part,
    /// Of the part.
    pub duration: Option<Duration>,
    /// Bits per second; zero when unknown.
    pub bitrate: u32,
    /// The correction in dB that brings it to -18 LUFS, which is what ReplayGain
    /// tags have. Without it the loudness stays as it is.
    pub gain: Option<f32>,
    /// The loudest sample, 1 being full scale.
    pub peak: Option<f32>,
    /// The song it is in the catalogue. Without one nobody is told that it was
    /// played.
    pub song: Option<SongId>,
}
