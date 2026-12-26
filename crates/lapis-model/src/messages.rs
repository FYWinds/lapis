use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{
    AlbumId, AlbumSummary, Answer, ArtistId, ArtistSummary, Artwork, CommentId, Cursor, Episode,
    EpisodeId, MessageId, Page, PlaylistId, PlaylistSummary, PodcastId, PodcastSummary, Song,
    SongId, Thread, UserId, UserRef,
};

/// Private messages, and what other users did with the account's comments and
/// playlists. Everything here requires an account.
pub trait Messages: Send + Sync + 'static {
    fn unread(&self) -> Answer<Unread>;

    /// Marks everything that [`unread`](Self::unread) counts as read.
    fn mark_all_read(&self) -> Answer<()>;

    /// Most recent first. A conversation can appear on two pages if a message
    /// arrives between the requests.
    fn conversations(&self, from: Option<Cursor>) -> Answer<Page<Conversation>>;

    /// The messages exchanged with a user, newest first. Empty if there are
    /// none yet.
    fn private_messages(&self, with: UserId, from: Option<Cursor>) -> Answer<Page<PrivateMessage>>;

    fn mark_conversation_read(&self, with: UserId) -> Answer<()>;

    /// Only deletes it for the account. This cannot be undone.
    fn delete_conversation(&self, with: UserId) -> Answer<()>;

    /// Returns the message as the service stored it, or `None` if the service
    /// does not say. It has been sent in both cases.
    fn send_message(&self, to: UserId, text: Arc<str>) -> Answer<Option<PrivateMessage>>;

    /// Sends an item from the catalog to some users. `text` goes with it and may
    /// be empty.
    fn share(&self, item: Shared, to: Vec<UserId>, text: Arc<str>) -> Answer<()>;

    /// Replies to the account's comments, newest first.
    fn replies(&self, from: Option<Cursor>) -> Answer<Page<Mention>>;

    /// Where other users mentioned the account by name, newest first.
    fn mentions(&self, from: Option<Cursor>) -> Answer<Page<Mention>>;

    /// Newest first.
    fn notices(&self, from: Option<Cursor>) -> Answer<Page<Notice>>;
}

/// How much is unread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unread {
    pub messages: u32,
    pub replies: u32,
    pub mentions: u32,
    pub notices: u32,
}

impl Unread {
    pub fn total(self) -> u32 {
        [self.messages, self.replies, self.mentions, self.notices]
            .into_iter()
            .fold(0, u32::saturating_add)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conversation {
    /// The other user. If the account has given them a name of its own, that is
    /// the name here.
    pub with: UserRef,
    pub last: MessageBody,
    pub last_at: i64,
    pub unread: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateMessage {
    pub id: MessageId,
    /// Whether the account sent it.
    pub is_mine: bool,
    pub sent_at: i64,
    pub body: MessageBody,
}

/// A message with neither text nor an attachment is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBody {
    pub text: Option<Arc<str>>,
    pub attachment: Option<Attachment>,
    /// A remark of the service about the message, shown below it.
    pub remark: Option<Arc<str>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Attachment {
    /// As it was when it was sent. Load it again before playing it.
    Song(Box<Song>),
    Album(Box<AlbumSummary>),
    Artist(Box<ArtistSummary>),
    Playlist(Box<PlaylistSummary>),
    Podcast(Box<PodcastSummary>),
    Episode(Box<Episode>),
    Person(UserRef),
    Comment(Box<SharedComment>),
    Picture(Picture),
    /// Anything else that comes with a title, such as a video, a web page or an
    /// announcement.
    Card(Card),
    /// A kind that this client does not know.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedComment {
    pub author: UserRef,
    pub text: Arc<str>,
    /// Where it was written, if comments there are supported.
    pub place: Option<CommentPlace>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub image: Artwork,
    /// The address of the original.
    pub original: Arc<str>,
    /// In pixels. `None` if the service does not say.
    pub size: Option<(u32, u32)>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub title: Arc<str>,
    pub details: Option<Arc<str>>,
    pub cover: Artwork,
    /// Where it leads, best first. These are web addresses, or addresses of the
    /// official client that name an item, such as `orpheus://album/1`.
    pub addresses: Vec<Arc<str>>,
}

/// The item that a comment belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentPlace {
    pub thread: Thread,
    /// The name of the item, if the service provides it.
    pub title: Option<Arc<str>>,
    pub cover: Artwork,
}

/// A text by another user that concerns the account: a reply to one of its
/// comments, or a text that mentions it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mention {
    pub author: UserRef,
    pub text: Arc<str>,
    pub written_at: i64,
    /// The account's comment that this one replies to.
    pub quoted: Option<Arc<str>>,
    /// The comment and where it is. `None` if comments there are not supported.
    pub comment: Option<(CommentId, CommentPlace)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notice {
    pub id: u64,
    pub at: i64,
    /// Who did it. `None` if the service does not name anyone.
    pub by: Option<UserRef>,
    pub act: NoticeAct,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoticeAct {
    LikedComment {
        text: Arc<str>,
        /// `None` if comments there are not supported.
        place: Option<CommentPlace>,
    },
    SavedPlaylist(PlaylistId, Arc<str>),
    SharedPlaylist(PlaylistId, Arc<str>),
    SavedPodcast(PodcastId, Arc<str>),
    LikedEpisode(EpisodeId, Arc<str>),
    SavedEpisode(EpisodeId, Arc<str>),
    SharedEpisode(EpisodeId, Arc<str>),
    /// The user did something with a post, which this client cannot show.
    LikedPost,
    /// In the words of the service.
    Announced(Card),
    Unknown,
}

/// An item that can be sent to other users.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Shared {
    Song(SongId),
    Album(AlbumId),
    Artist(ArtistId),
    Playlist(PlaylistId),
    Podcast(PodcastId),
    Episode(EpisodeId),
}
