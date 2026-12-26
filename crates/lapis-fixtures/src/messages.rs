//! Private messages, and what other people did with the account's comments and
//! playlists.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lapis_model::{
    AlbumId, ArtistId, Artwork, Attachment, Card, CommentOrder, CommentPlace, Conversation, Cursor,
    Mention, MessageBody, MessageId, Notice, NoticeAct, Page, Picture, PlaylistId, PlaylistSummary,
    PrivateMessage, Shared, SharedComment, Thread, Unread, UserId,
};

use super::albums::{self, paged};
use super::catalogue::{self, Size, mix, pick, picture};
use super::talk::Talk;
use super::{people, podcasts};

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

const CONVERSATIONS: u64 = 40;
const CONVERSATION_PAGE: usize = 25;
const MESSAGE_PAGE: usize = 20;
const MENTION_PAGE: usize = 15;

/// Conversations that show a special case.
const EVERY_KIND: u64 = 0;
const LONG_TEXTS: u64 = 1;
const LONG_NAME: u64 = 2;
/// Does not accept messages.
const CLOSED: u64 = 3;
const LONG_HISTORY: u64 = 4;
/// The service does not return the messages sent to this person.
const SAYS_NOTHING: u64 = 5;

/// How long people take to answer a message.
const THINKS: i64 = 12_000;

const TEXTS: [&str; 14] = [
    "在听你昨天发的那张专辑",
    "这首歌的前奏太好听了[大笑]",
    "周末有空一起去看演出吗？",
    "好呀",
    "刚到家，晚点说",
    "你的歌单更新了吗",
    "谢谢推荐！",
    "[爱心]",
    "第三首和第七首我循环了一下午",
    "哈哈哈哈",
    "耳机到了，低音比想象中好",
    "嗯嗯",
    "Good night",
    "下次给你带一张唱片",
];
const LONG: &str = "上次说的那家店我去过了，在老城区的一条小巷里，门口没有招牌，只有一盏黄色的灯。店主收了很多旧唱片，按年份排在木架子上，可以随便试听。\n我在那里坐了一个下午，听完了三张，最后买了一张封面有点磨损的。回来的路上下雨了，我把它放在外套里面，还好没有淋湿。\n你下次过来的话，我们可以一起去。";
const LONG_WORD: &str = "DonaudampfschifffahrtselektrizitätenhauptbetriebswerkbauunterbeamtengesellschaftDonaudampfschifffahrtsgesellschaftskapitän";
const REPLIES: [&str; 6] = [
    "我也是这么觉得的",
    "同感，尤其是副歌之后那一段[大笑]",
    "你说的是现场版吗？",
    "谢谢你的推荐，已经收藏了",
    "哈哈哈哈哈",
    "很长的一条回复：第一次听到这首歌的时候我还在上学，那时候每天坐同一班公交车，司机总是放同一个电台。后来电台停播了，这首歌却一直留在我的列表里。",
];

/// Messages sent and read since the start.
#[derive(Default)]
pub struct Post {
    /// When it was first used. The generated times are relative to this, so
    /// they do not change between requests.
    begun: Option<i64>,
    sent: Vec<(UserId, PrivateMessage)>,
    gone: HashSet<UserId>,
    /// When each conversation was last marked as read.
    read: HashMap<UserId, i64>,
    has_read_replies: bool,
    has_read_mentions: bool,
    has_read_notices: bool,
    /// The lists whose third page has already failed once.
    failed: HashSet<Option<UserId>>,
}

fn partner(place: u64) -> UserId {
    match place {
        LONG_NAME => UserId(4),
        // Mostly people that the account follows.
        _ => UserId(600 + place * 3),
    }
}

/// The conversation with this person. `None` if there was none at the start.
fn place_of(id: UserId) -> Option<u64> {
    (0..CONVERSATIONS).find(|place| partner(*place) == id)
}

/// Whether this person rejects messages.
pub fn is_closed(id: UserId) -> bool {
    id == partner(CLOSED)
}

fn text(text: impl Into<Arc<str>>) -> MessageBody {
    MessageBody {
        text: Some(text.into()),
        ..MessageBody::default()
    }
}

