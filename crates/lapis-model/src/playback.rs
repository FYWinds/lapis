use std::{ops::Range, pin::Pin, sync::Arc, time::Duration};

use bytes::Bytes;
use futures_core::Stream;
use jiff::civil::Date;
use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, ArtistId, DailySong, EpisodeId, Error, FileId, FolderId, Playability,
    PlaylistId, PodcastId, Quality, RankingSpan, Result, Song, SongId, UserId,
};

/// All backend methods the player needs. Implemented automatically, like
/// [`Backend`](crate::Backend).
pub trait Playback: Sound + Recommendations + Reporting {}

impl<T> Playback for T where T: Sound + Recommendations + Reporting {}

/// Audio addresses and audio data.
pub trait Sound: Send + Sync + 'static {
    fn media(&self, request: MediaRequest) -> Answer<Media>;

    /// Returns the address of a file for downloading. Some tracks can be played
    /// but not downloaded, and there can be a monthly limit; the notice of the
    /// error explains the reason.
    fn download(&self, track: Track, quality: Quality) -> Answer<Download>;

    /// Streams the bytes of a file, beginning at the start of the range. Resolves
    /// once the server has accepted the request. The stream may end early with an
    /// error; the bytes received before it are valid. On [`ErrorKind::Expired`],
    /// request a new address. All other errors are returned only after several
    /// attempts.
    ///
    /// [`ErrorKind::Expired`]: crate::ErrorKind::Expired
    fn audio(&self, request: AudioRequest) -> Answer<AudioStream>;
}

/// Songs recommended one after another, and the user's feedback on them.
pub trait Recommendations: Send + Sync + 'static {
    /// Songs for heartbeat mode, based on one of the liked songs. The result
    /// does not include the seed.
    fn heartbeat(&self, seed: SongId) -> Answer<Picks>;

    /// The next few songs for roaming, both for the first batch and when more
    /// are needed. Songs can repeat.
    ///
    /// `like` takes about three songs, and the result is similar to them. With
    /// an empty list the service picks anything. Passing songs the account
    /// likes keeps the results familiar.
    fn roam(&self, like: Vec<SongId>) -> Answer<Picks>;

    /// Reports that the user skipped a song while roaming.
    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()>;

    /// The reasons the user can choose from when disliking a song.
    fn dislike_reasons(&self, song: SongId, met: MetIn) -> Answer<Vec<DislikeReason>>;

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()>;

    /// Dislikes a [`DailySong`], which `alg` comes from. Returns the replacement
    /// song, if there is one; only [`MetIn::Daily`] has replacements.
    fn dislike_daily(
        &self,
        song: SongId,
        met: MetIn,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Answer<Option<DailySong>>;

    /// Undoes a dislike, regardless of where the song was recommended. Only for
    /// reasons that are [`undoable`](DislikeReason::undoable).
    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()>;
}

/// Reports playback to the service.
pub trait Reporting: Send + Sync + 'static {
    /// Records a play for the account's history. Resolves once the report is
    /// saved on disk; it is sent later, even after a restart. Does nothing while
    /// reporting is disabled.
    fn report(&self, report: PlayReport) -> Answer<()>;

    /// Increments the public play count of a playlist. Call it when playback
    /// starts from the playlist, not for every song. Does nothing while
    /// reporting is disabled.
    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()>;

    /// Disabling reporting deletes the reports that have not been sent yet.
    fn set_reporting(&self, on: bool) -> Answer<()>;
}

/// A playable item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Song(SongId),
    Episode(EpisodeId),
    /// A file from the local music library. The service does not know it, so a
    /// [`Backend`](crate::Backend) returns
    /// [`NotFound`](crate::ErrorKind::NotFound).
    File(FileId),
}

