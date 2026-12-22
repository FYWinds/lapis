use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{AlbumId, ArtistId, PlaylistId, SongId, UserRef};

/// Where a picture comes from. The address is the original; whoever loads it
/// asks for the size it needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Artwork {
    /// Drawn as a placeholder, coloured by what it belongs to.
    #[default]
    None,
    Remote(Arc<str>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    pub id: ArtistId,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    pub id: AlbumId,
    pub name: Arc<str>,
    pub artwork: Artwork,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub id: SongId,
    pub title: Arc<str>,
    /// Shown dimmed after the title: a translation, or else an alias.
    pub subtitle: Option<Arc<str>>,
    pub artists: Arc<[ArtistRef]>,
    pub album: AlbumRef,
    pub duration: Duration,
    /// The user keeps a file of it in the cloud drive.
    pub in_cloud: bool,
    pub access: Access,
}

/// What the current account may do with a song. It changes with the account, so
/// it is not kept across a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    pub play: Playability,
    /// The row is greyed out. Not the same as being blocked: a song that has to
    /// be bought is blocked and still drawn like the others.
    pub greyed: bool,
    pub tag: Option<Tag>,
    /// The best quality the catalogue has, regardless of the account.
    pub best: Option<Quality>,
}

impl Access {
    pub const FREE: Self = Self {
        play: Playability::Playable,
        greyed: false,
        tag: None,
        best: None,
    };
}

/// Decided before a song enters the queue. A song judged playable can still
/// fail when its address is asked for.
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
    /// Bought songs that may only be played from a downloaded file.
    DownloadOnly,
    /// A kind of right this client does not know.
    Unsupported,
    Unknown,
}

/// The one mark a row shows about payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tag {
    Vip,
    /// Only an excerpt plays for this account.
    Trial,
    LimitedFree,
    /// Sold with its album.
    Paid,
}

/// Quality levels from low to high.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlaylistKind {
    /// "Songs I like", one per account.
    Liked,
    Own,
    Subscribed,
    /// Anybody's, seen without having subscribed to it.
    Other,
}

/// A playlist as lists of playlists show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaylistSummary {
    pub id: PlaylistId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    /// Missing for playlists the service made.
    pub owner: Option<UserRef>,
    pub kind: PlaylistKind,
    pub private: bool,
    pub song_count: u32,
    pub play_count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playlist {
    pub summary: PlaylistSummary,
    pub description: Option<Arc<str>>,
    pub tags: Arc<[Arc<str>]>,
    /// Milliseconds since the epoch, like every point in time in this crate.
    pub created_at: i64,
    pub updated_at: i64,
    /// Every entry in order, whether or not its song is known yet: the length
    /// of the list is final from the start, and rows fill in as
    /// [`Backend::songs`](crate::Backend::songs) answers.
    pub entries: Arc<[TrackEntry]>,
    /// The songs that came along with the playlist: some of its first ones.
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEntry {
    pub song: SongId,
    pub added_at: Option<i64>,
}
