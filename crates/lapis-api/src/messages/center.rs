//! Replies, mentions and notices.

use std::sync::Arc;

use lapis_model::{
    CommentId, CommentPlace, Cursor, EpisodeId, Mention, Notice, NoticeAct, Page, PlaylistId,
    PodcastId, Result,
};
use serde::Deserialize;

use super::{PER_PAGE, card::CardRecord, page, start};
use crate::{
    client::Client,
    params::Params,
    records::{
        json::{List, loose, moment, number, optional_number, text, unpacked},
        pictures::picture,
        users::UserRecord,
    },
    social::thread_named,
    transport::Request,
};

#[derive(Deserialize)]
struct RepliesReply {
    #[serde(default)]
    comments: List<ReplyRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default, deserialize_with = "loose")]
    total: Option<u32>,
}

/// Has no required fields, because the next page starts at the time of the last
/// record.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplyRecord {
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "moment")]
    time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    be_replied_content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "optional_number")]
    comment_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    thread_id: Option<Arc<str>>,
    /// An unknown number, the ID of the comment and the ID of its thread,
    /// separated by colons.
    #[serde(default, deserialize_with = "loose")]
    combind_id: Arc<str>,
    #[serde(default, deserialize_with = "unpacked")]
    resource_json: Option<ItemRecord>,
}

#[derive(Deserialize)]
struct MentionsReply {
    #[serde(default)]
    forwards: List<MentionRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default, deserialize_with = "moment")]
    lasttime: Option<i64>,
}

#[derive(Deserialize)]
struct MentionRecord {
    #[serde(default, deserialize_with = "unpacked")]
    json: Option<MentionText>,
}

/// Either a comment and the item it belongs to, or the fields of a post.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MentionText {
    #[serde(default, deserialize_with = "loose")]
    comment: Option<CommentRecord>,
    #[serde(default, deserialize_with = "loose")]
    resource: Option<ItemRecord>,

    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    event_time: i64,
    #[serde(default, deserialize_with = "unpacked")]
    json: Option<PostRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CommentRecord {
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    time: i64,
    #[serde(default, deserialize_with = "optional_number")]
    comment_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    thread_id: Option<Arc<str>>,
}

