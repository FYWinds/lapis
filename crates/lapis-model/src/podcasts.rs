use std::{sync::Arc, time::Duration};

use crate::{
    Answer, Artwork, Cursor, EpisodeId, Page, PodcastCategoryId, PodcastId, Song, UserRef,
};

pub trait Podcasts: Send + Sync + 'static {
    /// The ones the account subscribed to.
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>>;

    fn podcast(&self, id: PodcastId) -> Answer<Podcast>;

    /// The episodes of a podcast that have to do with the words.
    fn find_episodes(&self, podcast: PodcastId, words: Arc<str>) -> Answer<Vec<Episode>>;

    fn episode(&self, id: EpisodeId) -> Answer<Episode>;

    /// Any number of episodes, in the order asked for. Ones that are gone are
    /// left out.
    fn episodes(&self, ids: Vec<EpisodeId>) -> Answer<Vec<Episode>>;

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>>;

    /// `part` is one of the category's own parts; without it, all of them.
    fn podcasts_in(
        &self,
        category: PodcastCategoryId,
        part: Option<PodcastCategoryId>,
        from: Option<Cursor>,
    ) -> Answer<Page<PodcastSummary>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodcastRef {
    pub id: PodcastId,
    pub title: Arc<str>,
}

/// A podcast as lists of podcasts show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodcastSummary {
    pub id: PodcastId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub description: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Podcast {
    pub summary: PodcastSummary,
    pub host: Option<UserRef>,
    /// By the account.
    pub subscribed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Episode {
    pub id: EpisodeId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub podcast: PodcastRef,
    pub host: Option<UserRef>,
    /// Which one of the podcast it is, counted from one.
    pub number: Option<u32>,
    pub published_at: i64,
    pub duration: Duration,
    pub description: Option<Arc<str>>,
    /// The songs heard in it, where the service tells.
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodcastCategory {
    pub id: PodcastCategoryId,
    pub name: Arc<str>,
    pub parts: Vec<PodcastSubcategory>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodcastSubcategory {
    pub id: PodcastCategoryId,
    pub name: Arc<str>,
}
