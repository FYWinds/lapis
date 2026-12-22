use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, DislikeReason, Episode, PlaylistId,
    PlaylistSummary, Song, SongId,
};

/// What the service suggests.
pub trait Discovery: Send + Sync + 'static {
    /// Today's songs.
    fn daily_songs(&self) -> Answer<Vec<DailySong>>;

    /// One section of the home page; `None` when the service has none for this
    /// account. Each is asked for by itself, so each can fail and be asked for
    /// again by itself; a backend gets several with one request where it can.
    ///
    /// Asking for the same one again brings another batch, if there is one.
    /// What is in a section and unknown to this client is left out.
    fn home_section(&self, kind: HomeKind) -> Answer<Option<HomeSection>>;

    /// Charts that are web pages and not lists of songs are left out.
    fn charts(&self) -> Answer<Vec<ChartGroup>>;

    fn similar_songs(&self, song: SongId) -> Answer<Vec<Song>>;

    fn similar_artists(&self, artist: ArtistId) -> Answer<Vec<ArtistSummary>>;

    /// What a dislike of one of today's songs can be about; the user picks one.
    fn daily_dislike_reasons(&self, song: SongId) -> Answer<Vec<DislikeReason>>;

    /// Answers with the song that takes its place, if there is one.
    /// [`Playback::undo_dislike`](crate::Playback::undo_dislike) takes it back.
    /// `alg` is from the [`DailySong`].
    fn dislike_daily(
        &self,
        song: SongId,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Answer<Option<DailySong>>;

    /// Some playlists with this tag, one of
    /// [`Library::playlist_tags`](crate::Library::playlist_tags).
    fn tagged_playlists(&self, tag: Arc<str>) -> Answer<Vec<PlaylistSummary>>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailySong {
    pub song: Song,
    /// Why it was chosen, to be shown as it is.
    pub reason: Option<Arc<str>>,
    /// The service's name for why it was chosen. It wants it back when the song
    /// is disliked.
    pub alg: Option<Arc<str>>,
}

/// The sections all kinds of home pages are put together from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HomeKind {
    /// A few things for this time of the day: [`HomeContent::Features`].
    Today,
    Playlists,
    /// Songs like one the account often plays.
    SimilarSongs,
    /// Songs of one style.
    StyleSongs,
    MemberSongs,
    /// [`HomeContent::Releases`].
    NewReleases,
    /// Episodes about music, with the songs in them.
    MusicEpisodes,
    /// Episodes the account might like, of all kinds of podcasts.
    EpisodePicks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HomeSection {
    /// In the service's words: which song the others are like, which style it
    /// is.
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

/// A playlist where there is room for its picture and name only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistCard {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub play_count: u64,
}

/// One thing put in front, with words that say why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feature {
    pub target: FeatureTarget,
    pub title: Arc<str>,
    pub subtitle: Option<Arc<str>>,
    pub reason: Option<Arc<str>>,
    pub artwork: Artwork,
    /// The ones to show with it, not all there are.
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

/// A chart is a playlist, and is opened as one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chart {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    /// How often it changes, in words.
    pub schedule: Arc<str>,
    /// Its first places. Only the main charts come with them.
    #[serde(default)]
    pub top: Vec<ChartEntry>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LastRank {
    At(u32),
    /// It was not on the chart.
    New,
    /// The chart does not tell.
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
