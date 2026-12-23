use std::{sync::Arc, time::Duration};

use async_channel::Receiver;
use lapis_audio::{ByteSource, Loudness, Part};
use lapis_model::{FileId, Quality, Result, SongId, Track};

/// The files on this machine, as far as playing needs them: the user's own, and
/// what was downloaded.
pub trait LocalFiles: Send + Sync + 'static {
    /// Opens a file of the music library each time it is about to play. May
    /// wait for the disk. Fails with
    /// [`NotFound`](lapis_model::ErrorKind::NotFound) for a file that is no
    /// longer there; the player goes on with the next track then.
    fn open(&self, id: FileId) -> Result<LocalFile>;

    /// Whether a song or an episode was downloaded. It can be played then even
    /// if the service would not give it. Has to answer at once, and must not
    /// call the player: it is asked about every track of a list.
    fn has_download(&self, track: Track) -> bool;

    /// Opens a downloaded file each time it is about to play. May wait for the
    /// disk. When it fails, or the file turns out not to play, the service is
    /// asked instead.
    fn open_download(&self, track: Track) -> Result<LocalFile>;

    /// Finds out how loud something is that the service says nothing about, once
    /// all of it is there. Nothing comes when it cannot be told, and nobody
    /// waits for it any more once the receiver is dropped. Has to answer at
    /// once. `None` if nobody does such a thing.
    fn measure(&self, _source: Arc<dyn ByteSource>) -> Option<Receiver<Loudness>> {
        None
    }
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
    /// What the service called it. Otherwise the bitrate tells.
    pub quality: Option<Quality>,
    /// The correction in dB that brings it to -18 LUFS, which is what ReplayGain
    /// tags have. Without it the file is taken for a loud one.
    pub gain: Option<f32>,
    /// The loudest sample, 1 being full scale.
    pub peak: Option<f32>,
    /// What is known better soon, and heard as soon as it is.
    pub measuring: Option<Receiver<Loudness>>,
    /// The song it is in the catalogue, for a file of the library. Without one
    /// the service is not told that it was played.
    pub song: Option<SongId>,
}