fn with(attachment: Attachment, text: Option<&str>) -> MessageBody {
    MessageBody {
        text: text.map(Into::into),
        attachment: Some(attachment),
        remark: None,
    }
}

fn song_place(dice: u64) -> CommentPlace {
    let song = (dice..).find_map(catalogue::some_song).expect("a song");
    CommentPlace {
        thread: Thread::Song(song.id),
        title: Some(song.title),
        cover: song.album.artwork,
    }
}

/// A place to comment on, of a different kind for each remainder.
fn some_place(number: u64, now: i64) -> CommentPlace {
    let dice = mix(number + 77);
    match number % 5 {
        0 => {
            let album = albums::summary(AlbumId(1 + dice % catalogue::ALBUMS));
            CommentPlace {
                thread: Thread::Album(album.id),
                title: Some(album.title),
                cover: album.artwork,
            }
        }
        1 => {
            let playlists = catalogue::summaries(Size::Usual);
            let playlist = &playlists[5 + dice as usize % (playlists.len() - 5)];
            CommentPlace {
                thread: Thread::Playlist(playlist.id),
                title: Some(playlist.title.clone()),
                cover: playlist.artwork.clone(),
            }
        }
        2 => {
            let episode = podcasts::some_episode(dice, now);
            CommentPlace {
                thread: Thread::Episode(episode.id),
                title: Some(episode.title),
                cover: episode.artwork,
            }
        }
        _ => song_place(dice),
    }
}

fn card(title: &str, details: Option<&str>, cover: Artwork, addresses: &[&str]) -> Attachment {
    Attachment::Card(Card {
        title: title.into(),
        details: details.map(Into::into),
        cover,
        addresses: addresses.iter().map(|&it| it.into()).collect(),
    })
}

fn shot(address: &str, size: Option<(u32, u32)>) -> Attachment {
    Attachment::Picture(Picture {
        image: picture(address),
        original: "https://pictures.example.com/original.jpg".into(),
        size,
    })
}

/// One message of every kind, newest first.
fn every_kind(now: i64) -> Vec<MessageBody> {
    let song = |dice| (dice..).find_map(catalogue::some_song).expect("a song");
    let playlists = catalogue::summaries(Size::Usual);
    let comment = |text: &str, place| {
        Attachment::Comment(Box::new(SharedComment {
            author: people::somebody(7),
            text: text.into(),
            place,
        }))
    };
    vec![
        with(Attachment::Unknown, None),
        with(Attachment::Song(Box::new(song(40))), Some("今天的第一首")),
        MessageBody {
            remark: Some("对方还没有关注你，回复前最多发送一条消息".into()),
            ..text("这条消息下面有一行服务端的说明")
        },
        with(
            card("只能在手机上打开的活动", None, Artwork::None, &[]),
            None,
        ),
        with(
            card(
                "年度听歌报告：这一年你一共听了多少首歌，最常在几点打开播放器",
                Some("查看你和朋友的共同歌手，以及今年单曲循环次数最多的歌"),
                picture(31),
                &["https://example.com/report?year=2026"],
            ),
            Some("你的报告出来了吗"),
        ),
        with(
            card(
                "新专辑上线",
                Some("点击查看专辑"),
                picture(12),
                &["orpheus://album/12", "https://example.com/album"],
            ),
            None,
        ),
        with(shot("33", None), None),
        // There is no such picture.
        with(shot("none", None), None),
        with(shot("24@400x900", Some((800, 1800))), None),
        with(shot("61@960x540", Some((1920, 1080))), Some("演出现场")),
        with(comment("这条评论所在的位置不支持查看", None), None),
        with(
            comment(
                "间奏那段钢琴谁懂啊，每次听到这里都要停下来",
                Some(song_place(5)),
            ),
            None,
        ),
        with(Attachment::Person(people::somebody(12)), None),
        with(
            Attachment::Episode(Box::new(podcasts::some_episode(21, now))),
            None,
        ),
        with(
            Attachment::Podcast(Box::new(podcasts::some_podcast(3, now))),
            Some("这个播客很适合睡前听"),
        ),
        with(Attachment::Playlist(Box::new(playlists[6].clone())), None),
        with(
            Attachment::Artist(Box::new(albums::artist_summary(ArtistId(3)))),
            None,
        ),
        with(
            Attachment::Album(Box::new(albums::summary(AlbumId(8)))),
            None,
        ),
        with(Attachment::Song(Box::new(song(3))), None),
        text("给你发一些东西看看效果"),
    ]
}

