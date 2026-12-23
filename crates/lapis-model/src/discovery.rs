use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, Episode, PlaylistId, PlaylistSummary,
    Song, SongId,
};

/// Recommendations and charts from the service.
pub trait Discovery: Send + Sync + 'static {
    /// Today's recommended songs.
    fn daily_songs(&self) -> Answer<Vec<DailySong>>;

    /// Loads one section of the home page; `None` if the service has none for
    /// this account. Sections are requested individually so that each can fail
    /// and be retried on its own; a backend combines several into one request
    /// where possible.
    ///
    /// Requesting the same section again returns another batch, if available.
    /// Items this client does not support are omitted.
    fn home_section(&self, kind: HomeKind) -> Answer<Option<HomeSection>>;

    /// Charts that are web pages rather than song lists are omitted.
    fn charts(&self) -> Answer<Vec<ChartGroup>>;

    fn similar_songs(&self, song: SongId) -> Answer<Vec<Song>>;

    fn similar_artists(&self, artist: ArtistId) -> Answer<Vec<ArtistSummary>>;

    /// A selection of playlists with this tag, which must be one of
    /// [`Library::playlist_tags`](crate::Library::playlist_tags).
    fn tagged_playlists(&self, tag: Arc<str>) -> Answer<Vec<PlaylistSummary>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailySong {
    pub song: Song,
    /// The reason for the recommendation, shown as is.
    pub reason: Option<Arc<str>>,
    /// The service's identifier for the reason. It must be sent back when the
    /// user dislikes the song.
    pub alg: Option<Arc<str>>,
}

/// The sections used to build the home page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HomeKind {
    /// A few items for the current time of day: [`HomeContent::Features`].
    Today,
    Playlists,
    /// Songs similar to one the account often plays.
    SimilarSongs,
    /// Songs in one style.
    StyleSongs,
    MemberSongs,
    /// [`HomeContent::Releases`].
    NewReleases,
    /// Episodes about music, including the songs played in them.
    MusicEpisodes,
    /// Recommended episodes from all types of podcasts.
    EpisodePicks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSection {
    /// The service's own title. It names the style, or the song the others are
    /// similar to.
    pub title: Arc<str>,
    pub content: HomeContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HomeContent {
    Features(Vec<Feature>),
    Playlists(Vec<PlaylistCard>),
    Songs(Vec<Song>),
    Releases {
        songs: Vec<Song>,
        albums: Vec<AlbumSummary>,
    },
    Episodes(Vec<Episode>),
}

/// A playlist shown with only its cover and title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistCard {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub play_count: u64,
}

/// A featured item with a short text explaining why it is recommended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feature {
    pub target: FeatureTarget,
    pub title: Arc<str>,
    pub subtitle: Option<Arc<str>>,
    pub reason: Option<Arc<str>>,
    pub artwork: Artwork,
    /// A few songs to show with the item, not the complete list.
    #[serde(default)]
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FeatureTarget {
    Daily,
    Roam,
    Playlist(PlaylistId),
    Chart(PlaylistId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartGroup {
    pub name: Arc<str>,
    pub charts: Vec<Chart>,
}

/// A chart is a playlist and opens as one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chart {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    /// The update schedule, as text.
    pub schedule: Arc<str>,
    /// The top entries. Only included for the main charts.
    #[serde(default)]
    pub top: Vec<ChartEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LastRank {
    At(u32),
    /// Was not on the chart before.
    New,
    /// The chart does not provide this.
    #[default]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChartEntry {
    pub song: SongId,
    pub title: Arc<str>,
    pub artists: Arc<str>,
    pub artwork: Artwork,
    pub rank: u32,
    #[serde(default)]
    pub last_rank: LastRank,
}