/// The list a track was played from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Playlist(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    /// A user's most played songs.
    Ranking(UserId, RankingSpan),
    /// Today's recommendations.
    Daily,
    /// The recommendations of an earlier day.
    PastDaily(Date),
    /// Today's recommendations in one style.
    StyleDaily,
    Roam,
    /// Search results.
    Search,
    /// Search results in the user's own music.
    OwnSearch,
    /// Recently played.
    Recent,
    /// The user's cloud drive.
    Cloud,
    /// The local music library.
    Local,
    LocalPart(LocalPart),
    /// Downloaded songs.
    Downloads,
    /// Has no page to return to, such as a selection of songs.
    Other,
}

impl Origin {
    /// Whether different lists can have this origin, so that only their names
    /// tell them apart.
    pub fn is_shared(self) -> bool {
        matches!(
            self,
            Self::StyleDaily | Self::Search | Self::OwnSearch | Self::Other
        )
    }
}

/// A part of the local music library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalPart {
    /// Albums and artists are identified by a hash of the key that groups their
    /// songs.
    Album(u64),
    Artist(u64),
    Folder(FolderId),
}

/// The playback mode. The mode button cycles through them in this order.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayMode {
    Sequence,
    #[default]
    LoopAll,
    LoopOne,
    Shuffle,
    /// Recommended songs mixed with liked ones after the current song.
    Heartbeat,
}

impl PlayMode {
    pub const ALL: [Self; 5] = [
        Self::Sequence,
        Self::LoopAll,
        Self::LoopOne,
        Self::Shuffle,
        Self::Heartbeat,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MediaRequest {
    pub track: Track,
    /// The maximum quality; the response may have a lower one.
    pub quality: Quality,
    pub scene: Scene,
}

/// Where a song was added to the queue from. Sent with every request for the
/// audio address, because playback rights can depend on it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scene {
    Liked,
    Heartbeat,
    Roam,
    Daily,
    Search,
    #[default]
    Elsewhere,
}

/// The audio address of a track. It is only valid for a limited time.
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub track: Track,
    pub url: Arc<str>,
    /// The quality the server returned, which may be lower than requested. For
    /// the user's own files, the level closest to the bit rate.
    pub quality: Quality,
    /// As reported by the server. The decoder detects the format from the bytes
    /// instead.
    pub container: Option<Container>,
    /// Bytes.
    pub size: u64,
    /// Bits per second.
    pub bitrate: u32,
    /// Loudness correction in dB; `None` if it was not measured.
    pub gain: Option<f32>,
    /// The peak sample value, with 1 as full scale. If it is unknown, the volume
    /// cannot be raised without risking clipping.
    pub peak: Option<f32>,
    /// MD5 of the file in lower-case hex; used as the cache key.
    pub md5: Option<Arc<str>>,
    /// How long the URL stays valid after the response.
    pub valid_for: Duration,
    /// Duration of the whole track, even if the file is only an excerpt. `None`
    /// if the service does not provide it.
    pub duration: Option<Duration>,
    pub trial: Option<Trial>,
}

/// A file to download.
#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    pub media: Media,
    pub label: Label,
    /// Only set for episodes.
    pub episode: Option<EpisodeLabel>,
}

/// Metadata the official client writes into downloaded files but that no page
/// shows. That client and other programs use it to identify the song, so our
/// files need to contain the same fields.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    /// The official client would only save this file in its encrypted container.
    pub sealed: bool,
    pub aliases: Arc<[Arc<str>]>,
    pub translations: Arc<[Arc<str>]>,
    /// The disc in the service's own format, such as `01` or `1/2`.
    pub disc: Arc<str>,
    /// The image ID; its URL is part of the song.
    pub artwork: u64,
    /// Zero if the song has no video.
    pub video: u64,
    /// `fee` and `flag` are the unmodified values from the service.
    pub fee: i32,
    pub flag: i64,
}