fn long_texts() -> Vec<MessageBody> {
    vec![
        text("文字里的网址可以点击：https://example.com/notes?id=7，后面还有文字[大笑][鼓掌]"),
        text(LONG_WORD),
        text(LONG),
        text(
            "http://music.example.com/a/very/long/address/that/does/not/fit/on/one/line?with=parameters&and=more",
        ),
        text("[大笑]"),
        text("第一行\n第二行\n\n第四行"),
        text("好"),
    ]
}

/// The generated messages of a conversation, newest first.
fn history(place: u64, begun: i64) -> Vec<PrivateMessage> {
    let bodies = match place {
        EVERY_KIND => every_kind(begun),
        LONG_TEXTS => long_texts(),
        _ => {
            let count = match place {
                LONG_HISTORY => 230,
                _ => 1 + mix(place) % 45,
            };
            let said = |index| text(pick(&TEXTS, mix(place * 1_000 + index)));
            (0..count).map(said).collect()
        }
    };
    let mut at = begun - last_age(place);
    let mut messages = Vec::with_capacity(bodies.len());
    for (index, body) in bodies.into_iter().enumerate() {
        let dice = mix(place * 1_000 + index as u64 + 500);
        messages.push(PrivateMessage {
            id: MessageId((place + 1) * 1_000_000 - index as u64),
            // Newest messages that are unread are never the account's own.
            is_mine: index as u32 >= unread_at_first(place) && dice % 5 < 2,
            sent_at: at,
            body,
        });
        // Mostly several messages in a row, then a pause.
        at -= match dice >> 8 & 7 {
            0 => (1 + (dice >> 16) % 9) as i64 * DAY,
            1 | 2 => (20 + (dice >> 16) % 300) as i64 * MINUTE,
            _ => (dice >> 16) as i64 % (4 * MINUTE) + 1_000,
        };
    }
    messages
}

/// How long ago the last message was.
fn last_age(place: u64) -> i64 {
    let place = place as i64;
    3 * MINUTE + place * 47 * MINUTE + place * place * place * 5 * MINUTE
}

fn unread_at_first(place: u64) -> u32 {
    match place {
        LONG_TEXTS => 2,
        SAYS_NOTHING => 1,
        7 => 12,
        _ => 0,
    }
}

impl Post {
    fn begun(&mut self, now: i64) -> i64 {
        *self.begun.get_or_insert(now)
    }

    /// All messages exchanged with a person, newest first.
    fn all(&self, with: UserId, begun: i64, now: i64) -> Vec<PrivateMessage> {
        let mut all: Vec<_> = Vec::new();
        for (_, message) in self.sent.iter().filter(|(to, _)| *to == with) {
            all.insert(0, message.clone());
            let answered_at = message.sent_at + THINKS;
            if answered_at <= now {
                all.push(PrivateMessage {
                    id: MessageId(message.id.0 + 1),
                    is_mine: false,
                    sent_at: answered_at,
                    body: text(pick(&TEXTS, mix(message.id.0))),
                });
            }
        }
        if let Some(place) = place_of(with).filter(|_| !self.gone.contains(&with)) {
            all.extend(history(place, begun));
        }
        all.sort_by_key(|message| Reverse(message.sent_at));
        all
    }

    fn unread_of(&self, with: UserId, all: &[PrivateMessage]) -> u32 {
        let first = place_of(with).filter(|_| !self.gone.contains(&with));
        let (read_at, first) = match self.read.get(&with) {
            Some(at) => (*at, 0),
            None => (
                self.begun.unwrap_or_default(),
                first.map_or(0, unread_at_first),
            ),
        };
        let new = all.iter().filter(|it| !it.is_mine && it.sent_at > read_at);
        first + new.count() as u32
    }

