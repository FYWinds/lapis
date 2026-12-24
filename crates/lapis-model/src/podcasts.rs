use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    Answer, Artwork, Cursor, EpisodeId, Page, PodcastCategoryId, PodcastId, Song, UserRef,
};

pub trait Podcasts: Send + Sync + 'static {
    /// The podcasts the account subscribed to.
    fn my_podcasts(&self) -> Answer<Vec<PodcastSummary>>;

    fn podcast(&self, id: PodcastId) -> Answer<Podcast>;

    fn podcast_episodes(
        &self,
        podcast: PodcastId,
        order: EpisodeOrder,
        from: Option<Cursor>,
    ) -> Answer<Page<Episode>>;

    fn set_podcast_subscribed(&self, id: PodcastId, subscribed: bool) -> Answer<()>;

    /// New episodes of the subscribed podcasts, latest first.
    fn podcast_updates(&self, from: Option<Cursor>) -> Answer<Page<Episode>>;

    /// Charts in ranking order: recommended podcasts, and today's most played
    /// episodes.
    fn top_podcasts(&self) -> Answer<Vec<PodcastSummary>>;
    fn top_episodes(&self) -> Answer<Vec<Episode>>;

    /// Searches the episodes of a podcast.
    fn find_episodes(&self, podcast: PodcastId, words: Arc<str>) -> Answer<Vec<Episode>>;

    /// Includes the songs played in the episode.
    fn episode(&self, id: EpisodeId) -> Answer<Episode>;

    /// Whether the account may play the episode. Only relevant for episodes with
    /// a [`mark`](Episode::mark).
    fn can_play_episode(&self, id: EpisodeId) -> Answer<bool>;

    /// The current state is available from
    /// [`Social::reactions`](crate::Social::reactions).
    fn set_episode_liked(&self, id: EpisodeId, liked: bool) -> Answer<()>;

    /// Returns any number of episodes in the requested order. Episodes that no
    /// longer exist are omitted.
    fn episodes(&self, ids: Vec<EpisodeId>) -> Answer<Vec<Episode>>;

    fn podcast_categories(&self) -> Answer<Vec<PodcastCategory>>;

    /// `part` is a subcategory of `category`; `None` includes all of them.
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

/// A podcast as shown in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PodcastSummary {
    pub id: PodcastId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub description: Option<Arc<str>>,
    pub category: Option<Arc<str>>,
    pub episode_count: u32,
    pub subscriber_count: u64,
    /// When the latest episode was published.
    pub updated_at: Option<i64>,
    pub fee: PodcastFee,
}

/// How a podcast is paid for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PodcastFee {
    #[default]
    Free,
    /// Episodes are sold individually.
    PerEpisode,
    /// The podcast is sold as a whole.
    Whole,
    /// Included in a membership.
    Members,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Podcast {
    pub summary: PodcastSummary,
    pub host: Option<UserRef>,
    /// Whether the account subscribed to it.
    pub subscribed: bool,
    /// Whether the account bought it.
    pub bought: bool,
    /// The podcast has ended and will get no new episodes.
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
    /// The episode number within the podcast, starting at one.
    pub number: Option<u32>,
    pub published_at: Option<i64>,
    pub duration: Duration,
    pub description: Option<Arc<str>>,
    /// The songs played in it, if the service provides them.
    #[serde(default)]
    pub songs: Vec<Song>,
}

/// The payment badge of an episode. A row shows at most one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EpisodeMark {
    Paid,
    Bought,
    LimitedFree,
    /// Included in a membership.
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