/// The same for an episode: metadata for the file that is not part of an
/// [`Episode`](crate::Episode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeLabel {
    /// The song ID of the episode's audio.
    pub sound: SongId,
    pub brand: Arc<str>,
    /// Unmodified value from the service. Not always the episode number.
    pub serial: i64,
    pub podcast_description: Arc<str>,
    pub category: u64,
    pub category_name: Arc<str>,
    /// Unmodified values from the service.
    pub podcast_fee: i32,
    pub podcast_fee_scope: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp3,
    M4a,
    Flac,
    Wav,
    Other,
}

/// Marks the file as an excerpt that begins at `start` in the whole song.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub start: Duration,
    pub end: Duration,
}

/// Dropping the stream cancels the transfer.
pub type AudioStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

#[derive(Debug, Clone)]
pub struct AudioRequest {
    pub media: Media,
    /// In bytes. Must be within the size of the file.
    pub range: Range<u64>,
    /// Duration of the whole file, according to the song's metadata.
    pub duration: Duration,
    pub purpose: Purpose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Play,
    Preload,
    Download,
}

/// Songs chosen by the service for heartbeat mode or for roaming.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    /// In playback order; the queue does not reorder them.
    pub picks: Vec<Pick>,
    /// The song details included in the response. They can be missing for liked
    /// songs; load those with [`Catalog::songs`](crate::Catalog::songs).
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub song: SongId,
    /// `None` if the details of the song are not known yet.
    pub play: Option<Playability>,
    /// True for a recommendation, false for a liked song that was mixed in. Has
    /// no meaning for roaming.
    pub recommended: bool,
    /// The service's identifier for why it chose the song. It must be sent back
    /// when the song is skipped or reported.
    pub alg: Option<Arc<str>>,
}

/// A song that was recommended while roaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roamed {
    pub song: SongId,
    /// From its [`Pick`].
    pub alg: Option<Arc<str>>,
}

/// Where a song was recommended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetIn {
    /// In the daily recommendations.
    Daily,
    Roam,
    /// In another list of songs.
    Listed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DislikeReason {
    /// Shown as is.
    pub label: Arc<str>,
    pub about: DislikeAbout,
    /// The service's identifier for the reason.
    pub key: Arc<str>,
    /// Whether [`Recommendations::undo_dislike`] can undo it.
    pub undoable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DislikeAbout {
    Song,
    /// Applies to the artist, so other songs by them should be removed as well.
    Artist,
}

/// A playback event together with the player state when it is reported.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayReport {
    pub event: PlayEvent,
    /// A local file that matches a catalog song is reported as that song with
    /// [`from_file`](Self::from_file) set. Other files are not reported.
    pub track: Track,
    pub origin: Origin,
    pub scene: Scene,
    /// The user started the whole list instead of picking this track.
    pub whole_list: bool,
    /// The track the user picked when starting the list. `None` if the track was
    /// not played from a list, or the whole list was started.
    #[serde(default)]
    pub picked: Option<Track>,
    /// The mode at the time of the report, not when the track started.
    pub mode: PlayMode,
    /// From its [`Pick`].
    pub alg: Option<Arc<str>>,
    /// The quality that is actually played.
    pub quality: Quality,
    /// Duration of the whole track.
    pub duration: Duration,
    pub trial: Option<Trial>,
    /// Played from a local file other than the cache.
    pub from_file: bool,
    /// Whether the window has focus.
    pub focused: bool,
    /// Whether the mini player is shown instead of the main window.
    pub mini: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayEvent {
    /// Playback became audible. Also reported after a quality change during
    /// playback, but not when resuming from a pause.
    Started,
    /// Not reported if only the quality changed.
    Ended {
        why: PlayEnd,
        /// Time actually played since the last [`Started`](Self::Started).
        listened: Duration,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayEnd {
    Finished,
    /// The user switched to another track.
    Skipped,
    /// The queue was replaced with another list.
    Replaced,
    Failed,
}

/// The state of the current song in the player.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PlayState {
    /// The queue is empty.
    #[default]
    Empty,
    /// Requesting the address, or buffering.
    Loading,
    Playing,
    Paused,
    Failed(Error),
}
