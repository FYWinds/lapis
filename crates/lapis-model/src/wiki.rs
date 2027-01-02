use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{ArtistRef, Artwork, PlaylistSummary, SongId};

/// Background information about a song. Any part can be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongWiki {
    pub introduction: Option<Arc<str>>,
    /// Genre, language, tempo and so on, as named and ordered by the service.
    pub facts: Vec<WikiFact>,
    /// One entry for each role.
    pub credits: Vec<WikiCredit>,
    pub awards: Vec<WikiAward>,
    pub appearances: Vec<WikiAppearance>,
    /// Other recordings of the song, including covers by other artists.
    pub versions: Vec<SongId>,
    pub similar: Vec<SongId>,
    pub playlists: Vec<PlaylistSummary>,
}

impl SongWiki {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiFact {
    pub name: Arc<str>,
    pub values: Vec<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiCredit {
    pub role: Arc<str>,
    pub people: Vec<ArtistRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiAward {
    /// The name of the event or the chart.
    pub title: Arc<str>,
    pub prize: Option<Arc<str>>,
    pub artwork: Artwork,
}

/// A film, a show or a game that uses the song.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WikiAppearance {
    pub title: Arc<str>,
    /// The type of the work, and what the song is used for in it.
    pub kind: Option<Arc<str>>,
    pub role: Option<Arc<str>>,
    pub artwork: Artwork,
}

/// The account's history with a song. At least one of the fields is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SongMemory {
    pub first_played_at: Option<i64>,
    pub play_count: Option<u64>,
    pub liked_at: Option<i64>,
}