    fn list(&mut self, now: i64) -> Vec<Conversation> {
        let begun = self.begun(now);
        let mut with: Vec<_> = (0..CONVERSATIONS).map(partner).collect();
        for (to, _) in &self.sent {
            if !with.contains(to) {
                with.push(*to);
            }
        }
        let conversation = |id: UserId| {
            let all = self.all(id, begun, now);
            let last = all.first()?;
            Some(Conversation {
                with: people::reference(id),
                last: last.body.clone(),
                last_at: last.sent_at,
                unread: self.unread_of(id, &all),
            })
        };
        let mut list: Vec<_> = with.into_iter().filter_map(conversation).collect();
        list.sort_by_key(|it| Reverse(it.last_at));
        list
    }

    pub fn conversations(&mut self, from: Option<&Cursor>, now: i64) -> Page<Conversation> {
        paged(self.list(now), from, CONVERSATION_PAGE)
    }

    pub fn messages(
        &mut self,
        with: UserId,
        from: Option<&Cursor>,
        now: i64,
    ) -> Page<PrivateMessage> {
        let begun = self.begun(now);
        paged(self.all(with, begun, now), from, MESSAGE_PAGE)
    }

    /// Whether this request for a page fails: the first one for the third page of
    /// the notices, and of the long conversation.
    pub fn fails(&mut self, with: Option<UserId>, from: Option<&Cursor>) -> bool {
        let is_third = from.is_some_and(|from| from.as_str() == (2 * MESSAGE_PAGE).to_string());
        is_third && with.is_none_or(|it| it == partner(LONG_HISTORY)) && self.failed.insert(with)
    }

    pub fn unread(&mut self, now: i64) -> Unread {
        let left = |has_read: bool, count: u32| if has_read { 0 } else { count };
        Unread {
            messages: self.list(now).iter().map(|it| it.unread).sum(),
            replies: left(self.has_read_replies, 3),
            mentions: left(self.has_read_mentions, 1),
            notices: left(self.has_read_notices, 120),
        }
    }

    pub fn mark_read(&mut self, with: UserId, now: i64) {
        self.read.insert(with, now);
    }

    pub fn mark_all_read(&mut self, now: i64) {
        for conversation in self.list(now) {
            self.mark_read(conversation.with.id, now);
        }
        self.has_read_replies = true;
        self.has_read_mentions = true;
        self.has_read_notices = true;
    }

    pub fn delete(&mut self, with: UserId) {
        self.gone.insert(with);
        self.sent.retain(|(to, _)| *to != with);
    }

    /// Returns `None` for the person with whom the service says nothing.
    pub fn send(&mut self, to: UserId, body: MessageBody, now: i64) -> Option<PrivateMessage> {
        self.begun(now);
        let message = PrivateMessage {
            // Leaves room for the answer.
            id: MessageId(900_000_000 + self.sent.len() as u64 * 2),
            is_mine: true,
            sent_at: now,
            body,
        };
        self.sent.push((to, message.clone()));
        (to != partner(SAYS_NOTHING)).then_some(message)
    }

    pub fn replies(&mut self, talk: &Talk, from: Option<&Cursor>, now: i64) -> Page<Mention> {
        self.has_read_replies = true;
        let begun = self.begun(now);
        paged(mentions(talk, 0, 47, begun), from, MENTION_PAGE)
    }

    pub fn mentions(&mut self, talk: &Talk, from: Option<&Cursor>, now: i64) -> Page<Mention> {
        self.has_read_mentions = true;
        let begun = self.begun(now);
        paged(mentions(talk, 100, 9, begun), from, MENTION_PAGE)
    }

    pub fn notices(&mut self, from: Option<&Cursor>, now: i64) -> Page<Notice> {
        self.has_read_notices = true;
        let begun = self.begun(now);
        let all = (0..44).map(|number| notice(number, begun)).collect();
        paged(all, from, MESSAGE_PAGE)
    }
}

