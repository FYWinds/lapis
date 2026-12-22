use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, Answer, CommentId, Cursor, EpisodeId, Page, Person, PlaylistId, PlaylistSummary,
    PodcastId, Song, SongId, Track, UserId, UserProfile, UserRef,
};

/// Other people, and what they say.
pub trait Social: Send + Sync + 'static {
    fn comments(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<Cursor>,
    ) -> Answer<Comments>;

    fn add_comment(&self, thread: Thread, text: Arc<str>) -> Answer<Comment>;

    /// Fails with [`NotFound`](crate::ErrorKind::NotFound) when the comment is
    /// gone.
    fn reply_to_comment(
        &self,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Answer<Comment>;

    /// Only one's own. There is no way back.
    fn delete_comment(&self, thread: Thread, comment: CommentId) -> Answer<()>;

    fn set_comment_liked(&self, thread: Thread, comment: CommentId, liked: bool) -> Answer<()>;

    /// Albums, playlists and podcasts bring theirs along; songs and episodes do
    /// not.
    fn reactions(&self, track: Track) -> Answer<Reactions>;

    fn user(&self, id: UserId) -> Answer<UserProfile>;

    /// The public ones, those they made and those they subscribed to.
    fn user_playlists(&self, id: UserId) -> Answer<Vec<PlaylistSummary>>;

    /// Everybody this user follows.
    fn followed_users(&self, id: UserId) -> Answer<Vec<Person>>;

    fn set_user_followed(&self, id: UserId, followed: bool) -> Answer<()>;

    /// What somebody played most, the most played first. Not everybody lets
    /// others see it: [`UserProfile::shows_ranking`].
    fn listening_ranking(&self, id: UserId, span: RankingSpan) -> Answer<Vec<RankedSong>>;
}

/// What comments are about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Thread {
    Song(SongId),
    Album(AlbumId),
    /// Charts too.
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
    /// Within the span.
    pub play_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum CommentOrder {
    /// The ones people liked. Often only a few, or none.
    #[default]
    Hot,
    Latest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comments {
    pub page: Page<Comment>,
    /// All there are in the thread, whatever the order.
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub id: CommentId,
    pub author: UserRef,
    /// The author pays for a membership.
    #[serde(default)]
    pub by_member: bool,
    pub text: Arc<str>,
    pub posted_at: i64,
    /// Where it was written from, as the service words it.
    pub place: Option<Arc<str>>,
    pub like_count: u64,
    /// By the account.
    pub liked: bool,
    /// What it replies to.
    pub quote: Option<Quote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quote {
    pub author: UserRef,
    /// Missing once that comment was deleted.
    pub text: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reactions {
    pub comment_count: u64,
    pub like_count: u64,
    /// By the account.
    pub liked: bool,
}
