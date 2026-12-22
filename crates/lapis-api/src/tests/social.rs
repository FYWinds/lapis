//! Other people, and what they say.

use lapis_model::{
    AlbumId, CommentId, CommentOrder, EpisodeId, ErrorKind, Library, PlaylistId, PlaylistKind,
    PodcastId, RankingSpan, Reactions, Social, SongId, Thread, Track, UserId,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/v1/resource/comments/", |_| {
        Say::json(
            json!({"code": 200, "total": 70, "more": true, "moreHot": true,
            "topComments": [],
            "hotComments": [comment(1), {"commentId": "?"}],
            "comments": [
                {"commentId": 2, "content": "text", "time": 5, "likedCount": 3, "liked": true,
                 "user": {"userId": 8, "nickname": "a", "vipType": 11, "avatarUrl": "p"},
                 "ipLocation": {"ip": null, "location": "somewhere", "userId": 8},
                 "beReplied": [{"beRepliedCommentId": 1, "content": null,
                                "user": {"userId": 9, "nickname": "b"}}]},
                {"commentId": 3, "user": {"userId": 9}, "content": null, "beReplied": null,
                 "likedCount": "many", "ipLocation": "nowhere"},
                {"commentId": 4, "user": null, "content": "of nobody"},
            ]}),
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
fn the_latest_comments_are_read_with_what_is_missing() {
    let bench = Bench::new();
    let song = Thread::Song(SongId(1));
    let read = block_on(bench.api.comments(song, CommentOrder::Latest, None)).expect("comments");
    let path = "/api/v1/resource/comments/R_SO_4_1";
    let expected = json!({"limit": "60", "offset": "0", "beforeTime": "0",
        "compareUserLocation": "false", "commentId": "0", "composeConcert": "false",
        "markReplied": "false", "forceFlatComment": "false", "showInner": "false"});
    assert_eq!(bench.service.last(path).business(), expected);

    assert_eq!((read.count, read.page.total), (70, Some(70)));
    let [first, second] = &read.page.items[..] else {
        panic!("{} comments", read.page.items.len());
    };
    assert_eq!((first.id, first.author.id), (CommentId(2), UserId(8)));
    assert!(first.by_member && first.liked);
    assert_eq!((first.posted_at, first.like_count), (5, 3));
    assert_eq!(first.place.as_deref(), Some("somewhere"));
    // The words of a deleted comment are gone, not the comment on it.
    let quote = first.quote.as_ref().expect("a quote");
    assert_eq!((quote.author.id, quote.text.as_ref()), (UserId(9), None));
    assert!(second.quote.is_none() && second.place.is_none() && second.like_count == 0);

    // Behind all that was sent, not only behind what could be read.
    let next = read.page.next.expect("more");
    block_on(bench.api.comments(song, CommentOrder::Latest, Some(next))).expect("comments");
    assert_eq!(bench.service.last(path).params["offset"], "3");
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
    let expected = json!({"limit": "20", "offset": "2", "beforeTime": "0",
        "compareUserLocation": "false"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert_eq!((second.page.items[0].id, second.count), (CommentId(5), 70));

    let third = hot(second.page.next).expect("comments");
    assert_eq!(bench.service.last(path).params["offset"], "3");
    assert_eq!((third.page.next, third.count), (None, 70));
}

#[test]
fn every_kind_of_thread_has_its_name() {
    let bench = Bench::new();
    for (thread, name) in [
        (Thread::Playlist(PlaylistId(3)), "A_PL_0_3"),
        (Thread::Episode(EpisodeId(4)), "A_DJ_1_4"),
        (Thread::Podcast(PodcastId(5)), "A_DR_14_5"),
    ] {
        block_on(bench.api.comments(thread, CommentOrder::Latest, None)).expect("comments");
        let path = format!("/api/v1/resource/comments/{name}");
        assert_eq!(bench.service.count(&path), 1, "{name}");
    }
    let gone = "/api/v1/resource/comments/R_SO_4_9";
    bench.service.say(gone, Say::json(json!({"code": 404})));
    let thread = Thread::Song(SongId(9));
    let error = block_on(bench.api.comments(thread, CommentOrder::Hot, None)).expect_err("gone");
    assert_eq!(error.kind, ErrorKind::NotFound);
    assert!(!error.detail.contains("R_SO_4_9"));
}

#[test]
fn a_comment_is_written_once_and_known_afterwards() {
    let bench = Bench::signed_in();
    let path = "/api/resource/comments/add";
    let song = Thread::Song(SongId(1));
    let add = || block_on(bench.api.add_comment(song, "words".into()));

    let reply = json!({"code": 200, "comment": {"commentId": 6, "content": "words", "time": 5,
        "user": {"userId": 7, "nickname": "me"}}});
    bench.service.say(path, Say::json(reply));
    let written = add().expect("a comment");
    assert_eq!((written.id, written.posted_at), (CommentId(6), 5));
    let expected = json!({"threadId": "R_SO_4_1", "content": "words", "resourceType": "0",
        "resourceId": "0", "expressionPicId": "-1", "bubbleId": "-1", "checkToken": ""});
    assert_eq!(bench.service.last(path).business(), expected);

    let reply = json!({"code": 200, "comment": {"commentId": 6}});
    bench.service.say(path, Say::json(reply));
    let written = add().expect("a comment");
    assert_eq!((written.author.id, &*written.text), (UserId(7), "words"));
    assert!(written.posted_at > 0);

    // It is there, though nobody can say what it is called.
    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(add().expect_err("no number").kind, ErrorKind::Server);

    let reply = json!({"code": 480, "msg": "a phone first"});
    bench.service.say(path, Say::json(reply));
    let error = add().expect_err("refused");
    assert_eq!(error.kind, ErrorKind::PhoneNeeded);
    assert_eq!(error.notice.as_deref(), Some("a phone first"));

    let count = bench.service.count(path);
    bench.service.say(path, Say::Goodbye);
    assert_eq!(add().expect_err("unknown").kind, ErrorKind::Offline);
    assert_eq!(bench.service.count(path), count + 1);

    let error = block_on(Bench::new().api.add_comment(song, "words".into())).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn comments_are_replied_to_and_liked() {
    let bench = Bench::signed_in();
    let (song, id) = (Thread::Song(SongId(1)), CommentId(2));
    let path = "/api/resource/comments/delete";
    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(block_on(bench.api.delete_comment(song, id)), Ok(()));
    let expected = json!({"threadId": "R_SO_4_1", "commentId": "2"});
    assert_eq!(bench.service.last(path).business(), expected);

    let path = "/api/v1/resource/comments/reply";
    bench.service.say(path, Say::json(json!({"code": 404})));
    let error = block_on(bench.api.reply_to_comment(song, id, "words".into())).expect_err("gone");
    assert_eq!(error.kind, ErrorKind::NotFound);
    let expected = json!({"threadId": "R_SO_4_1", "commentId": "2", "content": "words",
        "resourceType": "0", "resourceId": "0", "checkToken": ""});
    assert_eq!(bench.service.last(path).business(), expected);

    for (liked, path) in [
        (true, "/api/v1/comment/like"),
        (false, "/api/v1/comment/unlike"),
    ] {
        bench.service.say(path, Say::json(json!({"code": 200})));
        block_on(bench.api.set_comment_liked(song, id, liked)).expect("done");
        let expected = json!({"threadId": "R_SO_4_1", "commentId": "2", "checkToken": ""});
        assert_eq!(bench.service.last(path).business(), expected);
    }
}

#[test]
fn reactions_come_from_one_place_for_songs_and_episodes() {
    let bench = Bench::new();
    let path = "/api/resource/commentInfo/list";
    let reply = json!({"code": 200, "data": [{"commentCount": 4, "likedCount": 5, "liked": true}]});
    bench.service.say(path, Say::json(reply));
    let expected = Reactions {
        comment_count: 4,
        like_count: 5,
        liked: true,
    };
    for (track, kind) in [
        (Track::Song(SongId(1)), "4"),
        (Track::Episode(EpisodeId(1)), "1"),
    ] {
        assert_eq!(block_on(bench.api.reactions(track)), Ok(expected));
        let expected = json!({"resourceIds": "[1]", "resourceType": kind});
        assert_eq!(bench.service.last(path).business(), expected);
    }
    let none = json!({"code": 200, "data": []});
    bench.service.say(path, Say::json(none));
    let error = block_on(bench.api.reactions(Track::Song(SongId(1)))).expect_err("nothing");
    assert_eq!(error.kind, ErrorKind::Protocol);
}

#[test]
fn a_profile_is_read_with_what_is_missing() {
    let bench = Bench::new();
    let path = "/api/w/v1/user/detail/8";
    let reply = json!({"code": 200, "level": 9, "listenSongs": 100, "createTime": 6,
        "peopleCanSeeMyPlayRecord": true,
        "profile": {"userId": 8, "nickname": "a", "vipType": 11, "followeds": 3, "follows": 4,
                    "followMe": true, "createTime": 5,
                    "mainAuthType": {"type": 1, "desc": "somebody"}}});
    bench.service.say(path, Say::json(reply));
    let read = block_on(bench.api.user(UserId(8))).expect("a profile");
    let expected = json!({"all": "true", "userId": "8"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert!(read.is_member && read.shows_ranking && read.person.follows_back);
    assert_eq!((read.level, read.joined_at), (9, Some(5)));
    assert_eq!(read.verified_as.as_deref(), Some("somebody"));
    assert_eq!((read.follow_count, read.listened_count), (4, 100));

    let reply = json!({"code": 200, "createTime": -1, "profile": {"userId": 8},
        "identify": {"imageUrl": "i", "imageDesc": "a singer"}});
    bench.service.say(path, Say::json(reply));
    let read = block_on(bench.api.user(UserId(8))).expect("a profile");
    assert_eq!((read.joined_at, read.level), (None, 0));
    assert_eq!(read.verified_as.as_deref(), Some("a singer"));
    assert!(!read.shows_ranking);

    bench.service.say(path, Say::json(json!({"code": 404})));
    let error = block_on(bench.api.user(UserId(8))).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::NotFound);
}

#[test]
fn people_are_followed_and_left() {
    let bench = Bench::signed_in();
    let list = "/api/user/getfollows/8";
    let reply = json!({"code": 200, "more": false, "follow": [
        {"userId": 9, "nickname": "a", "followed": true, "mutual": true}, {"nickname": "nobody"}]});
    bench.service.say(list, Say::json(reply));
    let people = block_on(bench.api.followed_users(UserId(8))).expect("people");
    assert!(people.len() == 1 && people[0].follows_back);
    let expected = json!({"getcounts": "true", "limit": "10000", "offset": "0", "total": "true",
        "order": "true"});
    assert_eq!(bench.service.last(list).business(), expected);

    let follow = "/api/user/follow/9";
    let set = |followed| block_on(bench.api.set_user_followed(UserId(9), followed));
    bench.service.say(follow, Say::json(json!({"code": 201})));
    assert_eq!(set(true), Ok(()));
    let expected = json!({"checkToken": ""});
    assert_eq!(bench.service.last(follow).business(), expected);
    for (code, kind) in [
        (315, ErrorKind::Denied),
        (316, ErrorKind::Refused),
        (320, ErrorKind::Limit),
        (400, ErrorKind::Refused),
    ] {
        bench.service.say(follow, Say::json(json!({"code": code})));
        assert_eq!(set(true).expect_err("refused").kind, kind, "{code}");
    }
    let leave = "/api/user/delfollow/9";
    bench.service.say(leave, Say::json(json!({"code": 200})));
    assert_eq!(set(false), Ok(()));
    assert_eq!(bench.service.last(leave).business(), json!({}));
    bench.service.say(leave, Say::json(json!({"code": 201})));
    assert_eq!(
        set(false).expect_err("only 200 is").kind,
        ErrorKind::Refused
    );
}

#[test]
fn a_ranking_has_the_songs_of_its_span() {
    let bench = Bench::new();
    let path = "/api/v1/play/record";
    let reply = json!({"code": 200, "weekData": [
        {"playCount": 7, "score": 100, "song": {"id": 1, "name": "n", "ar": [], "al": null}},
        {"playCount": 6, "song": null},
        {"song": {"id": 2}},
    ]});
    bench.service.say(path, Say::json(reply));
    let ranking = |span| block_on(bench.api.listening_ranking(UserId(8), span)).expect("a ranking");
    let week: Vec<_> = ranking(RankingSpan::Week)
        .iter()
        .map(|ranked| (ranked.song.id.0, ranked.play_count))
        .collect();
    assert_eq!(week, [(1, 7), (2, 0)]);
    let expected = json!({"uid": "8", "type": "1", "limit": "120", "offset": "0", "total": "true"});
    assert_eq!(bench.service.last(path).business(), expected);

    assert!(ranking(RankingSpan::AllTime).is_empty());
    assert_eq!(bench.service.last(path).params["type"], "0");
}

#[test]
fn playlists_of_others_are_what_they_are_to_the_account() {
    let bench = Bench::signed_in();
    let kinds = || {
        let lists = block_on(bench.api.user_playlists(UserId(8))).expect("playlists");
        lists
            .iter()
            .map(|list| (list.id.0, list.kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(),
        [(12, PlaylistKind::Other), (13, PlaylistKind::Other)]
    );
    block_on(bench.api.my_playlists()).expect("playlists");
    assert_eq!(
        kinds(),
        [(12, PlaylistKind::Subscribed), (13, PlaylistKind::Other)]
    );
}
