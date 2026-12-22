//! Podcasts and their episodes.

use std::sync::Arc;

use lapis_model::{
    Answer, Cursor, Episode, EpisodeId, Page, Podcast, PodcastCategory, PodcastCategoryId,
    PodcastId, PodcastSummary, Podcasts,
};

use crate::{Api, unfinished::unfinished};

impl Podcasts for Api {
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>> {
        unfinished("my_podcasts")
    }

    fn podcast(&self, _id: PodcastId) -> Answer<Podcast> {
        unfinished("podcast")
    }

    fn find_episodes(&self, _podcast: PodcastId, _words: Arc<str>) -> Answer<Vec<Episode>> {
        unfinished("find_episodes")
    }

    fn episode(&self, _id: EpisodeId) -> Answer<Episode> {
        unfinished("episode")
    }

    fn episodes(&self, _ids: Vec<EpisodeId>) -> Answer<Vec<Episode>> {
        unfinished("episodes")
    }

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>> {
        unfinished("podcast_categories")
    }

    fn podcasts_in(
        &self,
        _category: PodcastCategoryId,
        _part: Option<PodcastCategoryId>,
        _from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>> {
        unfinished("podcasts_in")
    }
}
