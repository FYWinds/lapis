use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    AlbumSummary, Answer, ArtistSummary, Cursor, Episode, Page, Person, PlaylistSummary,
    PodcastSummary, Song,
};

pub trait Search: Send + Sync + 'static {
    /// What everybody searches for, the most wanted first.
    fn hot_searches(&self) -> Answer<Vec<HotSearch>>;

    /// What to go on with after what was typed so far.
    fn suggestions(&self, typed: Arc<str>) -> Answer<Suggestions>;

    /// A little of everything.
    fn search(&self, query: SearchQuery) -> Answer<SearchOverview>;

    fn search_songs(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Song>>;
    fn search_lyrics(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<LyricMatch>>;
    fn search_playlists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PlaylistSummary>>;
    fn search_albums(&self, query: SearchQuery, from: Option<Cursor>)
    -> Answer<Page<AlbumSummary>>;
    fn search_artists(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<ArtistSummary>>;
    fn search_podcasts(
        &self,
        query: SearchQuery,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>>;
    fn search_episodes(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Episode>>;
    fn search_users(&self, query: SearchQuery, from: Option<Cursor>) -> Answer<Page<Person>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SearchQuery {
    pub words: Arc<str>,
    /// The words are not to be corrected. Comes from a [`Correction`], for who
    /// insists.
    pub exact: Option<Exact>,
}

impl SearchQuery {
    /// The service may correct the words.
    pub fn new(words: impl Into<Arc<str>>) -> Self {
        Self {
            words: words.into(),
            exact: None,
        }
    }
}

/// What the service wants to hear when its correction is turned down. Means
/// something only to the backend it came from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Exact(Arc<str>);

impl Exact {
    pub fn new(word: impl Into<Arc<str>>) -> Self {
        Self(word.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotSearch {
    pub words: Arc<str>,
    /// Missing for most, and for marks this client does not know.
    pub mark: Option<HotMark>,
}

/// Why the service points a search out.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HotMark {
    Hot,
    New,
    Recommended,
    /// More than hot.
    Blazing,
    Rising,
    /// Somebody paid for the place.
    Advert,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestions {
    pub words: Vec<Suggestion>,
    /// To be opened without searching first.
    pub direct: Vec<BestMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub words: Arc<str>,
    /// The bytes of `words` that match what was typed.
    #[serde(default)]
    pub hits: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOverview {
    /// When these are the results for other words than the ones asked with.
    pub corrected: Option<Correction>,
    pub best: Option<BestMatch>,
    pub songs: Excerpt<Song>,
    pub playlists: Excerpt<PlaylistSummary>,
    pub albums: Excerpt<AlbumSummary>,
    pub artists: Excerpt<ArtistSummary>,
    pub podcasts: Excerpt<PodcastSummary>,
    pub episodes: Excerpt<Episode>,
    pub users: Excerpt<Person>,
    /// Which of them to show, and in which order: what the words are most likely
    /// meant for comes first. Each kind of which there is something is in it once.
    #[serde(default)]
    pub order: Vec<SearchKind>,
}

/// What a search can find.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SearchKind {
    Songs,
    Playlists,
    Albums,
    Artists,
    Podcasts,
    Episodes,
    Users,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Correction {
    /// What was searched for instead.
    pub words: Arc<str>,
    /// Searches for the words as they were typed.
    pub original: SearchQuery,
}

/// The first few of a list that is asked for separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
}

/// Something the words name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BestMatch {
    Artist(ArtistSummary),
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
    Podcast(PodcastSummary),
}

/// A song found by its words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricMatch {
    pub song: Song,
    pub line: Arc<str>,
}