#[derive(Deserialize)]
struct PostRecord {
    #[serde(default, deserialize_with = "loose")]
    msg: Option<Arc<str>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoticesReply {
    #[serde(default)]
    notices: List<NoticeRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
    #[serde(default, deserialize_with = "moment")]
    last_time: Option<i64>,
}

#[derive(Deserialize)]
struct NoticeRecord {
    #[serde(deserialize_with = "number")]
    id: u64,
    #[serde(default, deserialize_with = "loose")]
    time: i64,
    #[serde(default, deserialize_with = "unpacked")]
    notice: Option<ActRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActRecord {
    #[serde(rename = "type", default, deserialize_with = "optional_number")]
    kind: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    comment: Option<CommentRecord>,
    #[serde(default, deserialize_with = "loose")]
    playlist: Option<NamedRecord>,
    #[serde(default, deserialize_with = "loose")]
    program: Option<NamedRecord>,
    #[serde(default, deserialize_with = "loose")]
    dj_radio: Option<NamedRecord>,
    #[serde(default, deserialize_with = "loose")]
    general_notice: Option<CardRecord>,
}

#[derive(Deserialize)]
struct NamedRecord {
    #[serde(deserialize_with = "number")]
    id: u64,
    #[serde(default, deserialize_with = "loose")]
    name: Arc<str>,
}

/// An item that has comments, of any kind. Each kind has its own field for the
/// picture.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemRecord {
    #[serde(default, deserialize_with = "loose")]
    pub name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    cover_img_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    cover_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pic_url: Option<Arc<str>>,
    /// Songs have the picture of their album.
    #[serde(default, deserialize_with = "loose")]
    al: Option<CoverRecord>,
    /// The older name of `al`.
    #[serde(default, deserialize_with = "loose")]
    album: Option<CoverRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverRecord {
    #[serde(default, deserialize_with = "loose")]
    pic_url: Option<Arc<str>>,
}

/// Returns `None` if comments on this kind of item are not supported.
pub fn place(thread: Option<&str>, item: ItemRecord) -> Option<CommentPlace> {
    let album = item.al.or(item.album);
    Some(CommentPlace {
        thread: thread_named(thread?)?,
        title: text(item.name),
        cover: picture(
            text(item.img_url)
                .or(text(item.cover_img_url))
                .or(text(item.cover_url))
                .or(text(item.pic_url))
                .or(album.and_then(|album| album.pic_url)),
        ),
    })
}

impl ReplyRecord {
    /// Returns `None` if there is no author.
    fn into_mention(self) -> Option<Mention> {
        let mut parts = self.combind_id.splitn(3, ':').skip(1);
        let id = parts.next().and_then(|id| id.parse().ok());
        let thread = parts.next().or(self.thread_id.as_deref());
        let place = place(thread, self.resource_json.unwrap_or_default());
        Some(Mention {
            author: self.user?.into_ref()?,
            text: self.content.unwrap_or_default(),
            written_at: self.time.unwrap_or_default(),
            quoted: text(self.be_replied_content),
            comment: self.comment_id.or(id).map(CommentId).zip(place),
        })
    }
}

impl MentionText {
    /// Returns `None` if there is no author.
    fn into_mention(self) -> Option<Mention> {
        let Some(comment) = self.comment else {
            return Some(Mention {
                author: self.user?.into_ref()?,
                text: self.json.and_then(|post| post.msg).unwrap_or_default(),
                written_at: self.event_time,
                quoted: None,
                comment: None,
            });
        };
        let place = place(
            comment.thread_id.as_deref(),
            self.resource.unwrap_or_default(),
        );
        Some(Mention {
            author: comment.user?.into_ref()?,
            text: comment.content.unwrap_or_default(),
            written_at: comment.time,
            quoted: None,
            comment: comment.comment_id.map(CommentId).zip(place),
        })
    }
}

impl NoticeRecord {
    fn into_notice(self) -> Notice {
        let (by, act) = match self.notice {
            Some(mut notice) => (
                notice.user.take().and_then(UserRecord::into_ref),
                notice.into_act().unwrap_or(NoticeAct::Unknown),
            ),
            None => (None, NoticeAct::Unknown),
        };
        Notice {
            id: self.id,
            at: self.time,
            by,
            act,
        }
    }
}

impl ActRecord {
    /// Returns `None` if the act is unknown or if its item is missing.
    fn into_act(self) -> Option<NoticeAct> {
        let playlist = |act: fn(PlaylistId, Arc<str>) -> NoticeAct| {
            let playlist = self.playlist?;
            Some(act(PlaylistId(playlist.id), playlist.name))
        };
        let episode = |act: fn(EpisodeId, Arc<str>) -> NoticeAct| {
            let episode = self.program?;
            Some(act(EpisodeId(episode.id), episode.name))
        };
        match self.kind? {
            // A post or an article.
            1 | 9 => Some(NoticeAct::LikedPost),
            2 => playlist(NoticeAct::SavedPlaylist),
            3 => playlist(NoticeAct::SharedPlaylist),
            4 => episode(NoticeAct::SharedEpisode),
            5 => episode(NoticeAct::SavedEpisode),
            6 => {
                let comment = self.comment?;
                Some(NoticeAct::LikedComment {
                    text: comment.content.unwrap_or_default(),
                    place: place(comment.thread_id.as_deref(), ItemRecord::default()),
                })
            }
            7 => episode(NoticeAct::LikedEpisode),
            8 => {
                let podcast = self.dj_radio?;
                Some(NoticeAct::SavedPodcast(PodcastId(podcast.id), podcast.name))
            }
            10 => Some(NoticeAct::Announced(self.general_notice?.into_card()?)),
            _ => None,
        }
    }
}

impl Client {
    pub async fn replies(self: Arc<Self>, from: Option<Cursor>) -> Result<Page<Mention>> {
        let (account, epoch) = self.signed_in()?;
        let request = Request::below(
            "/api/v1/user/comments/",
            account.user.id,
            "/api/v1/user/comments/*",
            Params::default()
                .with("limit", PER_PAGE)
                .with("beforeTime", start(from.as_ref())?),
        )
        .during(epoch);
        let reply: RepliesReply = self.ask(&request).await?;
        let next = reply.comments.items.iter().rev().find_map(|it| it.time);
        let page = page(
            reply.comments,
            reply.more,
            next,
            request.label(),
            ReplyRecord::into_mention,
        )?;
        Ok(Page {
            total: reply.total,
            ..page
        })
    }

    pub async fn mentions(self: Arc<Self>, from: Option<Cursor>) -> Result<Page<Mention>> {
        self.signed_in()?;
        let request = Request::new("/api/forwards/get", list_params(from.as_ref())?);
        let reply: MentionsReply = self.ask(&request).await?;
        page(
            reply.forwards,
            reply.more,
            reply.lasttime,
            request.label(),
            |record| record.json?.into_mention(),
        )
    }

    pub async fn notices(self: Arc<Self>, from: Option<Cursor>) -> Result<Page<Notice>> {
        self.signed_in()?;
        let request = Request::new("/api/msg/notices", list_params(from.as_ref())?);
        let reply: NoticesReply = self.ask(&request).await?;
        page(
            reply.notices,
            reply.more,
            reply.last_time,
            request.label(),
            |record| Some(record.into_notice()),
        )
    }
}

fn list_params(from: Option<&Cursor>) -> Result<Params> {
    Ok(Params::default()
        .with("limit", PER_PAGE)
        .with("offset", 0)
        .with("time", start(from)?)
        .with("total", true))
}
