use std::{collections::HashMap, sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, ArtistId, Cursor, FileId, LastRank, Lyrics, Page, PlaylistId, SongId,
    SongWiki, UserRef,
};

/// Looks up catalog items by ID.
pub trait Catalog: Send + Sync + 'static {
    fn playlist(&self, id: PlaylistId) -> Answer<Playlist>;

    /// Returns any number of songs in the requested order. Songs that are no
    /// longer in the catalog are omitted.
    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>>;

    /// Returns where the chorus of each song starts. Songs without this data are
    /// left out.
    fn choruses(&self, ids: Vec<SongId>) -> Answer<HashMap<SongId, Duration>>;

    fn album(&self, id: AlbumId) -> Answer<Album>;

    fn artist(&self, id: ArtistId) -> Answer<Artist>;

    /// All songs of an artist, in the service's order. The service supports no
    /// other order, so sorting requires loading the whole list.
    fn artist_songs(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<Song>>;

    fn artist_albums(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<AlbumSummary>>;

    fn lyrics(&self, song: SongId) -> Answer<Lyrics>;

    /// Empty if the service knows nothing about the song.
    fn song_wiki(&self, song: SongId) -> Answer<SongWiki>;

    /// The raw timed lyrics exactly as the service returns them, to be saved
    /// next to a downloaded song. `None` if the song has no lyrics.
    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>>;

    /// Matches local files to catalog songs by their tags. The result has one
    /// entry per file, in the same order.
    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>>;
}

/// The source of an image. The URL points to the original; the image loader
/// requests the size it needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Artwork {
    /// Shown as a placeholder whose color is derived from the item.
    #[default]
    None,
    Remote(Arc<str>),
    /// Embedded in a local music file, or stored next to it.
    File(FileId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    /// `None` if the artist is not in the catalog.
    pub id: Option<ArtistId>,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    /// `None` if the song has no album in the catalog.
    pub id: Option<AlbumId>,
    pub name: Arc<str>,
    pub artwork: Artwork,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub id: SongId,
    pub title: Arc<str>,
    /// Shown dimmed after the title: the translated title, or an alias if there
    /// is no translation.
    pub subtitle: Option<Arc<str>>,
    pub artists: Arc<[ArtistRef]>,
    pub album: AlbumRef,
    pub duration: Duration,
    /// Disc number and track number on the album. Zero if the service does not
    /// provide them.
    #[serde(default)]
    pub disc: u32,
    #[serde(default)]
    pub number: u32,
    pub released_at: Option<i64>,
    /// The user has a file of this song in the cloud drive.
    #[serde(default)]
    pub in_cloud: bool,
    /// Integrated loudness of the recording in hundredths of a LUFS. Available
    /// for most songs in the catalog.
    #[serde(default)]
    pub loudness: Option<i16>,
    pub access: Access,
}

/// What the current account may do with a song. It depends on the account, so it
/// is discarded when another account signs in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    pub play: Playability,
    /// This song is unavailable, but the same recording is available under this
    /// ID. The song then counts as playable.
    #[serde(default)]
    pub stand_in: Option<SongId>,
    /// The row is grayed out. This differs from being blocked: a song that has
    /// to be bought is blocked but not grayed out.
    pub greyed: bool,
    pub tag: Option<Tag>,
    /// Exclusive to this service.
    #[serde(default)]
    pub exclusive: bool,
    /// The best quality in the catalog, regardless of the account.
    pub best: Option<Quality>,
    /// The best quality this account can stream, and the best it can download.
    /// `None` if it can do neither, or if the service does not say.
    #[serde(default)]
    pub hears: Option<Quality>,
    #[serde(default)]
    pub keeps: Option<Quality>,
}

impl Song {
    /// The song exists only in the user's cloud drive, because the service found
    /// no match in the catalog. Its lyrics come from
    /// [`Cloud::cloud_lyrics`](crate::Cloud::cloud_lyrics).
    pub fn is_only_in_cloud(&self) -> bool {
        self.in_cloud && self.album.id.is_none()
    }
}

impl Access {
    pub const FREE: Self = Self {
        play: Playability::Playable,
        stand_in: None,
        greyed: false,
        tag: None,
        exclusive: false,
        best: None,
        hears: None,
        keeps: None,
    };

    /// Sets a stand-in with the same recording if the song is unavailable. Songs
    /// that only need to be paid for are not replaced.
    #[must_use]
    pub fn or(self, stand_in: Option<SongId>) -> Self {
        match self.play {
            Playability::Blocked(Block::NoCopyright | Block::Region) if stand_in.is_some() => {
                Self {
                    play: Playability::Playable,
                    greyed: false,
                    stand_in,
                    ..self
                }
            }
            _ => self,
        }
    }
}

