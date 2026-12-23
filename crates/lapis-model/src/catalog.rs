use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, ArtistId, Cursor, FileId, LastRank, Lyrics, Page, PlaylistId, SongId, UserRef,
};

/// What the service has, looked up by its number.
pub trait Catalog: Send + Sync + 'static {
    fn playlist(&self, id: PlaylistId) -> Answer<Playlist>;

    /// Any number of songs, in the order asked for. Ones the catalogue no
    /// longer has are left out.
    fn songs(&self, ids: Vec<SongId>) -> Answer<Vec<Song>>;

    fn album(&self, id: AlbumId) -> Answer<Album>;

    fn artist(&self, id: ArtistId) -> Answer<Artist>;

    /// All songs of an artist, in the service's order. It offers no other:
    /// sorting takes the whole list.
    fn artist_songs(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<Song>>;

    fn artist_albums(&self, id: ArtistId, from: Option<Cursor>) -> Answer<Page<AlbumSummary>>;

    fn lyrics(&self, song: SongId) -> Answer<Lyrics>;

    /// The lines with their times, exactly as the service has them, for a file
    /// beside a downloaded song. `None` without lyrics.
    fn lyric_text(&self, song: SongId) -> Answer<Option<Arc<str>>>;

    /// Which songs these files are, by what they say about themselves. The
    /// answer has a place for every file, in the same order.
    fn identify(&self, files: Vec<FileTags>) -> Answer<Vec<Option<Song>>>;
}

/// Where a picture comes from. The address is the original; whoever loads it
/// asks for the size it needs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Artwork {
    /// Drawn as a placeholder, coloured by what it belongs to.
    #[default]
    None,
    Remote(Arc<str>),
    /// Inside a file of the user's own, or beside it.
    File(FileId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistRef {
    /// Missing for a name the catalogue does not know.
    pub id: Option<ArtistId>,
    pub name: Arc<str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumRef {
    /// Missing when a song has no album in the catalogue.
    pub id: Option<AlbumId>,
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
    /// Which disc of the album it is on, and where on it. Zero when the service
    /// does not tell.
    #[serde(default)]
    pub disc: u32,
    #[serde(default)]
    pub number: u32,
    pub released_at: Option<i64>,
    /// The user keeps a file of it in the cloud drive.
    #[serde(default)]
    pub in_cloud: bool,
    /// How loud the recording is as a whole, in hundredths of a LUFS. Known for
    /// most songs of the catalogue.
    #[serde(default)]
    pub loudness: Option<i16>,
    pub access: Access,
}

/// What the current account may do with a song. It changes with the account, so
/// it is not kept across a sign-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Access {
    pub play: Playability,
    /// This song cannot be had, but the same recording under another number. It
    /// counts as playable then.
    #[serde(default)]
    pub stand_in: Option<SongId>,
    /// The row is greyed out. Not the same as being blocked: a song that has to
    /// be bought is blocked and still drawn like the others.
    pub greyed: bool,
    pub tag: Option<Tag>,
    /// Only this service has it.
    #[serde(default)]
    pub exclusive: bool,
    /// The best quality the catalogue has, regardless of the account.
    pub best: Option<Quality>,
    /// The best one this account can hear, and the best one it can have as a
    /// file. `None` if that is none, or if the service does not tell.
    #[serde(default)]
    pub hears: Option<Quality>,
    #[serde(default)]
    pub keeps: Option<Quality>,
}

impl Song {
    /// Only the user's cloud drive has it: the service found nothing like it in
    /// the catalogue. Its lyrics come from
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

    /// With the same recording to play in its place, if the song cannot be had.
    /// What only has to be paid for is not replaced.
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
    /// Its album is on sale already, the song is still to come out.
    Unreleased,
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

impl Quality {
    /// The level of a file of this many bits per second, going by where the
    /// service's own client draws the lines. `None` when nobody measured it.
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
    /// Missing in lists that do not tell.
    pub song_count: Option<u32>,
    /// When songs were last added or taken out. Missing in lists that do not
    /// tell.
    pub songs_changed_at: Option<i64>,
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
    pub subscriber_count: u64,
    pub share_count: u64,
    pub comment_count: u64,
    /// Every entry in order, whether or not its song is known yet: the length
    /// of the list is final from the start, and rows fill in as
    /// [`Catalog::songs`] answers.
    pub entries: Arc<[TrackEntry]>,
    /// The ones that are known already, in order. The service sends none along.
    #[serde(default)]
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEntry {
    pub song: SongId,
    pub added_at: Option<i64>,
    /// Only charts have it.
    #[serde(default)]
    pub last_rank: LastRank,
}

/// An album as lists of albums show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumSummary {
    pub id: AlbumId,
    pub title: Arc<str>,
    pub artwork: Artwork,
    pub artists: Arc<[ArtistRef]>,
    /// This and the date are missing in lists that do not tell.
    pub kind: Option<AlbumKind>,
    pub released_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AlbumKind {
    Album,
    Ep,
    Single,
    /// One this client does not know, as the service words it.
    Other(Arc<str>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Album {
    pub summary: AlbumSummary,
    pub description: Option<Arc<str>>,
    /// The label.
    pub company: Option<Arc<str>>,
    /// All of them, disc by disc.
    pub songs: Vec<Song>,
    /// How many of its songs are still to come out.
    #[serde(default)]
    pub unreleased: u32,
    /// The account paid for it. Missing for albums that are not sold by
    /// themselves, and when the service does not tell.
    #[serde(default)]
    pub bought: Option<bool>,
    /// Asked for separately; missing when that failed. The album can be shown
    /// without.
    pub stats: Option<AlbumStats>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlbumStats {
    /// The account has it in its collection.
    pub saved: bool,
    pub save_count: u64,
    pub share_count: u64,
    pub comment_count: u64,
}

/// An artist as lists of artists show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtistSummary {
    pub id: ArtistId,
    pub name: Arc<str>,
    /// Shown after the name: a translation, or else an alias.
    pub subtitle: Option<Arc<str>>,
    /// Square.
    pub artwork: Artwork,
    pub album_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artist {
    pub summary: ArtistSummary,
    /// A wide picture, for the top of the page.
    pub photo: Artwork,
    pub aliases: Arc<[Arc<str>]>,
    pub introduction: Option<Arc<str>>,
    pub song_count: u32,
    /// By the account.
    pub followed: bool,
    /// The ones played most.
    pub top_songs: Vec<Song>,
}

/// What a file says about its song. Text that is missing is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileTags {
    pub title: Arc<str>,
    /// The first one only.
    pub artist: Arc<str>,
    pub album: Arc<str>,
    pub duration: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bit_rate_tells_the_quality() {
        for (kbps, quality) in [
            (0, None),
            (128, Some(Quality::Standard)),
            (194, Some(Quality::Higher)),
            (325, Some(Quality::ExHigh)),
            (900, Some(Quality::Lossless)),
            (1411, Some(Quality::Lossless)),
            (4600, Some(Quality::HiRes)),
        ] {
            assert_eq!(Quality::of_rate(kbps * 1000), quality, "{kbps}");
        }
    }
}
