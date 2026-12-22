use std::{ops::Range, pin::Pin, sync::Arc, time::Duration};

use bytes::Bytes;
use futures_core::Stream;
use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, ArtistId, DailySong, EpisodeId, Error, FileId, FolderId, Playability,
    PlaylistId, PodcastId, Quality, RankingSpan, Result, Song, SongId, UserId,
};

/// All that a player needs. The sum of its parts, like
/// [`Backend`](crate::Backend).
pub trait Playback: Sound + Recommendations + Reporting {}

impl<T> Playback for T where T: Sound + Recommendations + Reporting {}

/// Where the bytes of a track are, and the bytes.
pub trait Sound: Send + Sync + 'static {
    fn media(&self, request: MediaRequest) -> Answer<Media>;

    /// Where to get the file to keep it. Not everything that plays may be kept,
    /// and there can be a limit per month; the error's notice says what it is.
    fn download(&self, track: Track, quality: Quality) -> Answer<Download>;

    /// The bytes of a file, from the start of the range on. Answers once the
    /// server agreed to send them; the stream may end early with an error, and
    /// what came before it is good. [`ErrorKind::Expired`] asks for a new
    /// address, everything else was already tried more than once.
    ///
    /// [`ErrorKind::Expired`]: crate::ErrorKind::Expired
    fn audio(&self, request: AudioRequest) -> Answer<AudioStream>;
}

/// Songs the service picks one after another, and what the user thinks of them.
pub trait Recommendations: Send + Sync + 'static {
    /// Songs for the heartbeat mode, chosen by one of the liked songs. That one
    /// is not among them.
    fn heartbeat(&self, seed: SongId) -> Answer<Picks>;

    /// The next few songs to roam through: a first batch, or more when those run
    /// out. One that was there before may come up again.
    ///
    /// With `like`, about three songs, they are like these; without, anything.
    /// Songs the account likes make it roam through what is familiar.
    fn roam(&self, like: Vec<SongId>) -> Answer<Picks>;

    /// The user went on to the next song while roaming.
    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()>;

    /// What a dislike can be about; the user picks one.
    fn dislike_reasons(&self, song: SongId, met: MetIn) -> Answer<Vec<DislikeReason>>;

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()>;

    /// Answers with the song that takes its place, if there is one. `alg` is
    /// from the [`DailySong`].
    fn dislike_daily(
        &self,
        song: SongId,
        alg: Option<Arc<str>>,
        reason: DislikeReason,
    ) -> Answer<Option<DailySong>>;

    /// Takes back a dislike of a song, wherever it was met. Only for reasons
    /// that are [`undoable`](DislikeReason::undoable).
    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()>;
}

/// Telling the service what was played.
pub trait Reporting: Send + Sync + 'static {
    /// Puts it down for the account's history and answers when it is safe on
    /// this machine; it is sent later, also after a restart. While reporting is
    /// off nothing happens.
    fn report(&self, report: PlayReport) -> Answer<()>;

    /// Counts one more play of a playlist, for everybody to see. Belongs to
    /// starting to play from it, not to every song. While reporting is off
    /// nothing happens.
    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()>;

    /// Turning it off throws away what was not sent yet.
    fn set_reporting(&self, on: bool) -> Answer<()>;
}

/// One thing to play.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Song(SongId),
    Episode(EpisodeId),
    /// From the music library of this machine. The service cannot be asked
    /// about it: a [`Backend`](crate::Backend) fails with
    /// [`NotFound`](crate::ErrorKind::NotFound).
    File(FileId),
}

/// Which list something was played from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Playlist(PlaylistId),
    Album(AlbumId),
    Artist(ArtistId),
    Podcast(PodcastId),
    /// What a user listened to most.
    Ranking(UserId, RankingSpan),
    /// Today's recommendations.
    Daily,
    Roam,
    /// Results of a search.
    Search,
    /// What was played lately.
    Recent,
    /// The user's cloud drive.
    Cloud,
    /// The music library of this machine.
    Local,
    LocalPart(LocalPart),
    /// What was downloaded.
    Downloads,
    /// Has no page to go back to, like a selection of songs.
    Other,
}

/// Some of the music library of this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalPart {
    /// By a number made of what tells it from others.
    Album(u64),
    Artist(u64),
    Folder(FolderId),
}

/// How the queue goes on. One button goes through them in this order.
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
    /// The most that is wanted; the answer may be less.
    pub quality: Quality,
    pub scene: Scene,
}

/// Where a song was put into the queue from. The service wants to know when
/// asked for the sound, because rights can depend on it.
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

/// Where to get the sound of a track, for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub track: Track,
    pub url: Arc<str>,
    /// What the server gave, which may be less than what was asked for. For a
    /// file of the user's own, the level its bit rate comes closest to.
    pub quality: Quality,
    /// As the server names it. The decoder looks at the bytes instead.
    pub container: Option<Container>,
    /// Bytes.
    pub size: u64,
    /// Bits per second.
    pub bitrate: u32,
    /// Loudness correction in dB; missing when it was not measured.
    pub gain: Option<f32>,
    /// The loudest sample, 1 being full scale. Without it the sound cannot be
    /// made louder safely.
    pub peak: Option<f32>,
    /// Lower-case hex digest of the file; names it in the cache.
    pub md5: Option<Arc<str>>,
    /// When the address stops working, counted from the answer.
    pub valid_for: Duration,
    /// Of the whole track, also when the file is an excerpt of it. Missing where
    /// the service does not tell.
    pub duration: Option<Duration>,
    pub trial: Option<Trial>,
}