/// Determined before a song enters the queue. A playable song can still fail
/// when its URL is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Playability {
    Playable,
    Blocked(Block),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    NoCopyright,
    Region,
    Payment,
    /// Purchased songs that can only be played from a downloaded file.
    DownloadOnly,
    /// The album is already on sale, but this song has not been released yet.
    Unreleased,
    /// A type of license this client does not support.
    Unsupported,
    Unknown,
}

/// The payment badge of a song. A row shows at most one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tag {
    Vip,
    /// This account can only play an excerpt.
    Trial,
    LimitedFree,
    /// Sold as part of its album.
    Paid,
}

/// Quality levels from lowest to highest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Standard,
    Higher,
    ExHigh,
    Lossless,
    HiRes,
    Dolby,
    JyEffect,
    JyMaster,
    Sky,
    Vivid,
}

impl Quality {
    /// The quality level for a bit rate in bits per second, using the same
    /// thresholds as the official client. `None` if the bit rate is unknown (0).
    pub fn of_rate(rate: u32) -> Option<Self> {
        Some(match rate {
            0 => return None,
            1..=150_000 => Self::Standard,
            150_001..=300_000 => Self::Higher,
            300_001..=400_000 => Self::ExHigh,
            400_001..1_999_000 => Self::Lossless,
            _ => Self::HiRes,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaylistKind {
    /// "Songs I like". Each account has exactly one.
    Liked,
    Own,
    Subscribed,
    /// Another user's playlist that the account has not subscribed to.
    Other,
}

/// A playlist as shown in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    /// `None` for playlists created by the service.
    pub owner: Option<UserRef>,
    pub kind: PlaylistKind,
    pub private: bool,
    /// `None` in lists that do not include it.
    pub song_count: Option<u32>,
    /// When songs were last added or removed. `None` in lists that do not
    /// include it.
    pub songs_changed_at: Option<i64>,
    pub play_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub summary: PlaylistSummary,
    pub description: Option<Arc<str>>,
    pub tags: Arc<[Arc<str>]>,
    /// Milliseconds since the epoch, like all timestamps in this crate.
    pub created_at: i64,
    pub updated_at: i64,
    pub subscriber_count: u64,
    pub share_count: u64,
    pub comment_count: u64,
    /// Every entry in order, including those whose songs have not been loaded
    /// yet. The length of the list is therefore final from the start, and rows
    /// are filled in as [`Catalog::songs`] returns.
    pub entries: Arc<[TrackEntry]>,
    /// The songs that are already loaded, in order. The service does not include
    /// any in its response.
    #[serde(default)]
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEntry {
    pub song: SongId,
    pub added_at: Option<i64>,
    /// Only set for charts.
    #[serde(default)]
    pub last_rank: LastRank,
}

/// An album as shown in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub artists: Arc<[ArtistRef]>,
    /// `kind` and `released_at` are `None` in lists that do not include them.
    pub kind: Option<AlbumKind>,
    pub released_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlbumKind {
    Album,
    Ep,
    Single,
    /// A type this client does not know, as worded by the service.
    Other(Arc<str>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub summary: AlbumSummary,
    pub description: Option<Arc<str>>,
    /// The record label.
    pub company: Option<Arc<str>>,
    /// All songs, ordered by disc.
    pub songs: Vec<Song>,
    /// The number of songs that have not been released yet.
    #[serde(default)]
    pub unreleased: u32,
    /// Whether the account bought the album. `None` for albums that are not sold
    /// individually, or if the service does not say.
    #[serde(default)]
    pub bought: Option<bool>,
    /// Loaded with a separate request; `None` if that failed. The album can be
    /// shown without it.
    pub stats: Option<AlbumStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumStats {
    /// Whether the album is in the account's collection.
    pub saved: bool,
    pub save_count: u64,
    pub share_count: u64,
    pub comment_count: u64,
}

/// An artist as shown in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: ArtistId,
    pub name: Arc<str>,
    /// Shown after the name: the translated name, or an alias if there is no
    /// translation.
    pub subtitle: Option<Arc<str>>,
    /// Square.
    pub artwork: Artwork,
    pub album_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub summary: ArtistSummary,
    /// A wide image for the top of the page.
    pub photo: Artwork,
    pub aliases: Arc<[Arc<str>]>,
    pub introduction: Option<Arc<str>>,
    pub song_count: u32,
    /// Whether the account follows the artist.
    pub followed: bool,
    /// The artist's most played songs.
    pub top_songs: Vec<Song>,
}

/// The tags read from a music file. Missing text is an empty string.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTags {
    pub title: Arc<str>,
    /// Only the first artist.
    pub artist: Arc<str>,
    pub album: Arc<str>,
    pub duration: Duration,
}
