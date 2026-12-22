//! What the made-up account collected and whom it follows.

use std::collections::HashSet;

use lapis_model::{
    AlbumId, AlbumSummary, ArtistId, ArtistSummary, Cursor, Episode, Page, PodcastId,
    PodcastSummary, UserId,
};

use super::albums::{self, Kept};
use super::waves;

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

    pub fn my_podcasts(&self) -> Vec<PodcastSummary> {
        let mut all = self.podcasts.all();
        // The latest ones subscribed to come first.
        all.sort_by_key(|id| id.0 * 7 % 11);
        let news = |id: PodcastId| {
            let mut podcast = waves::podcast(id.0);
            if self.news && matches!(id.0, 1 | 3) {
                podcast.episode_count += 2;
                podcast.updated_at = podcast.updated_at.map(|at| at + 60_000);
            }
            podcast
        };
        all.into_iter().map(news).collect()
    }

    pub fn podcast_updates(&self) -> Page<Episode> {
        albums::paged(waves::updates(&self.podcasts), None, 20)
    }
}
