use std::sync::Arc;

use lapis_model::{Origin, Pick, Playability, PodcastId, Scene, Song, SongId, Track};
use serde::{Deserialize, Serialize};

/// The list a track was played from. The interface shows its name and links back
/// to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub origin: Origin,
    pub name: Arc<str>,
    /// Sent to the service with requests for the audio address.
    pub scene: Scene,
}

impl Source {
    /// The podcast an episode belongs to, if this source is a podcast.
    pub(super) fn podcast(&self, track: Track) -> Option<PodcastId> {
        match (track, &self.origin) {
            (Track::Episode(_), Origin::Podcast(podcast)) => Some(*podcast),
            _ => None,
        }
    }
}

/// A track to be added to the queue, with its playability if known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub track: Track,
    /// `None` if the details of the song are not loaded. The track counts as
    /// playable until [`Queue::update`](super::Queue::update) reports otherwise.
    pub play: Option<Playability>,
    /// The podcast of an episode, if known. Not needed if the [source](Source) is
    /// the podcast itself.
    pub podcast: Option<PodcastId>,
}

impl From<Track> for Candidate {
    fn from(track: Track) -> Self {
        Self {
            track,
            play: None,
            podcast: None,
        }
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
            podcast: None,
        }
    }
}

impl From<&Pick> for Candidate {
    fn from(pick: &Pick) -> Self {
        Self {
            track: Track::Song(pick.song),
            play: pick.play,
            podcast: None,
        }
    }
}

/// A track in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry<'a> {
    pub track: Track,
    /// The list it was taken from. For tracks the user added, this differs from
    /// the list the queue was started with. `None` for roaming songs.
    pub source: Option<&'a Source>,
    /// Recommended by heartbeat mode, as opposed to one of the liked songs.
    pub recommended: bool,
    pub alg: Option<&'a Arc<str>>,
    /// The list was started as a whole instead of by picking a track.
    pub whole_list: bool,
    /// The track the list was started with, if the user picked one.
    pub picked: Option<Track>,
    /// The podcast of an episode, if known.
    pub podcast: Option<PodcastId>,
}