/// Numbers from 100 mention the account by name, and the others reply to it.
fn mentions(talk: &Talk, first: u64, count: u64, begun: i64) -> Vec<Mention> {
    let is_reply = first == 0;
    let mention = |number: u64| {
        let place = some_place(number, begun);
        // One of the comments that are really there, so that it can be found.
        let there = talk.read(place.thread, CommentOrder::Latest, None, begun);
        let there = there.page.items;
        let comment = there.get(number as usize % there.len().max(1))?;
        let dice = mix(number);
        let said = pick(&REPLIES, dice >> 4);
        Some(Mention {
            author: comment.author.clone(),
            text: if is_reply {
                said.into()
            } else {
                format!("@{} {said}", catalogue::me().name).into()
            },
            written_at: comment.posted_at,
            quoted: is_reply.then(|| pick(&TEXTS, dice >> 9).into()),
            comment: (number % 6 != 4).then_some((comment.id, place)),
        })
    };
    let mut all: Vec<_> = (first..first + count).filter_map(mention).collect();
    all.sort_by_key(|it| Reverse(it.written_at));
    all
}

fn notice(number: u64, begun: i64) -> Notice {
    let dice = mix(number + 4_000);
    let playlist = &catalogue::summaries(Size::Usual)[1 + dice as usize % 4];
    let episode = podcasts::some_episode(dice, begun);
    let podcast = podcasts::some_podcast(dice, begun);
    let episode_named = |act: fn(_, _) -> NoticeAct| act(episode.id, episode.title.clone());
    let act = match number % 13 {
        0 => NoticeAct::LikedComment {
            text: pick(&TEXTS, dice).into(),
            place: Some(song_place(dice)),
        },
        1 => NoticeAct::SavedPlaylist(playlist.id, playlist.title.clone()),
        2 => NoticeAct::Announced(Card {
            title: "会员日活动开始了".into(),
            details: Some("今天签到可以领取一天的会员，活动截止到本周日晚上".into()),
            cover: picture(44),
            addresses: vec!["https://example.com/event".into()],
        }),
        3 => NoticeAct::LikedComment {
            text: LONG.into(),
            place: None,
        },
        4 => NoticeAct::SharedPlaylist(playlist.id, playlist.title.clone()),
        5 => NoticeAct::SavedPodcast(podcast.id, podcast.title),
        6 => episode_named(NoticeAct::LikedEpisode),
        7 => episode_named(NoticeAct::SavedEpisode),
        8 => episode_named(NoticeAct::SharedEpisode),
        9 => NoticeAct::LikedPost,
        10 => NoticeAct::Unknown,
        11 => NoticeAct::Announced(Card {
            title: "在动态中提到了你的歌单".into(),
            details: Some("周末整理了一批适合夜里听的歌".into()),
            ..Card::default()
        }),
        _ => NoticeAct::Announced(Card {
            title: "你的意见反馈已处理".into(),
            ..Card::default()
        }),
    };
    Notice {
        id: 1_000 - number,
        at: begun - (number * number * 11 + 2) as i64 * MINUTE,
        by: (!matches!(number % 13, 2 | 12)).then(|| people::somebody(dice % 40)),
        act,
    }
}

/// The attachment for a shared item. `None` if it does not exist.
pub fn attachment(item: Shared, now: i64) -> Option<Attachment> {
    Some(match item {
        Shared::Song(id) => Attachment::Song(Box::new(catalogue::song(id)?)),
        Shared::Album(id) => Attachment::Album(Box::new(albums::summary(id))),
        Shared::Artist(id) => Attachment::Artist(Box::new(albums::artist_summary(id))),
        Shared::Playlist(id) => Attachment::Playlist(Box::new(playlist(id, now)?)),
        Shared::Podcast(id) => Attachment::Podcast(Box::new(podcasts::summary(id, now)?)),
        Shared::Episode(id) => Attachment::Episode(Box::new(podcasts::episode(id, now)?)),
    })
}

fn playlist(id: PlaylistId, now: i64) -> Option<PlaylistSummary> {
    let known = catalogue::playlist(id, Size::Usual, now);
    let playlist = known.or_else(|| super::home::playlist(id, now))?;
    Some(playlist.summary)
}
