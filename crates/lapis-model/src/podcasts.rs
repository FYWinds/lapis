use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    Answer, Artwork, Cursor, EpisodeId, Page, PodcastCategoryId, PodcastId, Song, UserRef,
};

pub trait Podcasts: Send + Sync + 'static {
    /// The ones the account subscribed to.
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>>;

    fn podcast(&self, id: PodcastId) -> Answer<Podcast>;

    fn podcast_episodes(
        &self,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<Cursor>,
    ) -> Answer<Page<Episode>>;

    fn set_podcast_subscribed(&self, id: PodcastId, subscribed: bool) -> Answer<()>;

    /// Episodes of the podcasts the account subscribed to, the latest first.
    fn podcast_updates(&self, from: Option<Cursor>) -> Answer<Page<Episode>>;

    /// Charts, the first place first: podcasts everybody should hear, and the
    /// episodes heard most today.
    fn top_podcasts(&self) -> Answer<Vec<PodcastSummary>>;
    fn top_episodes(&self) -> Answer<Vec<Episode>>;

    /// The episodes of a podcast that have to do with the words.
    fn find_episodes(&self, podcast: PodcastId, words: Arc<str>) -> Answer<Vec<Episode>>;

    /// With the songs heard in it.
    fn episode(&self, id: EpisodeId) -> Answer<Episode>;

    /// Whether the account may hear it. Only a question for episodes with a
    /// [`mark`](Episode::mark).
    fn can_play_episode(&self, id: EpisodeId) -> Answer<bool>;

    /// Whether it is liked now is in
    /// [`Social::reactions`](crate::Social::reactions).
    fn set_episode_liked(&self, id: EpisodeId, liked: bool) -> Answer<()>;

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum EpisodeOrder {
    #[default]
    Latest,
    Earliest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastRef {
    pub id: PodcastId,
    pub title: Arc<str>,
    #[serde(default)]
    pub artwork: Artwork,
}

/// A podcast as lists of podcasts show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastSummary {
    pub id: PodcastId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub description: Option<Arc<str>>,
    pub category: Option<Arc<str>>,
    pub episode_count: u32,
    pub subscriber_count: u64,
    /// When the latest episode came out.
    pub updated_at: Option<i64>,
    pub fee: PodcastFee,
}

/// What has to be paid for to hear all of a podcast.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PodcastFee {
    #[default]
    Free,
    /// Each episode is sold by itself.
    PerEpisode,
    /// The podcast is sold as a whole.
    Whole,
    /// Comes with a membership.
    Members,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Podcast {
    pub summary: PodcastSummary,
    pub host: Option<UserRef>,
    /// By the account.
    pub subscribed: bool,
    /// The account paid for it.
    pub bought: bool,
    /// There will be no more episodes.
    #[serde(default)]
    pub finished: bool,
    pub comment_count: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Episode {
    pub id: EpisodeId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub podcast: PodcastRef,
    pub host: Option<UserRef>,
    pub play_count: u64,
    pub mark: Option<EpisodeMark>,
    /// Which one of the podcast it is, counted from one.
    pub number: Option<u32>,
    pub published_at: Option<i64>,
    pub duration: Duration,
    pub description: Option<Arc<str>>,
    /// The songs heard in it, where the service tells.
    #[serde(default)]
    pub songs: Vec<Song>,
}

/// The one mark a row shows about payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EpisodeMark {
    Paid,
    Bought,
    LimitedFree,
    /// Comes with a membership.
    Members,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastCategory {
    pub id: PodcastCategoryId,
    pub name: Arc<str>,
    pub parts: Vec<PodcastSubcategory>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastSubcategory {
    pub id: PodcastCategoryId,
    pub name: Arc<str>,
}
