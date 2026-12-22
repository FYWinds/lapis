use std::{ops::Range, pin::Pin, sync::Arc, time::Duration};

use bytes::Bytes;
use futures_core::Stream;
use serde::{Deserialize, Serialize};

use crate::{
    Account, Artwork, Media, Playlist, PlaylistId, PlaylistSummary, Quality, Result, Song, SongId,
};

/// An answer on its way. It must make progress on any executor: a backend that
/// needs a runtime of its own hands the work over to it.
pub type Answer<T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'static>>;

/// Where everything comes from. The network layer is one, made-up data for
/// building the interface is another; the interface cannot tell them apart.
///
/// Dropping an answer gives up on it. A method grows here only together with
/// the page that needs it.
pub trait Backend: Send + Sync + 'static {
    /// Who is signed in, from the saved session. `None` without one.
    fn account(&self) -> Answer<Option<Account>>;

    /// A new code to show for signing in.
    fn login_code(&self) -> Answer<LoginCode>;

    /// How signing in with this code is going. Waits as long as the service
    /// wants between two questions, so it can be called in a loop.
    fn login_step(&self, code: &LoginCode) -> Answer<LoginStep>;

    /// Forgets the session here, even when the service cannot be told.
    fn sign_out(&self) -> Answer<()>;

    /// Answers once the service ends the session by itself: signed in on too
    /// many devices, password changed. Ask again after it answered.
    fn session_ended(&self) -> Answer<SessionEnd>;

    /// The account's own playlists, the liked songs first, then the ones it
    /// subscribed to.
    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>>;

    fn playlist(&self, id: PlaylistId) -> Answer<Playlist>;

    /// Any number of songs, in the order asked for. Ones the catalogue no
    /// longer has are left out.
    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>>;

    fn media(&self, request: MediaRequest) -> Answer<Media>;

    /// The bytes of a file, from the start of the range on. Answers once the
    /// server agreed to send them; the stream may end early with an error, and
    /// what came before it is good. [`ErrorKind::Expired`] asks for a new
    /// address, everything else was already tried more than once.
    ///
    /// [`ErrorKind::Expired`]: crate::ErrorKind::Expired
    fn audio(&self, request: AudioRequest) -> Answer<AudioStream>;
}

/// One attempt at signing in with a phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCode {
    pub key: Arc<str>,
    /// What the QR code says.
    pub content: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginStep {
    Waiting,
    /// Scanned; to be confirmed on the phone. Who it is, as far as it is told
    /// before that.
    Scanned {
        name: Arc<str>,
        avatar: Artwork,
    },
    Done(Account),
    /// Expired or turned down on the phone: the service does not say which.
    Expired,
}

/// What the service says when it ends a session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionEnd {
    pub title: Option<Arc<str>>,
    pub message: Option<Arc<str>>,
    /// It also wants the queue emptied.
    pub clear_queue: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaRequest {
    pub song: SongId,
    /// The most that is wanted; the answer may be less.
    pub quality: Quality,
    pub scene: Scene,
}

/// Dropping it ends the transfer.
pub type AudioStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

#[derive(Debug, Clone)]
pub struct AudioRequest {
    pub media: Media,
    /// Bytes, within the size of the file.
    pub range: Range<u64>,
    /// How long the whole file plays, as far as the song tells.
    pub duration: Duration,
    pub purpose: Purpose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Play,
    Preload,
}

/// Where a song was put into the queue from. The service wants to know when
/// asked for the sound, because rights can depend on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scene {
    Liked,
    Heartbeat,
    Roam,
    Daily,
    Search,
    #[default]
    Elsewhere,
}
