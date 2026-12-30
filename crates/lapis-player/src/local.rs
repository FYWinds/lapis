use std::{sync::Arc, time::Duration};

use async_channel::Receiver;
use lapis_audio::{ByteSource, Loudness, Part};
use lapis_model::{FileId, Quality, Result, SongId, Track};

use crate::queue::Credits;

/// Gives the player access to local files: downloads and the user's own music.
pub trait LocalFiles: Send + Sync + 'static {
    /// Opens a file of the music library. Called each time the file is about to
    /// be played. May block on disk I/O. Fails with
    /// [`NotFound`](lapis_model::ErrorKind::NotFound) if the file no longer
    /// exists; the player then skips to the next track.
    fn open(&self, id: FileId) -> Result<LocalFile>;

    /// Whether there is a local file for a song or episode of the service. It can
    /// then be played even if the service does not provide it. Must return
    /// immediately and must not call the player: it is called for every track of
    /// a list.
    fn has_file(&self, track: Track) -> bool;

    /// Opens that file. Called each time it is about to be played. May block on
    /// disk I/O. If this fails or the file cannot be played, the player falls
    /// back to the service. It also asks the service if the user wants a better
    /// quality.
    fn open_file(&self, track: Track) -> Result<LocalFile>;

    /// The credits of files of the music library, in the same order, and the
    /// catalog songs that match them. `None` for unknown files. Must return
    /// immediately and must not call the player: it is called with all files of a
    /// list.
    fn credits(&self, _files: &[FileId]) -> Vec<Option<(Credits, Option<SongId>)>> {
        Vec::new()
    }

    /// The loudness of a track's file, if already known. Minus infinity for a
    /// silent file. `None` for a part of a file, because every part is assumed to
    /// be as loud as the whole file. Must return immediately.
    fn loudness(&self, _track: Track) -> Option<Loudness> {
        None
    }

    /// Measures the loudness of fully loaded audio when the service provides no
    /// value. Nothing is sent if measuring fails. Dropping the receiver means the
    /// result is no longer needed. Must return immediately. `None` if measuring
    /// is not supported.
    fn measure(&self, _source: Arc<dyn ByteSource>) -> Option<Receiver<Loudness>> {
        None
    }
}

/// A local file that has been opened for playback.
pub struct LocalFile {
    pub source: Arc<dyn ByteSource>,
    /// The part of the file that contains the song, if a cue sheet splits the
    /// file into several.
    pub part: Part,
    /// Duration of the part.
    pub duration: Option<Duration>,
    /// Bits per second; zero when unknown.
    pub bitrate: u32,
    /// `None` if unknown; the quality is then derived from the bit rate.
    pub quality: Option<Quality>,
    /// The gain in dB that brings the file to -18 LUFS, as in ReplayGain tags. If
    /// it is missing, the file is assumed to be loud.
    pub gain: Option<f32>,
    /// The peak sample value, with 1 as full scale.
    pub peak: Option<f32>,
    /// Delivers a more accurate loudness, which is applied as soon as it arrives.
    pub measuring: Option<Receiver<Loudness>>,
    /// The catalog song that matches a file of the library. If there is none,
    /// playback is not reported to the service.
    pub song: Option<SongId>,
}
