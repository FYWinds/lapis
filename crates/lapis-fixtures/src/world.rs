//! What the made-up account collected and whom it follows.

use std::collections::HashSet;

use lapis_model::{
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Cursor, Page, PodcastId, UserId,
};

use super::albums::{self, Kept};

#[derive(Clone, Default)]
pub struct World {
    pub albums: Kept<AlbumId>,
    pub artists: Kept<ArtistId>,
    pub podcasts: Kept<PodcastId>,
    pub people: Kept<UserId>,
    /// Something came out since one last looked.
    pub news: bool,
    failed: HashSet<String>,
}

impl World {
    /// Whether this question is one that fails the first time.
    pub fn fails(&mut self, words: &str, from: Option<&Cursor>) -> bool {
        words == "断线" && from.is_some_and(|from| self.failed.insert(from.as_str().to_owned()))
    }

    pub fn saved_albums(&self, from: Option<&Cursor>) -> Page<AlbumSummary> {
        let all = self.albums.all().into_iter().map(albums::summary);
        // Lists of albums do not tell the kind.
        let all = all.map(|album| AlbumSummary {
            kind: None,
            ..album
        });
        albums::paged(all.collect(), from, 25)
    }

    pub fn followed_artists(&self, from: Option<&Cursor>) -> Page<ArtistSummary> {
        let all = self.artists.all().into_iter().map(|id| {
            let mut artist = albums::artist_summary(id);
            if !self.news && matches!(id.0, 2 | 5) {
                artist.album_count -= 1;
            }
            artist
        });
        albums::paged(all.collect(), from, 6)
    }
}
