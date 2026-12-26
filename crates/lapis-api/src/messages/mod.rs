//! Private messages, and what other users did with the account's comments and
//! playlists.
//!
//! Texts and names in here are private. They must not appear in logs.

mod body;
mod card;
mod center;

use std::sync::Arc;

use lapis_model::{
    Answer, Conversation, Cursor, Error, ErrorKind, Mention, MessageId, Messages, Notice, Page,
    PrivateMessage, Result, Shared, Unread, UserId,
};
use serde::Deserialize;

use crate::{
    Api,
    client::Client,
    params::{Params, id_list},
    records::{
        json::{List, anything, loose, moment, optional_number, some_of, text},
        pages,
        users::UserRecord,
    },
    transport::Request,
};

impl Messages for Api {
    fn unread(&self) -> Answer<Unread> {
        self.run(Client::unread)
    }

    fn mark_all_read(&self) -> Answer<()> {
        self.carry_out(Client::mark_all_read)
    }

    fn conversations(&self, from: Option<Cursor>) -> Answer<Page<Conversation>> {
        self.run(move |client| client.conversations(from))
    }

    fn private_messages(&self, with: UserId, from: Option<Cursor>) -> Answer<Page<PrivateMessage>> {
        self.run(move |client| client.private_messages(with, from))
    }

    fn mark_conversation_read(&self, with: UserId) -> Answer<()> {
        self.carry_out(move |client| client.mark_conversation_read(with))
    }

    fn delete_conversation(&self, with: UserId) -> Answer<()> {
        self.carry_out(move |client| client.delete_conversation(with))
    }

    fn send_message(&self, to: UserId, text: Arc<str>) -> Answer<Option<PrivateMessage>> {
        self.carry_out(move |client| client.send_message(to, text))
    }

    fn share(&self, item: Shared, to: Vec<UserId>, text: Arc<str>) -> Answer<()> {
        self.carry_out(move |client| client.share(item, to, text))
    }

    fn replies(&self, from: Option<Cursor>) -> Answer<Page<Mention>> {
        self.run(move |client| client.replies(from))
    }

    fn mentions(&self, from: Option<Cursor>) -> Answer<Page<Mention>> {
        self.run(move |client| client.mentions(from))
    }

    fn notices(&self, from: Option<Cursor>) -> Answer<Page<Notice>> {
        self.run(move |client| client.notices(from))
    }
}

const PER_PAGE: u32 = 30;

const SEND: &str = "/api/msg/private/send";

#[derive(Deserialize)]
struct UnreadReply {
    #[serde(default, deserialize_with = "loose")]
    msg: u32,
    #[serde(default, deserialize_with = "loose")]
    comment: u32,
    #[serde(default, deserialize_with = "loose")]
    forward: u32,
    #[serde(default, deserialize_with = "loose")]
    notice: u32,
}

#[derive(Deserialize)]
struct ConversationsReply {
    #[serde(default)]
    msgs: List<ConversationRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
}

/// Has no required fields, because the next page starts at the time of the last
/// record, even if the rest of it is unusable.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationRecord {
    #[serde(default, deserialize_with = "loose")]
    from_user: Option<UserRecord>,
    #[serde(default, deserialize_with = "loose")]
    to_user: Option<UserRecord>,
    /// JSON as text.
    #[serde(default, deserialize_with = "anything")]
    last_msg: Option<String>,
    #[serde(default, deserialize_with = "moment")]
    last_msg_time: Option<i64>,
    #[serde(default, deserialize_with = "loose")]
    new_msg_count: u32,
}

#[derive(Deserialize)]
struct MessagesReply {
    #[serde(default)]
    msgs: List<MessageRecord>,
    #[serde(default, deserialize_with = "loose")]
    more: bool,
}

