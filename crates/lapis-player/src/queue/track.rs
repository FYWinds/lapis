use std::sync::Arc;

use lapis_model::{Origin, Pick, Playability, PodcastId, Scene, Song, SongId, Track};
use serde::{Deserialize, Serialize};

/// The list something was played from, as the interface names it and leads back
/// to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub origin: Origin,
    pub name: Arc<str>,
    /// What the service is told when it is asked for the sound.
    pub scene: Scene,
}

impl Source {
    /// The podcast a track from here belongs to, if that is what this is.
    pub(super) fn podcast(&self, track: Track) -> Option<PodcastId> {
        match (track, &self.origin) {
            (Track::Episode(_), Origin::Podcast(podcast)) => Some(*podcast),
            _ => None,
        }
    }
}

/// A track on its way into the queue, with what is known about playing it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub track: Track,
    /// `None` while the details of the song are not loaded. It counts as
    /// playable until [`Queue::update`](super::Queue::update) says otherwise.
    pub play: Option<Playability>,
    /// Of an episode, if it is known. There is no need for it when the
    /// [source](Source) is the podcast.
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
    /// The list it was taken from, which for a track the user added is not the
    /// list the queue started with. `None` for a song roaming came up with.
    pub source: Option<&'a Source>,
    /// Came with the heartbeat mode and is not one of the liked songs.
    pub recommended: bool,
    pub alg: Option<&'a Arc<str>>,
    /// The list it is from was started as a whole, not by picking a track.
    pub whole_list: bool,
    /// Of an episode, as far as it is known.
    pub podcast: Option<PodcastId>,
}
