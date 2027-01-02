//! Data types shared by the network layer, the player and the interface.
//!
//! This crate does not depend on gpui, HTTP or the format of server responses.
//! The network layer converts responses into these types, and the interface
//! accesses them only through [`Backend`].
//!
//! Text is stored as `Arc<str>`: records are cloned into views on every frame,
//! and gpui's `SharedString` accepts an `Arc<str>` without copying. Timestamps
//! are milliseconds since the epoch.

mod accounts;
mod backend;
mod catalog;
mod cloud;
mod discovery;
mod error;
mod id;
mod library;
mod load;
mod lyrics;
mod messages;
mod page;
mod playback;
mod podcasts;
mod search;
mod social;
mod user;
mod wiki;

pub use accounts::{
    Accounts, Device, DeviceKey, Devices, LoginCode, LoginStep, SessionEnd, SessionEndCause,
    SessionEnds,
};
pub use backend::{Answer, Backend};
pub use catalog::{
    Access, Album, AlbumKind, AlbumRef, AlbumStats, AlbumSummary, Artist, ArtistRef, ArtistSummary,
    Artwork, Block, Catalog, FileTags, Playability, Playlist, PlaylistKind, PlaylistSummary,
    Quality, Song, Tag, TrackEntry,
};
pub use cloud::{Cloud, CloudFile, CloudFiles, CloudSpace, Upload, UploadStep, Uploading};
pub use discovery::{
    Chart, ChartEntry, ChartGroup, DailySong, Discovery, Feature, FeatureTarget, HomeContent,
    HomeKind, HomeSection, LastRank, PlaylistCard, Style, StyleDaily, StyleGroup,
};
pub use error::{Error, ErrorKind, Result};
pub use id::{
    AlbumId, ArtistId, CommentId, EpisodeId, FileId, FolderId, MessageId, PlaylistId,
    PodcastCategoryId, PodcastId, SongId, UserId,
};
pub use library::{Library, NewPlaylist, Played, PlaylistEdit, SongTag, SongTagGroup, TagGroup};
pub use load::{Load, Phase};
pub use lyrics::{LyricCredit, LyricLine, LyricSheet, LyricWord, Lyrics};
pub use messages::{
    Attachment, Card, CommentPlace, Conversation, Mention, MessageBody, Messages, Notice,
    NoticeAct, Picture, PrivateMessage, Shared, SharedComment, Unread,
};
pub use page::{Cursor, Page};
pub use playback::{
    AudioRequest, AudioStream, Container, DislikeAbout, DislikeReason, Download, EpisodeLabel,
    Label, LocalPart, Media, MediaRequest, MetIn, Origin, Pick, Picks, PlayEnd, PlayEvent,
    PlayMode, PlayReport, PlayState, Playback, Purpose, Recommendations, Reporting, Roamed, Scene,
    Sound, Track, Trial,
};
pub use podcasts::{
    Episode, EpisodeMark, EpisodeOrder, Podcast, PodcastCategory, PodcastFee, PodcastRef,
    PodcastSubcategory, PodcastSummary, Podcasts,
};
pub use search::{
    BestMatch, Correction, Exact, Excerpt, HotMark, HotSearch, LyricMatch, Search, SearchKind,
    SearchOverview, SearchQuery, Suggestion, Suggestions,
};
pub use social::{
    Comment, CommentOrder, Comments, Quote, RankedSong, RankingSpan, Reactions, Social, Thread,
};
pub use user::{Account, DeviceKind, Membership, Person, UserProfile, UserRef};
pub use wiki::{SongMemory, SongWiki, WikiAppearance, WikiAward, WikiCredit, WikiFact};
