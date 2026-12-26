//! Private messages, replies, mentions and notices.

use std::{fmt::Debug, sync::PoisonError};

use lapis_model::{
    AlbumId, Artwork, Attachment, Card, CommentId, Cursor, EpisodeId, ErrorKind, MessageBody,
    MessageId, Messages, NoticeAct, Page, PlaylistId, PodcastId, Shared, SongId, Thread, Unread,
    UserId,
};
use serde_json::{Value, json};

use super::{Bench, LOG, SECRET, block_on, server::Say};

/// The account of [`Bench::signed_in`].
const ME: u64 = 7;

const USERS: &str = "/api/msg/private/users";
const HISTORY: &str = "/api/msg/private/history";
const SEND: &str = "/api/msg/private/send";

fn user(id: u64) -> Value {
    json!({"userId": id, "nickname": format!("user {id}"), "remarkName": null})
}

fn text(words: &str) -> String {
    json!({"type": 6, "msg": words}).to_string()
}

fn next<T: Debug>(page: &Page<T>) -> Option<&str> {
    page.next.as_ref().map(Cursor::as_str)
}

#[test]
fn pages_continue_after_unreadable_records() {
    let bench = Bench::signed_in();
    let other = json!({"userId": 8, "nickname": "a name", "remarkName": "my name"});
    let reply = json!({"code": 200, "more": true, "msgs": [
        {"fromUser": other, "toUser": user(ME), "lastMsg": text("hi"), "lastMsgTime": 90,
            "newMsgCount": 2},
        // The account wrote last.
        {"fromUser": user(ME), "toUser": user(9), "lastMsg": "{", "lastMsgTime": 80},
        {"fromUser": null, "lastMsgTime": 70},
    ]});
    bench.service.say(USERS, Say::json(reply));
    let conversations = |from| block_on(bench.api.conversations(from));
    let page = conversations(None).expect("conversations");
    let sent = bench.service.last(USERS).business();
    assert_eq!(sent, json!({"limit": "30", "offset": "0", "time": "-1"}));
    let people: Vec<_> = page
        .items
        .iter()
        .map(|it| (it.with.id.0, &*it.with.name, it.last_at, it.unread))
        .collect();
    assert_eq!(people, [(8, "my name", 90, 2), (9, "user 9", 80, 0)]);
    assert_eq!(page.items[1].last.attachment, Some(Attachment::Unknown));
    assert_eq!(next(&page), Some("70"));

    // There is nothing after an empty page, whatever the service says.
    let reply = json!({"code": 200, "more": true, "msgs": []});
    bench.service.say(USERS, Say::json(reply));
    let last = conversations(page.next).expect("an empty page");
    assert_eq!(bench.service.last(USERS).params["time"], "70");
    assert!(last.items.is_empty() && last.next.is_none());

    let reply = json!({"code": 200, "more": false, "msgs": [{"lastMsgTime": 1}]});
    bench.service.say(USERS, Say::json(reply));
    let error = conversations(None).expect_err("not an empty list");
    assert_eq!(error.kind, ErrorKind::Protocol);
    let error = conversations(Some(Cursor::new("elsewhere"))).expect_err("a foreign cursor");
    assert_eq!(error.kind, ErrorKind::Protocol);

    let reply = json!({"code": 200, "more": true, "msgs": [
        {"id": 3, "fromUser": user(ME), "toUser": user(8), "msg": text("new"), "time": 60},
        {"id": 2, "fromUser": user(8), "toUser": user(ME), "msg": text("old"), "time": 50},
        {"id": null, "fromUser": user(8), "msg": text("lost"), "time": 40},
    ]});
    bench.service.say(HISTORY, Say::json(reply));
    let messages = |from| block_on(bench.api.private_messages(UserId(8), from));
    let page = messages(None).expect("messages");
    let told: Vec<_> = page
        .items
        .iter()
        .map(|it| (it.id.0, it.is_mine, it.sent_at, it.body.text.as_deref()))
        .collect();
    assert_eq!(
        told,
        [(3, true, 60, Some("new")), (2, false, 50, Some("old"))]
    );
    assert_eq!(next(&page), Some("40"));
    messages(page.next).expect("messages");
    let sent = bench.service.last(HISTORY).business();
    let expected = json!({"userId": "8", "limit": "30", "offset": "0", "time": "40"});
    assert_eq!(sent, expected);
}

