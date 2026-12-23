use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    AlbumSummary, Answer, ArtistSummary, Cursor, Episode, Page, Person, PlaylistSummary,
    PodcastSummary, Song,
};

pub trait Search: Send + Sync + 'static {
    /// Trending searches, most popular first.
    fn hot_searches(&self) -> Answer<Vec<HotSearch>>;

    /// Completions for the text typed so far.
    fn suggestions(&self, typed: Arc<str>) -> Answer<Suggestions>;

    /// The first few results of every kind.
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
    /// Disables correction of the search words. Taken from a [`Correction`] when
    /// the user insists on the original words.
    pub exact: Option<Exact>,
}

impl SearchQuery {
    /// A query that the service may correct.
    pub fn new(words: impl Into<Arc<str>>) -> Self {
        Self {
            words: words.into(),
            exact: None,
        }
    }
}

/// The value to send to the service when the user rejects its correction. Only
/// valid for the backend it came from.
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
    /// `None` for most entries, and for marks this client does not know.
    pub mark: Option<HotMark>,
}

/// Why the service highlights a search.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HotMark {
    Hot,
    New,
    Recommended,
    /// Even more popular than `Hot`.
    Blazing,
    Rising,
    /// A paid placement.
    Advert,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestions {
    pub words: Vec<Suggestion>,
    /// Items that can be opened directly, without searching first.
    pub direct: Vec<BestMatch>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Suggestion {
    pub words: Arc<str>,
    /// The byte ranges in `words` that match the typed text.
    #[serde(default)]
    pub hits: Vec<Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchOverview {
    /// Set if the service corrected the words and these are the results for the
    /// corrected ones.
    pub corrected: Option<Correction>,
    pub best: Option<BestMatch>,
    pub songs: Excerpt<Song>,
    pub playlists: Excerpt<PlaylistSummary>,
    pub albums: Excerpt<AlbumSummary>,
    pub artists: Excerpt<ArtistSummary>,
    pub podcasts: Excerpt<PodcastSummary>,
    pub episodes: Excerpt<Episode>,
    pub users: Excerpt<Person>,
    /// The kinds to show, most relevant first. Every kind that has results is
    /// listed exactly once.
    #[serde(default)]
    pub order: Vec<SearchKind>,
}

/// The kinds of search results.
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
    /// The words that were actually searched for.
    pub words: Arc<str>,
    /// A query for the words exactly as typed.
    pub original: SearchQuery,
}

/// The first few items of a list that has its own request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
}

/// An item whose name matches the search words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BestMatch {
    Artist(ArtistSummary),
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
    Podcast(PodcastSummary),
}

/// A song found by its lyrics.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricMatch {
    pub song: Song,
    pub line: Arc<str>,
}
