//! Finding things by words.

use std::sync::Arc;

use lapis_model::{
    AlbumSummary, Answer, ArtistSummary, Cursor, Episode, LyricMatch, Page, Person,
    PlaylistSummary, PodcastSummary, Search, SearchOverview, SearchQuery, Song, Suggestion,
};

use crate::{Api, unfinished::unfinished};

impl Search for Api {
    fn hot_searches(&self) -> Answer<Vec<Arc<str>>> {
        unfinished("hot_searches")
    }

    fn suggestions(&self, _typed: Arc<str>) -> Answer<Vec<Suggestion>> {
        unfinished("suggestions")
    }

    fn search(&self, _query: SearchQuery) -> Answer<SearchOverview> {
        unfinished("search")
    }

    fn search_songs(&self, _query: SearchQuery, _from: Option<Cursor>) -> Answer<Page<Song>> {
        unfinished("search_songs")
    }

    fn search_lyrics(
        &self,
        _query: SearchQuery,
        _from: Option<Cursor>,
    ) -> Answer<Page<LyricMatch>> {
        unfinished("search_lyrics")
    }

    fn search_playlists(
        &self,
        _query: SearchQuery,
        _from: Option<Cursor>,
    ) -> Answer<Page<PlaylistSummary>> {
        unfinished("search_playlists")
    }

    fn search_albums(
        &self,
        _query: SearchQuery,
        _from: Option<Cursor>,
    ) -> Answer<Page<AlbumSummary>> {
        unfinished("search_albums")
    }

    fn search_artists(
        &self,
        _query: SearchQuery,
        _from: Option<Cursor>,
    ) -> Answer<Page<ArtistSummary>> {
        unfinished("search_artists")
    }

    fn search_podcasts(
        &self,
        _query: SearchQuery,
        _from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        unfinished("search_podcasts")
    }

    fn search_episodes(&self, _query: SearchQuery, _from: Option<Cursor>) -> Answer<Page<Episode>> {
        unfinished("search_episodes")
    }

    fn search_users(&self, _query: SearchQuery, _from: Option<Cursor>) -> Answer<Page<Person>> {
        unfinished("search_users")
    }
}
