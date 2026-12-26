//! Users and comments.

use std::sync::Arc;

use lapis_model::{
    AlbumId, Answer, Comment, CommentId, CommentOrder, Comments, Cursor, EpisodeId, Error,
    ErrorKind, Membership, Page, Person, PlaylistId, PlaylistSummary, PodcastId, Quote, RankedSong,
    RankingSpan, Reactions, Result, Social, SongId, Thread, Track, UserId, UserProfile,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    cookies,
    params::Params,
    playback::local_file,
    records::{
        json::{List, loose, moment, number, text},
        pages,
        songs::SongRecord,
        users::UserRecord,
    },
    refusal,
    transport::{Reply, Request},
};

impl Social for Api {
    fn comments(
        &self,
        thread: Thread,
        order: CommentOrder,
        from: Option<Cursor>,
    ) -> Answer<Comments> {
        self.run(
            async move |client: Arc<Client>| match (order, from.as_ref()) {
                (CommentOrder::Latest, from) => client.latest_comments(thread, from).await,
                (CommentOrder::Hot, None) => client.first_hot_comments(thread).await,
                (CommentOrder::Hot, Some(from)) => client.more_hot_comments(thread, from).await,
            },
        )
    }

    fn add_comment(&self, thread: Thread, text: Arc<str>) -> Answer<Comment> {
        self.carry_out(move |client| client.add_comment(thread, text))
    }

    fn reply_to_comment(
        &self,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Answer<Comment> {
        self.carry_out(move |client| client.reply_to_comment(thread, comment, text))
    }

    fn delete_comment(&self, thread: Thread, comment: CommentId) -> Answer<()> {
        self.carry_out(move |client| client.delete_comment(thread, comment))
    }

    fn set_comment_liked(&self, thread: Thread, comment: CommentId, liked: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_comment_liked(thread, comment, liked))
    }

    fn reactions(&self, track: Track) -> Answer<Reactions> {
        self.run(move |client| client.reactions(track))
    }

    fn user(&self, id: UserId) -> Answer<UserProfile> {
        self.run(move |client| client.user(id))
    }

    fn user_playlists(&self, id: UserId) -> Answer<Vec<PlaylistSummary>> {
        self.run(move |client| client.user_playlists(id))
    }

    fn followed_users(&self, id: UserId) -> Answer<Vec<Person>> {
        self.run(move |client| client.followed_users(id))
    }

    fn set_user_followed(&self, id: UserId, followed: bool) -> Answer<()> {
        self.carry_out(move |client| client.set_user_followed(id, followed))
    }

    fn listening_ranking(&self, id: UserId, span: RankingSpan) -> Answer<Vec<RankedSong>> {
        self.run(move |client| client.listening_ranking(id, span))
    }
}

const COMMENTS_PER_PAGE: u32 = 60;
const HOT_COMMENTS_PER_PAGE: u32 = 20;
const FOLLOWED: u32 = 10_000;
const RANKED: u32 = 120;

const COMMENT_REFUSALS: [(i64, ErrorKind); 1] = [(480, ErrorKind::PhoneNeeded)];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentsReply {
    #[serde(default)]
    comments: List<CommentRecord>,
    #[serde(default)]
    hot_comments: List<CommentRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default, deserialize_with = "loose")]
    more_hot: bool,
    #[serde(default, deserialize_with = "loose")]
    has_more: bool,
    #[serde(default, deserialize_with = "loose")]
    total: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentRecord {
    #[serde(deserialize_with = "number")]
    comment_id: u64,
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    time: i64,
    #[serde(default, deserialize_with = "loose")]
    liked_count: u64,
    #[serde(default, deserialize_with = "loose")]
    liked: bool,
    #[serde(default, deserialize_with = "loose")]
    be_replied: List<QuoteRecord>,
    #[serde(default, deserialize_with = "loose")]
    ip_location: Option<PlaceRecord>,
}