fn bodies<const N: usize>(bench: &Bench, texts: [String; N]) -> [MessageBody; N] {
    let records: Vec<Value> = texts
        .iter()
        .enumerate()
        .map(|(at, text)| json!({"id": at + 1, "fromUser": user(8), "msg": text, "time": 1}))
        .collect();
    let reply = json!({"code": 200, "more": false, "msgs": records});
    bench.service.say(HISTORY, Say::json(reply));
    let page = block_on(bench.api.private_messages(UserId(8), None)).expect("messages");
    let bodies: Vec<_> = page.items.into_iter().map(|it| it.body).collect();
    bodies.try_into().expect("a body for each message")
}

#[test]
fn every_kind_of_message_is_shown() {
    let bench = Bench::signed_in();
    let old_song = json!({"id": 1, "name": "s", "artists": [{"id": 2, "name": "a"}],
        "album": {"id": 3, "name": "b", "picUrl": "p"}, "duration": 61000});
    let new_song = json!({"id": 1, "name": "s", "ar": [{"id": 2, "name": "a"}],
        "al": {"id": 3, "name": "b", "picUrl": "p"}, "dt": 61000});
    let comment = json!({"user": user(9), "content": "c", "commentId": 4,
        "threadId": "R_AL_3_5", "resourceName": "b", "resourceJson": "",
        "resourceInfo": "{\"id\":5,\"imgUrl\":\"p\"}"});
    let named = json!({"id": 5, "name": "n", "title": "n", "nickname": "n", "userId": 5});
    // What the attachment has to contain, in the form that the model is saved
    // in.
    let cases = [
        (json!(1), "song", old_song, "Song", "/id", json!(1)),
        (
            json!("14"),
            "song",
            new_song,
            "Song",
            "/artists/0/name",
            json!("a"),
        ),
        (
            json!(2),
            "album",
            named.clone(),
            "Album",
            "/title",
            json!("n"),
        ),
        (
            json!(3),
            "artist",
            named.clone(),
            "Artist",
            "/name",
            json!("n"),
        ),
        (
            json!(4),
            "playlist",
            named.clone(),
            "Playlist",
            "/title",
            json!("n"),
        ),
        (
            json!(5),
            "program",
            named.clone(),
            "Episode",
            "/title",
            json!("n"),
        ),
        (
            json!(7),
            "mv",
            named.clone(),
            "Card",
            "/addresses/0",
            json!("https://music.163.com/mv?id=5"),
        ),
        (
            json!(8),
            "topic",
            named.clone(),
            "Card",
            "/title",
            json!("n"),
        ),
        (
            json!(10),
            "user",
            named.clone(),
            "Person",
            "/name",
            json!("n"),
        ),
        (
            json!(11),
            "activity",
            named.clone(),
            "Card",
            "/title",
            json!("n"),
        ),
        (
            json!(12),
            "promotionUrl",
            json!({"title": "n", "text": "d", "cover": 1,
            "coverUrl": "p", "url": "http://a"}),
            "Card",
            "",
            json!({"title": "n", "details": "d", "cover": {"Remote": "p"},
                "addresses": ["http://a"]}),
        ),
        (
            json!(13),
            "djRadio",
            named.clone(),
            "Podcast",
            "/title",
            json!("n"),
        ),
        (
            json!(15),
            "comment",
            comment,
            "Comment",
            "/place",
            json!({"thread": {"Album": 5}, "title": "b", "cover": {"Remote": "p"}}),
        ),
        (
            json!(16),
            "picInfo",
            json!({"picUrl": "s.jpg", "originUrl": "o.jpg",
            "format": "gif", "width": 3, "height": 2}),
            "Picture",
            "",
            json!({"image": {"Remote": "s.jpg"}, "original": "o.gif", "size": [3, 2]}),
        ),
        (
            json!(22),
            "show",
            json!({"title": "n", "cover": "p", "time": [1, 2],
            "url": "//a"}),
            "Card",
            "/addresses/0",
            json!("//a"),
        ),
        (
            json!(24),
            "video",
            named.clone(),
            "Card",
            "/title",
            json!("n"),
        ),
    ];
    for (kind, field, content, form, pointer, expected) in cases {
        let message = json!({"type": kind, "msg": "words", field: content}).to_string();
        let [body] = bodies(&bench, [message]);
        assert_eq!(body.text.as_deref(), Some("words"), "{kind}");
        let saved = serde_json::to_value(body.attachment).expect("JSON");
        let found = saved.get(form).and_then(|saved| saved.pointer(pointer));
        assert_eq!(found, Some(&expected), "{kind}: {saved}");
    }

    let [plain, song, unknown, broken, neither] = bodies(
        &bench,
        [
            json!({"type": "6", "msg": "hi", "sendDetail": {"text": "note"}}).to_string(),
            json!({"type": 1, "msg": "hi", "song": {"id": SECRET}}).to_string(),
            json!({"type": 999, "msg": "hi"}).to_string(),
            format!(r#"{{"type":6,"msg":"{SECRET}"#),
            json!(SECRET).to_string(),
        ],
    );
    assert_eq!(
        (plain.attachment, plain.remark.as_deref()),
        (None, Some("note"))
    );
    for body in [song, unknown] {
        assert_eq!(body.text.as_deref(), Some("hi"));
        assert_eq!(body.attachment, Some(Attachment::Unknown));
    }
    for body in [broken, neither] {
        assert_eq!(
            (body.text, body.attachment),
            (None, Some(Attachment::Unknown))
        );
    }
    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(!log.contains(SECRET));
}

#[test]
fn cards_lead_somewhere_and_say_everything_once() {
    let bench = Bench::signed_in();
    let wrapped =
        "orpheus://open?url1=orpheus%3A%2F%2Falbum%2F1&url2=https%3A%2F%2Fa%2F%3Fq%3D%2525";
    let cases = [
        (
            wrapped,
            "https://b",
            &["orpheus://album/1", "https://b", "https://a/?q=%25"][..],
        ),
        (
            wrapped,
            "orpheus://album/1",
            &["orpheus://album/1", "https://a/?q=%25"],
        ),
        ("orpheus://open?url2=http%3A%2F%2Fa", "", &["http://a"]),
        (
            "orpheus://nm/x?url1=y",
            "//b",
            &["orpheus://nm/x?url1=y", "//b"],
        ),
        ("", "", &[]),
    ];
    for (native, web, expected) in cases {
        let message = json!({"type": 23, "generalMsg": {"title": "t", "nativeUrl": native,
            "webUrl": web}});
        let [body] = bodies(&bench, [message.to_string()]);
        let Some(Attachment::Card(card)) = body.attachment else {
            panic!("no card for {native}");
        };
        let found: Vec<&str> = card.addresses.iter().map(|it| &**it).collect();
        assert_eq!(found, expected, "{native}");
    }

    // The text, the card's details and its brief, and what is shown as the text
    // and the details.
    let cases = [
        ("words", "d", "words", Some("words"), Some("d")),
        ("title", "d", "words", Some("words"), Some("d")),
        ("d", "d", "title", None, Some("d")),
        ("words", "", "title", Some("words"), None),
        ("words", "", "more", Some("words"), Some("more")),
        ("words", "d", "more", Some("words"), Some("d · more")),
    ];
    for (said, details, brief, text, expected) in cases {
        let message = json!({"type": 23, "msg": said, "generalMsg": {"title": "title",
            "subTitle": details, "inboxBriefContent": brief}});
        let [body] = bodies(&bench, [message.to_string()]);
        let card = Card {
            title: "title".into(),
            details: expected.map(Into::into),
            cover: Artwork::None,
            addresses: Vec::new(),
        };
        assert_eq!(body.text.as_deref(), text, "{said}, {details}, {brief}");
        assert_eq!(body.attachment, Some(Attachment::Card(card)));
    }
}

#[test]
fn the_other_lists_name_the_place_of_a_comment() {
    let bench = Bench::signed_in();
    let replies = "/api/v1/user/comments/7";
    let reply = json!({"code": 200, "more": true, "total": 9, "comments": [
        {"user": user(8), "content": "a", "time": 90, "beRepliedContent": "mine",
            "commentId": 11, "threadId": "R_SO_4_22", "combindId": "1:11:R_SO_4_22",
            "resourceJson": "{\"id\":22,\"name\":\"s\",\"imgUrl\":null}"},
        {"user": user(8), "content": "b", "time": 80, "combindId": "1:12:A_PL_0_23"},
        // A post.
        {"user": user(8), "content": "c", "time": 70, "commentId": 13,
            "threadId": "A_EV_2_24_8", "combindId": "1:13:A_EV_2_24_8"},
        {"time": 60},
    ]});
    bench.service.say(replies, Say::json(reply));
    let page = block_on(bench.api.replies(None)).expect("replies");
    let sent = bench.service.last(replies).business();
    assert_eq!(sent, json!({"limit": "30", "beforeTime": "-1"}));
    assert_eq!((page.total, next(&page)), (Some(9), Some("60")));
    let [first, second, post] = &page.items[..] else {
        panic!("{} replies", page.items.len());
    };
    assert_eq!(first.quoted.as_deref(), Some("mine"));
    let (id, place) = first.comment.as_ref().expect("a place");
    assert_eq!(
        (*id, place.thread),
        (CommentId(11), Thread::Song(SongId(22)))
    );
    assert_eq!(place.title.as_deref(), Some("s"));
    let (id, place) = second.comment.as_ref().expect("a place");
    let playlist = Thread::Playlist(PlaylistId(23));
    assert_eq!((*id, place.thread), (CommentId(12), playlist));
    assert_eq!((&*post.text, &post.comment), ("c", &None));

    let mentions = "/api/forwards/get";
    let comment = json!({"user": user(8), "content": "@me", "time": 5, "commentId": 14,
        "threadId": "R_SO_4_22"});
    let item = json!({"id": 22, "name": "s", "album": {"picUrl": "p"}});
    let of_song = json!({"comment": comment, "resource": item, "resourceType": 4});
    let post = json!({"user": user(9), "eventTime": 4, "threadId": "A_EV_2_24_9",
        "json": "{\"msg\":\"post\"}"});
    let reply = json!({"code": 200, "more": true, "lasttime": 3, "forwards": [
        {"type": 3, "json": of_song.to_string()}, {"type": 1, "json": post.to_string()},
        {"type": 50, "json": "{"},
    ]});
    bench.service.say(mentions, Say::json(reply));
    let page = block_on(bench.api.mentions(None)).expect("mentions");
    let first_page = json!({"limit": "30", "offset": "0", "time": "-1", "total": "true"});
    assert_eq!(bench.service.last(mentions).business(), first_page);
    assert_eq!((page.items.len(), next(&page)), (2, Some("3")));
    let (id, place) = page.items[0].comment.as_ref().expect("a place");
    assert_eq!(
        (*id, &place.cover),
        (CommentId(14), &Artwork::Remote("p".into()))
    );
    let post = &page.items[1];
    assert_eq!(
        (&*post.text, post.written_at, &post.comment),
        ("post", 4, &None)
    );

    let notices = "/api/msg/notices";
    let named = json!({"id": 5, "name": "n"});
    let liked = |thread| {
        json!({"type": 6, "user": user(8), "comment":
        {"content": "c", "commentId": 1, "threadId": thread}})
    };
    let contents = [
        liked("R_AL_3_5"),
        liked("R_VI_62_5"),
        json!({"type": "2", "playlist": named}),
        json!({"type": 5, "program": named}),
        json!({"type": 8, "djRadio": named}),
        json!({"type": 1, "track": {}}),
        json!({"type": 10, "generalNotice": {"actionDesc": "did", "content": "it",
            "webUrl": "https://a"}}),
        json!({"type": 77}),
        json!({"type": 3}),
    ];
    let mut records: Vec<Value> = contents
        .iter()
        .map(|notice| json!({"id": 1, "time": 2, "notice": notice.to_string()}))
        .collect();
    records.push(json!({"id": 1, "notice": "{"}));
    let reply = json!({"code": 200, "more": true, "lastTime": 6, "notices": records});
    bench.service.say(notices, Say::json(reply));
    let page = block_on(bench.api.notices(None)).expect("notices");
    assert_eq!(bench.service.last(notices).business(), first_page);
    assert_eq!(next(&page), Some("6"));
    assert_eq!(page.items[0].by.as_ref().map(|by| by.id), Some(UserId(8)));
    let mut acts = page.items.into_iter().map(|notice| notice.act);
    for thread in [Some(Thread::Album(AlbumId(5))), None] {
        let Some(NoticeAct::LikedComment { text, place }) = acts.next() else {
            panic!("not a liked comment");
        };
        assert_eq!((&*text, place.map(|place| place.thread)), ("c", thread));
    }
    let expected = [
        NoticeAct::SavedPlaylist(PlaylistId(5), "n".into()),
        NoticeAct::SavedEpisode(EpisodeId(5), "n".into()),
        NoticeAct::SavedPodcast(PodcastId(5), "n".into()),
        NoticeAct::LikedPost,
        NoticeAct::Announced(Card {
            title: "did".into(),
            details: Some("it".into()),
            cover: Artwork::None,
            addresses: vec!["https://a".into()],
        }),
        NoticeAct::Unknown,
        NoticeAct::Unknown,
        NoticeAct::Unknown,
    ];
    assert_eq!(acts.collect::<Vec<_>>(), expected);
}

#[test]
fn messages_are_sent_once() {
    let bench = Bench::signed_in();
    let send = || block_on(bench.api.send_message(UserId(8), "words".into()));
    let reply = json!({"code": 200, "newMsgs": [
        {"id": 5, "fromUser": user(ME), "msg": text("words"), "time": 9}]});
    bench.service.say(SEND, Say::json(reply));
    let sent = send().expect("an answer").expect("a message");
    assert_eq!((sent.id, sent.is_mine), (MessageId(5), true));
    assert_eq!(sent.body.text.as_deref(), Some("words"));
    let expected = json!({"type": "text", "id": "0", "msg": "words", "userIds": "[8]",
        "checkToken": ""});
    assert_eq!(bench.service.last(SEND).business(), expected);

    for reply in [json!({"code": 200}), json!({"code": 200, "newMsgs": {}})] {
        bench.service.say(SEND, Say::json(reply));
        assert_eq!(send(), Ok(None));
    }

    let episode = Shared::Episode(EpisodeId(6));
    let share = || {
        let to = vec![UserId(8), UserId(9)];
        block_on(bench.api.share(episode, to, "".into()))
    };
    share().expect("sent");
    let expected = json!({"type": "djprogram", "id": "6", "msg": "",
        "userIds": r#"["8","9"]"#, "checkToken": ""});
    assert_eq!(bench.service.last(SEND).business(), expected);

    let reply = json!({"code": 2202, "msg": "not allowed"});
    bench.service.say(SEND, Say::json(reply));
    for error in [send().expect_err("refused"), share().expect_err("refused")] {
        assert_eq!(error.kind, ErrorKind::Refused);
        assert_eq!(error.notice.as_deref(), Some("not allowed"));
    }

    let before = bench.service.count(SEND);
    bench.service.say(SEND, Say::Goodbye);
    assert_eq!(send().expect_err("no answer").kind, ErrorKind::Offline);
    assert_eq!(bench.service.count(SEND), before + 1);
}

#[test]
fn unread_messages_are_counted_and_marked() {
    let bench = Bench::signed_in();
    let count = json!({"code": 200, "msg": 1, "comment": 2, "forward": 3, "notice": 4});
    bench.service.say("/api/pl/count", Say::json(count));
    let unread = block_on(bench.api.unread()).expect("numbers");
    let expected = Unread {
        messages: 1,
        replies: 2,
        mentions: 3,
        notices: 4,
    };
    assert_eq!(unread, expected);

    let path = "/api/communication/msg/unread/count/clean";
    let mark = || block_on(bench.api.mark_conversation_read(UserId(8)));
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": true})));
    mark().expect("marked");
    assert_eq!(bench.service.last(path).business(), json!({"userId": "8"}));
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": false})));
    assert_eq!(mark().expect_err("not marked").kind, ErrorKind::Refused);
}