/// A file to keep.
#[derive(Debug, Clone, PartialEq)]
pub struct Download {
    pub media: Media,
    pub label: Label,
    /// For an episode only.
    pub episode: Option<EpisodeLabel>,
}

/// What the service's own client writes into a file it keeps and that no page
/// shows. Other programs, and that client, recognise the song by it, so a file
/// of ours must not have less.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Label {
    /// That client would keep the file only in its own container.
    pub sealed: bool,
    pub aliases: Arc<[Arc<str>]>,
    pub translations: Arc<[Arc<str>]>,
    /// The disc as the service writes it, such as `01` or `1/2`.
    pub disc: Arc<str>,
    /// The picture's number; its address is with the song.
    pub artwork: u64,
    /// Zero without a video.
    pub video: u64,
    /// As the service sends them.
    pub fee: i32,
    pub flag: i64,
}

/// The same for an episode: what goes into its file and is not part of an
/// [`Episode`](crate::Episode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeLabel {
    /// The number its sound has among the songs.
    pub sound: SongId,
    pub brand: Arc<str>,
    /// As the service sends it. Not always the number of the episode.
    pub serial: i64,
    pub podcast_description: Arc<str>,
    pub category: u64,
    pub category_name: Arc<str>,
    /// As the service sends them.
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

/// The file is an excerpt: its first second is `start` in the whole song.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    pub start: Duration,
    pub end: Duration,
}

/// Dropping it ends the transfer.
pub type AudioStream = Pin<Box<dyn Stream<Item = Result<Bytes>> + Send>>;

#[derive(Debug, Clone)]
pub struct AudioRequest {
    pub media: Media,
    /// Bytes, within the size of the file.
    pub range: Range<u64>,
    /// How long the whole file plays, as far as the song tells.
    pub duration: Duration,
    pub purpose: Purpose,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Play,
    Preload,
    Download,
}

/// Songs the service chose, for the heartbeat mode or for roaming.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Picks {
    /// In the order to play them; the queue takes them as they are.
    pub picks: Vec<Pick>,
    /// The details that came along. For liked songs there may be none:
    /// [`Catalog::songs`](crate::Catalog::songs) has them.
    pub songs: Vec<Song>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pick {
    pub song: SongId,
    /// `None` while the details of the song are not known.
    pub play: Option<Playability>,
    /// New to the user, as opposed to one of the liked songs mixed in. Says
    /// nothing for roaming.
    pub recommended: bool,
    /// The service's name for why it chose the song. It wants it back when the
    /// song is skipped or reported.
    pub alg: Option<Arc<str>>,
}

/// A song that came up while roaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Roamed {
    pub song: SongId,
    /// From its [`Pick`].
    pub alg: Option<Arc<str>>,
}

/// Where a song was suggested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MetIn {
    /// Among today's songs.
    Daily,
    Roam,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DislikeReason {
    /// To be shown as it is.
    pub label: Arc<str>,
    pub about: DislikeAbout,
    /// The service's name for it.
    pub key: Arc<str>,
    /// Whether [`Recommendations::undo_dislike`] can take it back.
    pub undoable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DislikeAbout {
    Song,
    /// Whoever made it: other songs of theirs should go as well.
    Artist,
}

/// Something that happened to a track, at the moment of reporting it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlayReport {
    pub event: PlayEvent,
    /// A file that is a song of the catalogue is reported as that song, with
    /// [`from_file`](Self::from_file); others are not reported.
    pub track: Track,
    pub origin: Origin,
    pub scene: Scene,
    /// The list was started as a whole, not by picking this track.
    pub whole_list: bool,
    /// Now, not when the track began.
    pub mode: PlayMode,
    /// From its [`Pick`].
    pub alg: Option<Arc<str>>,
    /// What really plays.
    pub quality: Quality,
    /// Of the whole track.
    pub duration: Duration,
    pub trial: Option<Trial>,
    /// Played from a file on this machine that is not the cache.
    pub from_file: bool,
    /// The window has the focus.
    pub focused: bool,
    /// The small window has taken the place of the main one.
    pub mini: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayEvent {
    /// Sound comes out: also when the quality was changed in the middle, but
    /// not after a pause.
    Started,
    /// Not when only the quality was changed.
    Ended {
        why: PlayEnd,
        /// Time with sound since the last [`Started`](Self::Started).
        listened: Duration,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PlayEnd {
    Finished,
    /// The user went to another track.
    Skipped,
    /// Another list took the place of the queue.
    Replaced,
    Failed,
}

/// What the player is doing with the current song.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum PlayState {
    /// Nothing in the queue.
    #[default]
    Empty,
    /// Asking for the address, or waiting for enough of the file.
    Loading,
    Playing,
    Paused,
    Failed(Error),
}