#[derive(Deserialize)]
struct QuoteRecord {
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct PlaceRecord {
    #[serde(default, deserialize_with = "loose")]
    location: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct PostedReply {
    comment: CommentRecord,
}

#[derive(Deserialize)]
struct ReactionsReply {
    #[serde(default)]
    data: List<ReactionsRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReactionsRecord {
    #[serde(default, deserialize_with = "loose")]
    comment_count: u64,
    #[serde(default, deserialize_with = "loose")]
    liked_count: u64,
    #[serde(default, deserialize_with = "loose")]
    liked: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserReply {
    profile: UserRecord,
    /// Only present for verified users.
    #[serde(default, deserialize_with = "loose")]
    identify: Option<IdentityRecord>,
    #[serde(default, deserialize_with = "loose")]
    level: u32,
    #[serde(default, deserialize_with = "loose")]
    listen_songs: u64,
    #[serde(default, deserialize_with = "moment")]
    create_time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    people_can_see_my_play_record: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdentityRecord {
    #[serde(default, deserialize_with = "loose")]
    image_desc: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct FollowedReply {
    #[serde(default)]
    follow: List<UserRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RankingReply {
    #[serde(default)]
    week_data: List<RankedRecord>,
    #[serde(default)]
    all_data: List<RankedRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RankedRecord {
    song: SongRecord,
    #[serde(default, deserialize_with = "loose")]
    play_count: u32,
}

impl CommentRecord {
    /// Returns `None` if there is no author.
    fn into_comment(self) -> Option<Comment> {
        let user = self.user?;
        let quote = self.be_replied.items.into_iter().find_map(|quote| {
            Some(Quote {
                author: quote.user?.into_ref()?,
                text: text(quote.content),
            })
        });
        Some(Comment {
            id: CommentId(self.comment_id),
            by_member: user.is_member(),
            author: user.into_ref()?,
            text: self.content.unwrap_or_default(),
            posted_at: self.time,
            place: text(self.ip_location.and_then(|place| place.location)),
            like_count: self.liked_count,
            liked: self.liked,
            quote,
        })
    }
}

fn comments(records: Vec<CommentRecord>) -> Vec<Comment> {
    let records = records.into_iter();
    records.filter_map(CommentRecord::into_comment).collect()
}

/// The service's ID for a comment thread. Likes for anything other than
/// comments use the same ID.
pub fn thread_name(thread: Thread) -> String {
    match thread {
        Thread::Song(id) => format!("R_SO_4_{id}"),
        Thread::Album(id) => format!("R_AL_3_{id}"),
        Thread::Playlist(id) => format!("A_PL_0_{id}"),
        Thread::Episode(id) => format!("A_DJ_1_{id}"),
        Thread::Podcast(id) => format!("A_DR_14_{id}"),
    }
}

/// The inverse of [`thread_name`]. Returns `None` for threads of other items,
/// such as posts and videos.
pub fn thread_named(name: &str) -> Option<Thread> {
    let (kind, id) = name.rsplit_once('_')?;
    let id = id.parse().ok()?;
    Some(match kind {
        "R_SO_4" => Thread::Song(SongId(id)),
        "R_AL_3" => Thread::Album(AlbumId(id)),
        "A_PL_0" => Thread::Playlist(PlaylistId(id)),
        "A_DJ_1" => Thread::Episode(EpisodeId(id)),
        "A_DR_14" => Thread::Podcast(PodcastId(id)),
        _ => return None,
    })
}

/// A page of hot comments. The cursor also contains the number of comments in
/// the thread, because only the first page is known to include it.
fn hot_comments(
    records: List<CommentRecord>,
    offset: u32,
    more: bool,
    count: u64,
    label: &str,
) -> Result<Comments> {
    let page = pages::page(records, offset, more, None, label, comments)?;
    let next = page.next.map(|at| format!("{}/{count}", at.as_str()));
    Ok(Comments {
        page: Page {
            next: next.map(Cursor::new),
            ..page
        },
        count,
    })
}

fn read_hot_place(from: &Cursor) -> Result<(u32, u64)> {
    let read = || {
        let (offset, count) = from.as_str().split_once('/')?;
        Some((offset.parse().ok()?, count.parse().ok()?))
    };
    read().ok_or_else(pages::foreign)
}

impl Client {
    async fn latest_comments(
        self: &Arc<Self>,
        thread: Thread,
        from: Option<&Cursor>,
    ) -> Result<Comments> {
        let offset = pages::offset(from)?;
        let (label, reply) = self.thread(thread, offset).await?;
        let total = u32::try_from(reply.total).ok();
        Ok(Comments {
            page: pages::page(reply.comments, offset, reply.more, total, label, comments)?,
            count: reply.total,
        })
    }

    async fn first_hot_comments(self: &Arc<Self>, thread: Thread) -> Result<Comments> {
        let (label, reply) = self.thread(thread, 0).await?;
        let (more, count) = (reply.more_hot, reply.total);
        hot_comments(reply.hot_comments, 0, more, count, label)
    }

    async fn thread(
        self: &Arc<Self>,
        thread: Thread,
        offset: u32,
    ) -> Result<(&'static str, CommentsReply)> {
        let request = Request::below(
            "/api/v1/resource/comments/",
            thread_name(thread),
            "/api/v1/resource/comments/*",
            Params::default()
                .with("limit", COMMENTS_PER_PAGE)
                .with("offset", offset)
                .with("beforeTime", 0)
                .with("compareUserLocation", false)
                .with("commentId", 0)
                .with("composeConcert", false)
                .with("markReplied", false)
                .with("forceFlatComment", false)
                .with("showInner", false),
        );
        Ok((request.label(), self.ask(&request).await?))
    }

    async fn more_hot_comments(
        self: &Arc<Self>,
        thread: Thread,
        from: &Cursor,
    ) -> Result<Comments> {
        let (offset, count) = read_hot_place(from)?;
        let request = Request::below(
            "/api/v1/resource/hotcomments/",
            thread_name(thread),
            "/api/v1/resource/hotcomments/*",
            Params::default()
                .with("limit", HOT_COMMENTS_PER_PAGE)
                .with("offset", offset)
                .with("beforeTime", 0)
                .with("compareUserLocation", false),
        );
        let reply: CommentsReply = self.ask(&request).await?;
        let (records, more) = (reply.hot_comments, reply.has_more);
        hot_comments(records, offset, more, count, request.label())
    }

    async fn add_comment(self: Arc<Self>, thread: Thread, text: Arc<str>) -> Result<Comment> {
        let request = Request::new(
            "/api/resource/comments/add",
            Params::default()
                .with("threadId", thread_name(thread))
                .with("content", &*text)
                .with("resourceType", 0)
                .with("resourceId", 0)
                .with("expressionPicId", -1)
                .with("bubbleId", -1),
        );
        let reply = self.change(request, &COMMENT_REFUSALS).await?;
        self.posted(&reply, text)
    }

    async fn reply_to_comment(
        self: Arc<Self>,
        thread: Thread,
        comment: CommentId,
        text: Arc<str>,
    ) -> Result<Comment> {
        let request = Request::new(
            "/api/v1/resource/comments/reply",
            Params::default()
                .with("threadId", thread_name(thread))
                .with("commentId", comment.to_string())
                .with("content", &*text)
                .with("resourceType", 0)
                .with("resourceId", 0),
        );
        let reply = self.change(request, &COMMENT_REFUSALS).await?;
        self.posted(&reply, text)
    }

    /// Returns the comment the account has just written. Data that is missing
    /// in the answer is filled in here.
    fn posted(&self, reply: &Reply, text: Arc<str>) -> Result<Comment> {
        let record = reply
            .read::<PostedReply>()
            // The comment was posted. Other kinds of error would mean it was
            // not.
            .map_err(|error| Error::new(ErrorKind::Server, error.detail))?
            .comment;
        let (account, _) = self.signed_in()?;
        let id = CommentId(record.comment_id);
        let mut comment = record.into_comment().unwrap_or_else(|| Comment {
            id,
            author: account.user,
            by_member: account.membership != Membership::None,
            text: Arc::default(),
            posted_at: 0,
            place: None,
            like_count: 0,
            liked: false,
            quote: None,
        });
        if comment.text.is_empty() {
            comment.text = text;
        }
        if comment.posted_at == 0 {
            comment.posted_at = cookies::now();
        }
        Ok(comment)
    }

    async fn delete_comment(self: Arc<Self>, thread: Thread, comment: CommentId) -> Result<()> {
        let request = Request::new(
            "/api/resource/comments/delete",
            Params::default()
                .with("commentId", comment.to_string())
                .with("threadId", thread_name(thread)),
        );
        self.change(request, &[]).await.map(drop)
    }

    async fn set_comment_liked(
        self: Arc<Self>,
        thread: Thread,
        comment: CommentId,
        liked: bool,
    ) -> Result<()> {
        let path = if liked {
            "/api/v1/comment/like"
        } else {
            "/api/v1/comment/unlike"
        };
        let params = Params::default()
            .with("threadId", thread_name(thread))
            .with("commentId", comment.to_string());
        self.change(Request::new(path, params), &[]).await.map(drop)
    }

    async fn reactions(self: Arc<Self>, track: Track) -> Result<Reactions> {
        let (kind, id) = match track {
            Track::Song(id) => (4, id.0),
            Track::Episode(id) => (1, id.0),
            Track::File(_) => return Err(local_file()),
        };
        let request = Request::new(
            "/api/resource/commentInfo/list",
            Params::default()
                .with("resourceIds", vec![id])
                .with("resourceType", kind),
        );
        let reply: ReactionsReply = self.ask(&request).await?;
        let records = reply.data.usable(request.label())?;
        let record = records.into_iter().next().ok_or_else(|| {
            let detail = format!("{}: no counts in the answer", request.label());
            Error::new(ErrorKind::Protocol, detail)
        })?;
        Ok(Reactions {
            comment_count: record.comment_count,
            like_count: record.liked_count,
            liked: record.liked,
        })
    }

    async fn user(self: Arc<Self>, id: UserId) -> Result<UserProfile> {
        let request = Request::below(
            "/api/w/v1/user/detail/",
            id,
            "/api/w/v1/user/detail/*",
            Params::default()
                .with("all", true)
                .with("userId", id.to_string()),
        );
        let reply: UserReply = self.ask(&request).await?;
        let mut profile = reply.profile;
        let main = profile.main_auth_type.take().and_then(|main| main.desc);
        let verified_as = text(reply.identify.and_then(|who| who.image_desc)).or(text(main));
        let is_member = profile.is_member();
        // The service's own accounts have an invalid date in the profile.
        let joined_at = profile.create_time.or(reply.create_time);
        let follow_count = profile.follows.unwrap_or_default();
        let person = profile.into_person().ok_or_else(|| {
            let detail = format!("{}: no user in the answer", request.label());
            Error::new(ErrorKind::Protocol, detail)
        })?;
        Ok(UserProfile {
            person,
            is_member,
            verified_as,
            level: reply.level,
            joined_at,
            follow_count,
            listened_count: reply.listen_songs,
            shows_ranking: reply.people_can_see_my_play_record,
        })
    }

    async fn user_playlists(self: Arc<Self>, id: UserId) -> Result<Vec<PlaylistSummary>> {
        Ok(self.playlists_from(self.playlists_of(id).await?))
    }

    async fn followed_users(self: Arc<Self>, id: UserId) -> Result<Vec<Person>> {
        let request = Request::below(
            "/api/user/getfollows/",
            id,
            "/api/user/getfollows/*",
            Params::default()
                .with("getcounts", true)
                .with("limit", FOLLOWED)
                .with("offset", 0)
                .with("total", true)
                .with("order", true),
        );
        let reply: FollowedReply = self.ask(&request).await?;
        let people = reply.follow.usable(request.label())?;
        Ok(people
            .into_iter()
            .filter_map(UserRecord::into_person)
            .collect())
    }

    async fn set_user_followed(self: Arc<Self>, id: UserId, followed: bool) -> Result<()> {
        let request = if followed {
            Request::below(
                "/api/user/follow/",
                id,
                "/api/user/follow/*",
                Params::default(),
            )
        } else {
            Request::below(
                "/api/user/delfollow/",
                id,
                "/api/user/delfollow/*",
                Params::default(),
            )
        };
        let known = [(315, ErrorKind::Denied), (320, ErrorKind::Limit)];
        let known = if followed {
            &known[..]
        } else {
            &refusal::NOT_DONE
        };
        self.change(request, known).await.map(drop)
    }

    async fn listening_ranking(
        self: Arc<Self>,
        id: UserId,
        span: RankingSpan,
    ) -> Result<Vec<RankedSong>> {
        let kind = match span {
            RankingSpan::Week => 1,
            RankingSpan::AllTime => 0,
        };
        let request = Request::new(
            "/api/v1/play/record",
            Params::default()
                .with("uid", id.to_string())
                .with("type", kind)
                .with("limit", RANKED)
                .with("offset", 0)
                .with("total", true),
        );
        let reply: RankingReply = self.ask(&request).await?;
        let records = match span {
            RankingSpan::Week => reply.week_data,
            RankingSpan::AllTime => reply.all_data,
        };
        let records = records.usable(request.label())?.into_iter();
        Ok(self
            .songs_with(records.map(|record| (record.song, record.play_count)))
            .map(|(song, play_count)| RankedSong { song, play_count })
            .collect())
    }
}