/// Has no required fields for the same reason as [`ConversationRecord`].
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MessageRecord {
    #[serde(default, deserialize_with = "optional_number")]
    id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    from_user: Option<UserRecord>,
    /// JSON as text.
    #[serde(default, deserialize_with = "anything")]
    msg: Option<String>,
    #[serde(default, deserialize_with = "moment")]
    time: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SentReply {
    #[serde(default)]
    new_msgs: List<MessageRecord>,
}

#[derive(Deserialize)]
struct MarkedReply {
    #[serde(default, deserialize_with = "loose")]
    data: Option<bool>,
}

impl MessageRecord {
    fn sender(&self) -> Option<UserId> {
        self.from_user.as_ref()?.user_id.map(UserId)
    }
}

/// Returns the time that a page starts at. The service expects -1 for the first
/// page.
fn start(from: Option<&Cursor>) -> Result<i64> {
    from.map_or(Ok(-1), |cursor| {
        cursor.as_str().parse().map_err(|_| pages::foreign())
    })
}

/// Returns a page whose successor starts at the time `next`. Pages can be
/// shorter than requested without being the last, but an empty one is always the
/// last, even if the service says that there is more.
fn page<R, T>(
    records: List<R>,
    more: bool,
    next: Option<i64>,
    label: &str,
    turn: impl FnMut(R) -> Option<T>,
) -> Result<Page<T>> {
    let received = records.received();
    let next = next
        .filter(|_| more && received > 0)
        .map(|at| Cursor::new(at.to_string()));
    let (records, _) = records.readable(label);
    let mut items: Vec<T> = records.into_iter().filter_map(turn).collect();
    if next.is_none() {
        let skipped = received - items.len();
        items = some_of(items, skipped, label)?;
    }
    Ok(Page {
        items,
        total: None,
        next,
    })
}

impl Client {
    async fn unread(self: Arc<Self>) -> Result<Unread> {
        self.signed_in()?;
        let request = Request::new("/api/pl/count", Params::default());
        let reply: UnreadReply = self.ask(&request).await?;
        Ok(Unread {
            messages: reply.msg,
            replies: reply.comment,
            mentions: reply.forward,
            notices: reply.notice,
        })
    }

    async fn mark_all_read(self: Arc<Self>) -> Result<()> {
        let request = Request::new("/api/msg/count/clear", Params::default());
        self.change(request, &[]).await.map(drop)
    }

    async fn conversations(self: Arc<Self>, from: Option<Cursor>) -> Result<Page<Conversation>> {
        let (account, epoch) = self.signed_in()?;
        let request = Request::new(
            "/api/msg/private/users",
            Params::default()
                .with("limit", PER_PAGE)
                .with("offset", 0)
                .with("time", start(from.as_ref())?),
        )
        .during(epoch);
        let ConversationsReply { msgs, more } = self.ask(&request).await?;
        let next = msgs.items.iter().rev().find_map(|it| it.last_msg_time);
        page(msgs, more, next, request.label(), |record| {
            self.conversation(record, account.user.id)
        })
    }

    /// Returns `None` if the other user is unknown.
    fn conversation(&self, record: ConversationRecord, me: UserId) -> Option<Conversation> {
        let sender = record.from_user.filter(|user| user.user_id != Some(me.0));
        let mut user = sender.or(record.to_user)?;
        let own_name = text(user.remark_name.take());
        let mut with = user.into_ref()?;
        if let Some(name) = own_name {
            with.name = name;
        }
        Some(Conversation {
            with,
            last: self.message_body(record.last_msg.as_deref()),
            last_at: record.last_msg_time.unwrap_or_default(),
            unread: record.new_msg_count,
        })
    }

    async fn private_messages(
        self: Arc<Self>,
        with: UserId,
        from: Option<Cursor>,
    ) -> Result<Page<PrivateMessage>> {
        let (account, epoch) = self.signed_in()?;
        let request = Request::new(
            "/api/msg/private/history",
            Params::default()
                .with("userId", with.to_string())
                .with("limit", PER_PAGE)
                .with("offset", 0)
                .with("time", start(from.as_ref())?),
        )
        .during(epoch);
        let MessagesReply { msgs, more } = self.ask(&request).await?;
        let next = msgs.items.iter().filter_map(|it| it.time).min();
        page(msgs, more, next, request.label(), |record| {
            let is_mine = record.sender() == Some(account.user.id);
            self.message(record, is_mine)
        })
    }

    /// Returns `None` if the record has no ID.
    fn message(&self, record: MessageRecord, is_mine: bool) -> Option<PrivateMessage> {
        Some(PrivateMessage {
            id: MessageId(record.id?),
            is_mine,
            sent_at: record.time.unwrap_or_default(),
            body: self.message_body(record.msg.as_deref()),
        })
    }

    async fn mark_conversation_read(self: Arc<Self>, with: UserId) -> Result<()> {
        let request = Request::new(
            "/api/communication/msg/unread/count/clean",
            Params::default().with("userId", with.to_string()),
        );
        let label = request.label();
        let reply: MarkedReply = self.change(request, &[]).await?.read()?;
        if reply.data == Some(false) {
            let detail = format!("{label}: not marked as read");
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        Ok(())
    }

    async fn delete_conversation(self: Arc<Self>, with: UserId) -> Result<()> {
        let request = Request::new(
            "/api/msg/private/delete",
            Params::default().with("userId", with.to_string()),
        );
        self.change(request, &[]).await.map(drop)
    }

    async fn send_message(
        self: Arc<Self>,
        to: UserId,
        text: Arc<str>,
    ) -> Result<Option<PrivateMessage>> {
        let (account, epoch) = self.signed_in()?;
        let request = Request::new(
            SEND,
            Params::default()
                .with("type", "text")
                .with("id", 0)
                .with("msg", &*text)
                .with("userIds", vec![to.0]),
        )
        .during(epoch);
        let reply = self.change(request, &[]).await?;
        // The message was sent, so an unreadable answer is not an error.
        let sent = reply.read::<SentReply>().ok();
        Ok(sent.and_then(|sent| {
            let mut records = sent.new_msgs.items.into_iter();
            let me = account.user.id;
            let record = records.find(|record| record.sender().is_none_or(|it| it == me))?;
            self.message(record, true)
        }))
    }

    async fn share(self: Arc<Self>, item: Shared, to: Vec<UserId>, text: Arc<str>) -> Result<()> {
        let (kind, id) = match item {
            Shared::Song(id) => ("song", id.0),
            Shared::Album(id) => ("album", id.0),
            Shared::Artist(id) => ("artist", id.0),
            Shared::Playlist(id) => ("playlist", id.0),
            Shared::Podcast(id) => ("djradio", id.0),
            Shared::Episode(id) => ("djprogram", id.0),
        };
        let request = Request::new(
            SEND,
            Params::default()
                .with("type", kind)
                .with("id", id)
                .with("msg", &*text)
                .with("userIds", id_list(to)),
        );
        self.change(request, &[]).await.map(drop)
    }
}
