//! Users and comments.

use lapis_model::{AlbumId, CommentId, CommentOrder, ErrorKind, Social, SongId, Thread, UserId};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/v1/resource/comments/", |_| {
        Say::json(
            json!({"code": 200, "total": 70, "more": true, "moreHot": true,
            "hotComments": [comment(1), {"commentId": "?"}]}),
        )
    });
    service.on("/api/v1/resource/hotcomments/", |request| {
        let more = request.params["offset"] == "2";
        Say::json(json!({"code": 200, "hasMore": more, "total": 3,
            "hotComments": [comment(5)], "topComments": null}))
    });
}

fn comment(id: u64) -> Value {
    json!({"commentId": id, "user": {"userId": 8}, "content": "text"})
}

#[test]
fn hot_comments_go_on_elsewhere() {
    let bench = Bench::new();
    let thread = Thread::Album(AlbumId(2));
    let hot = |from| block_on(bench.api.comments(thread, CommentOrder::Hot, from));
    let first = hot(None).expect("comments");
    assert_eq!((first.page.items.len(), first.count), (1, 70));

    let second = hot(first.page.next).expect("comments");
    let path = "/api/v1/resource/hotcomments/R_AL_3_2";
    assert_eq!(bench.service.last(path).params["offset"], "2");
    // The total in the second answer is lower, because it is only for hot
    // comments.
    assert_eq!((second.page.items[0].id, second.count), (CommentId(5), 70));
}

#[test]
fn a_comment_is_written_once_and_known_afterwards() {
    let bench = Bench::signed_in();
    let path = "/api/resource/comments/add";
    let song = Thread::Song(SongId(1));
    let add = || block_on(bench.api.add_comment(song, "words".into()));

    let reply = json!({"code": 200, "comment": {"commentId": 6}});
    bench.service.say(path, Say::json(reply));
    let written = add().expect("a comment");
    assert_eq!((written.author.id, &*written.text), (UserId(7), "words"));
    assert!(written.posted_at > 0);
    let sent = bench.service.last(path).business();
    assert_eq!(
        (&sent["threadId"], &sent["content"]),
        (&json!("R_SO_4_1"), &json!("words"))
    );

    // The comment was posted, but the answer does not contain its ID.
    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(add().expect_err("no ID").kind, ErrorKind::Server);

    let reply = json!({"code": 480, "msg": "a phone first"});
    bench.service.say(path, Say::json(reply));
    let error = add().expect_err("refused");
    assert_eq!(error.kind, ErrorKind::PhoneNeeded);
    assert_eq!(error.notice.as_deref(), Some("a phone first"));

    let reply = "/api/v1/resource/comments/reply";
    bench.service.say(reply, Say::json(json!({"code": 404})));
    let answer = bench
        .api
        .reply_to_comment(song, CommentId(2), "words".into());
    let error = block_on(answer).expect_err("gone");
    assert_eq!(error.kind, ErrorKind::NotFound);
    let sent = bench.service.last(reply).business();
    assert_eq!(
        (&sent["threadId"], &sent["commentId"]),
        (&json!("R_SO_4_1"), &json!("2"))
    );
}
