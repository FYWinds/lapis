use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, CommentId, Cursor, EpisodeId, Page, Person, PlaylistId, PlaylistSummary,
    PodcastId, Song, SongId, Track, UserId, UserProfile, UserRef,
};

/// Comments and other users.
pub trait Social: Send + Sync + 'static {
    fn comments(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<Cursor>,
    ) -> Answer<Comments>;

    fn add_comment(&self, thread: Thread, text: Arc<str>) -> Answer<Comment>;

    /// Fails with [`NotFound`](crate::ErrorKind::NotFound) if the comment no
    /// longer exists.
    fn reply_to_comment(
        &self,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Answer<Comment>;

    /// Only works for the user's own comments. This cannot be undone.
    fn delete_comment(&self, thread: Thread, comment: CommentId) -> Answer<()>;

    fn set_comment_liked(&self, thread: Thread, comment: CommentId, liked: bool) -> Answer<()>;

    /// Only needed for songs and episodes. Albums, playlists and podcasts already
    /// include their counts.
    fn reactions(&self, track: Track) -> Answer<Reactions>;

    fn user(&self, id: UserId) -> Answer<UserProfile>;

    /// The user's public playlists, both created and subscribed ones.
    fn user_playlists(&self, id: UserId) -> Answer<Vec<PlaylistSummary>>;

    /// All users this user follows.
    fn followed_users(&self, id: UserId) -> Answer<Vec<Person>>;

    fn set_user_followed(&self, id: UserId, followed: bool) -> Answer<()>;

    /// The songs a user played most, most played first. Users can hide this
    /// from others: see [`UserProfile::shows_ranking`].
    fn listening_ranking(&self, id: UserId, span: RankingSpan) -> Answer<Vec<RankedSong>>;
}

/// The item a comment thread belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Thread {
    Song(SongId),
    Album(AlbumId),
    /// Also used for charts.
    Playlist(PlaylistId),
    Episode(EpisodeId),
    Podcast(PodcastId),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RankingSpan {
    #[default]
    Week,
    AllTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RankedSong {
    pub song: Song,
    /// Number of plays within the selected time span.
    pub play_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CommentOrder {
    /// The most liked comments. Often there are only a few, or none.
    #[default]
    Hot,
    Latest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comments {
    pub page: Page<Comment>,
    /// Total number of comments in the thread, regardless of the order.
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: CommentId,
    pub author: UserRef,
    /// Whether the author has a paid membership.
    #[serde(default)]
    pub by_member: bool,
    pub text: Arc<str>,
    pub posted_at: i64,
    /// Where the comment was posted from, as worded by the service.
    pub place: Option<Arc<str>>,
    pub like_count: u64,
    /// Whether the account liked it.
    pub liked: bool,
    /// The comment this one replies to.
    pub quote: Option<Quote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub author: UserRef,
    /// `None` if the quoted comment was deleted.
    pub text: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reactions {
    pub comment_count: u64,
    pub like_count: u64,
    /// Whether the account liked it.
    pub liked: bool,
}
