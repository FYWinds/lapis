use std::sync::Arc;

use lapis_model::{AlbumId, ArtistId, Playability, PlaylistId, Scene, Song, SongId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EpisodeId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PodcastId(pub u64);

/// One thing to play. A queue holds a track at most once, so the track itself
/// names its place there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Song(SongId),
    Episode(EpisodeId),
}

/// The list something was played from, as the interface names it and leads back
/// to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub origin: Origin,
    pub name: Arc<str>,
    /// What the service is told when it is asked for the sound.
    pub scene: Scene,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Playlist(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    /// Today's recommendations.
    Daily,
    /// Has no page to go back to, like a selection of songs.
    Other,
}

/// A track on its way into the queue, with what is known about playing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub track: Track,
    /// `None` while the details of the song are not loaded. It counts as
    /// playable until [`Queue::update`](super::Queue::update) says otherwise.
    pub play: Option<Playability>,
}

impl From<Track> for Candidate {
    fn from(track: Track) -> Self {
        Self { track, play: None }
    }
}

impl From<SongId> for Candidate {
    fn from(song: SongId) -> Self {
        Track::Song(song).into()
    }
}

impl From<&Song> for Candidate {
    fn from(song: &Song) -> Self {
        Self {
            track: Track::Song(song.id),
            play: Some(song.access.play),
        }
    }
}

/// A song the service chose, for the heartbeat mode or for roaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub song: SongId,
    pub play: Option<Playability>,
    /// New to the user, as opposed to one of the liked songs mixed in. Says
    /// nothing for roaming.
    pub recommended: bool,
    /// The service's name for why it chose the song. It wants it back when the
    /// song is skipped or reported.
    pub alg: Option<Arc<str>>,
}

/// A track in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub track: Track,
    /// The list it was taken from, which for a track the user added is not the
    /// list the queue started with. `None` for a song roaming came up with.
    pub source: Option<&'a Source>,
    /// Came with the heartbeat mode and is not one of the liked songs.
    pub recommended: bool,
    pub alg: Option<&'a Arc<str>>,
}
