use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};

use crate::{
    AlbumSummary, Answer, ArtistSummary, Cursor, Episode, Page, Person, PlaylistSummary,
    PodcastSummary, Song,
};

pub trait Search: Send + Sync + 'static {
    /// What everybody searches for, the most wanted first.
    fn hot_searches(&self) -> Answer<Vec<Arc<str>>>;

    /// Words to go on with after what was typed so far.
    fn suggestions(&self, typed: Arc<str>) -> Answer<Vec<Suggestion>>;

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

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SearchQuery {
    pub words: Arc<str>,
    /// Not to be corrected. For who insists after having been corrected.
    pub exact: bool,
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
    /// The words these are the results for, if not the ones asked with.
    pub corrected: Option<Arc<str>>,
    pub best: Option<BestMatch>,
    pub songs: Excerpt<Song>,
    pub playlists: Excerpt<PlaylistSummary>,
    pub albums: Excerpt<AlbumSummary>,
    pub artists: Excerpt<ArtistSummary>,
    pub podcasts: Excerpt<PodcastSummary>,
    pub episodes: Excerpt<Episode>,
    pub users: Excerpt<Person>,
}

/// The first few of a list that is asked for separately.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt<T> {
    pub items: Vec<T>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BestMatch {
    Artist(ArtistSummary),
    Album(AlbumSummary),
    Playlist(PlaylistSummary),
}

/// A song found by its words.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LyricMatch {
    pub song: Song,
    pub line: Arc<str>,
}
