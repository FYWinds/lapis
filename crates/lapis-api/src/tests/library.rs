//! The account's library, and changes to it.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use bytes::Bytes;
use lapis_model::{
    AlbumId, Answer, ArtistId, Artwork, Catalog, CommentId, EpisodeId, ErrorKind, Library,
    NewPlaylist, PlaylistEdit, PlaylistId, PlaylistKind, PodcastId, Podcasts, Social, SongId,
    Thread, UserId,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Listener, Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/user/playlist", |request| {
        if request.params["uid"] != "7" {
            return Say::json(json!({"code": 200, "more": false, "playlist": [
                {"id": 12, "name": "Theirs", "userId": 8},
                {"id": 13, "name": "Likes", "userId": 8, "specialType": 5},
            ]}));
        }
        Say::json(json!({"code": 200, "more": false, "playlist": [
            {"id": 12, "name": "Theirs", "userId": 8, "creator": {"userId": 8, "nickname": "o"},
             "subscribed": true, "trackCount": 2, "specialType": 5, "tracks": null},
            {"id": 10, "name": "Liked", "userId": 7, "creator": null, "subscribed": false,
             "trackCount": 3, "cloudTrackCount": 1, "specialType": 5, "privacy": 0},
            {"id": 11, "name": "Mine", "userId": 7, "subscribed": null, "privacy": 10},
        ]}))
    });
}

fn ok() -> Say {
    Say::json(json!({"code": 200}))
}

#[test]
fn small_changes_say_what_they_change() {
    let bench = Bench::signed_in();
    let api = &bench.api;
    let check = |path: &str, sent: &str, change: &dyn Fn() -> Answer<()>| {
        bench.service.say(path, ok());
        assert_eq!(block_on(change()), Ok(()), "{path}");
        let asked = bench.service.last(path).business();
        let asked = asked.as_object().expect("parameters").iter();
        let mut asked: Vec<String> = asked
            .filter(|(name, _)| *name != "checkToken")
            .map(|(name, value)| format!("{name}={}", value.as_str().expect("text")))
            .collect();
        asked.sort_unstable();
        assert_eq!(asked.join(" "), sent, "{path}");
    };
    for on in [true, false] {
        let either = |yes, no| if on { yes } else { no };
        let like = format!("like={on} trackId=1 userid=7");
        check("/api/song/like", &like, &|| api.set_liked(SongId(1), on));
        let path = either("/api/album/sub", "/api/album/unsub");
        check(path, "id=6", &|| api.set_album_saved(AlbumId(6), on));
        let path = either("/api/djradio/sub", "/api/djradio/unsub");
        check(path, "id=4", &|| {
            api.set_podcast_subscribed(PodcastId(4), on)
        });
        let path = either("/api/artist/sub", "/api/artist/unsub");
        let sent = either("artistId=5", "artistIds=[5]");
        check(path, sent, &|| api.set_artist_followed(ArtistId(5), on));
        let path = either("/api/user/follow/9", "/api/user/delfollow/9");
        check(path, "", &|| api.set_user_followed(UserId(9), on));
        let path = either("/api/resource/like", "/api/resource/unlike");
        check(path, "threadId=A_DJ_1_5", &|| {
            api.set_episode_liked(EpisodeId(5), on)
        });
        let (song, id) = (Thread::Song(SongId(1)), CommentId(2));
        let path = either("/api/v1/comment/like", "/api/v1/comment/unlike");
        let sent = "commentId=2 threadId=R_SO_4_1";
        check(path, sent, &|| api.set_comment_liked(song, id, on));
    }
    for (thread, name) in [
        (Thread::Album(AlbumId(3)), "R_AL_3_3"),
        (Thread::Playlist(PlaylistId(3)), "A_PL_0_3"),
        (Thread::Podcast(PodcastId(3)), "A_DR_14_3"),
    ] {
        let sent = format!("commentId=2 threadId={name}");
        let path = "/api/resource/comments/delete";
        check(path, &sent, &|| api.delete_comment(thread, CommentId(2)));
    }
    let path = "/api/playlist/update/privacy";
    check(path, "id=11 privacy=0", &|| {
        api.publish_playlist(PlaylistId(11))
    });

    // Some changes are confirmed with 201. For others, that code means failure.
    let done = Say::json(json!({"code": 201}));
    bench.service.say("/api/artist/sub", done.clone());
    bench.service.say("/api/artist/unsub", done);
    let follow = |on| block_on(api.set_artist_followed(ArtistId(5), on));
    assert_eq!(follow(true), Ok(()));
    let error = follow(false).expect_err("still followed");
    assert_eq!(error.kind, ErrorKind::Refused);
}

#[test]
fn the_lists_are_asked_for_once_for_everybody() {
    let bench = Bench::signed_in();
    let answers: Vec<_> = (0..6).map(|_| bench.api.liked_songs()).collect();
    for answer in answers {
        assert_eq!(block_on(answer), Ok([1, 2, 3, 4].map(SongId).to_vec()));
    }
    assert_eq!(bench.service.count("/api/user/playlist"), 1);
}

#[test]
fn playlists_without_end_come_to_one() {
    let bench = Bench::signed_in();
    let page = json!({"code": 200, "more": true, "playlist": [{"id": 1, "name": "again"}]});
    bench.service.say("/api/user/playlist", Say::json(page));
    let lists = block_on(bench.api.my_playlists()).expect("playlists");
    assert_eq!(lists.len(), 1);
    assert_eq!(bench.service.count("/api/user/playlist"), 2);
}

#[test]
fn a_new_playlist_is_there_whatever_the_answer_looks_like() {
    let bench = Bench::signed_in();
    block_on(bench.api.my_playlists()).expect("playlists");
    let path = "/api/playlist/create";
    let create = || {
        let new = NewPlaylist {
            title: "New".into(),
            private: true,
        };
        block_on(bench.api.create_playlist(new))
    };
    // After an error, the playlist would be created twice.
    for reply in [
        json!({"code": 200, "id": "20", "message": 0, "msg": {}}),
        json!({"code": 200, "id": 20, "playlist": 1}),
    ] {
        bench.service.say(path, Say::json(reply));
        let list = create().expect("a playlist");
        assert_eq!((list.id.0, &*list.title, list.private), (20, "New", true));
    }
    assert_eq!(
        bench.service.last(path).business(),
        json!({"uid": "7", "name": "New", "privacy": "10", "checkToken": ""})
    );
    // The account's own playlists have a separate endpoint.
    block_on(bench.api.playlist(PlaylistId(20))).expect("a playlist");
    assert_eq!(bench.service.count("/api/v6/playlist/detail"), 1);

    bench.service.say(path, Say::json(json!({"code": 521})));
    let error = create().expect_err("no phone");
    assert_eq!(error.kind, ErrorKind::PhoneNeeded);
}

#[test]
fn an_edit_is_done_when_all_its_parts_are() {
    let bench = Bench::signed_in();
    let path = "/api/batch";
    let (name, tags) = ("/api/playlist/update/name", "/api/playlist/tags/update");
    // Fields that are not set stay unchanged.
    let edit = || {
        let edit = PlaylistEdit {
            title: Some("A \"b\"".into()),
            description: None,
            tags: Some(vec!["x".into(), "y".into()]),
        };
        block_on(bench.api.edit_playlist(PlaylistId(11), edit))
    };
    let done = json!({"code": 200});
    let all = json!({"code": 200, name: done, tags: done});
    bench.service.say(path, Say::json(all));
    assert_eq!(edit(), Ok(()));
    assert_eq!(
        bench.service.last(path).business(),
        json!({
            name: r#"{"id":"11","name":"A \"b\""}"#,
            tags: r#"{"id":"11","tags":"x;y"}"#,
        })
    );

    let failed = json!({"code": 400, "msg": "too long"});
    let part = json!({"code": 200, name: done, tags: failed});
    bench.service.say(path, Say::json(part));
    let error = edit().expect_err("a part failed");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(error.notice.as_deref(), Some("too long"));

    bench.service.say(path, ok());
    assert_eq!(edit().expect_err("no answer").kind, ErrorKind::Protocol);
}

#[test]
fn songs_go_in_and_out_and_change_places() {
    let bench = Bench::signed_in();
    let path = "/api/v1/playlist/manipulate/tracks";
    bench.service.say(path, ok());
    let there = json!({"id": 11, "trackIds": [{"id": 1}, {"id": "2"}]});
    let reply = json!({"code": 200, "playlist": there});
    let detail = "/api/v6/playlist/detail";
    bench.service.say(detail, Say::json(reply));
    let (api, list) = (&bench.api, PlaylistId(11));
    let songs = || vec![SongId(2), SongId(1)];
    let sent = |answer, change: &str| {
        assert_eq!(block_on(answer), Ok(()));
        let sent = bench.service.last(path).business();
        assert_eq!((&sent["op"], &sent["pid"]), (&json!(change), &json!("11")));
        sent["trackIds"].clone()
    };
    // The last song that the service adds becomes the first one.
    let added = sent(api.add_to_playlist(list, songs()), "add");
    assert_eq!(added, r#"["1","2"]"#);
    let removed = sent(api.remove_from_playlist(list, songs()), "del");
    assert_eq!(removed, r#"["2","1"]"#);
    let ordered = sent(api.order_playlist(list, songs()), "update");
    assert_eq!(ordered, r#"["2","1"]"#);

    bench.service.say(path, Say::json(json!({"code": 502})));
    let error = block_on(api.add_to_playlist(list, songs())).expect_err("in it");
    assert_eq!(error.kind, ErrorKind::Duplicate);
}

#[test]
fn a_list_is_the_accounts_until_it_is_given_up() {
    let bench = Bench::signed_in();
    let kind = |id| {
        let list = block_on(bench.api.playlist(PlaylistId(id))).expect("a playlist");
        list.summary.kind
    };
    let (subscribe, leave) = ("/api/playlist/subscribe", "/api/playlist/unsubscribe");
    let delete = "/api/playlist/delete";
    for path in [subscribe, leave, delete] {
        bench.service.say(path, ok());
    }

    assert_eq!(kind(30), PlaylistKind::Other);
    for (on, path, then) in [
        (true, subscribe, PlaylistKind::Subscribed),
        (false, leave, PlaylistKind::Other),
    ] {
        let answer = bench.api.set_playlist_subscribed(PlaylistId(30), on);
        assert_eq!(block_on(answer), Ok(()));
        assert_eq!(bench.service.last(path).params["id"], "30");
        assert_eq!(kind(30), then);
    }

    assert_eq!(kind(11), PlaylistKind::Own);
    assert_eq!(block_on(bench.api.delete_playlist(PlaylistId(11))), Ok(()));
    let sent = bench.service.last(delete).business();
    assert_eq!(sent, json!({"pid": "11"}));
    assert_eq!(kind(11), PlaylistKind::Other);
    assert_eq!(bench.service.count("/api/user/playlist"), 1);
}

#[test]
fn followed_artists_do_not_go_round_in_circles() {
    let bench = Bench::signed_in();
    let path = "/api/user/follow/users/mixed/get/v2";
    let reply = json!({"code": 200, "data": {
        "records": [
            {"artistInfo": {"id": 5, "name": "A"}, "userProfile": null},
            {"artistInfo": null, "userProfile": {"userId": 8}},
        ],
        "page": {"cursor": "19", "more": true},
    }});
    bench.service.say(path, Say::json(reply));
    let first = block_on(bench.api.followed_artists(None)).expect("artists");
    assert_eq!(first.items.len(), 1);
    // Following the same cursor again would never end.
    let second = block_on(bench.api.followed_artists(first.next)).expect("artists");
    let asked = bench.service.last(path).business();
    assert_eq!(asked["page"], r#"{"size":19,"cursor":"19"}"#);
    assert_eq!(second.next, None);
}

#[test]
fn a_cover_goes_to_the_storage_first() {
    let refused = Arc::new(AtomicBool::new(false));
    let refusing = refused.clone();
    let storage = Listener::start(move |request| {
        let refusing = refusing.load(Relaxed);
        let reply = if !request.target.contains("/nosup-hz1.127.net/") {
            let code = if refusing { 400 } else { 200 };
            json!({"code": code, "message": "words", "result": {
                "bucket": "b", "objectKey": "o/k", "token": "t", "docId": "77", "outerUrl": "o",
            }})
        } else {
            json!({"requestId": "r", "offset": 4, "context": "c", "callbackRetMsg": ""})
        };
        Say::Bytes(reply.to_string().into_bytes())
    });
    let bench = Bench::with_files(&storage);
    bench.sign_in();
    let path = "/api/playlist/cover/update";
    let reply = json!({"code": 200, "url": "https://p/new.jpg"});
    bench.service.say(path, Say::json(reply));
    let set = |bench: &Bench| {
        let picture = Bytes::from_static(b"jpeg");
        block_on(bench.api.set_playlist_cover(PlaylistId(11), picture))
    };
    let cover = set(&bench).expect("a cover");
    assert_eq!(cover, Artwork::Remote("https://p/new.jpg".into()));
    assert_eq!(
        bench.service.last(path).business(),
        json!({"id": "11", "coverImgId": "77"})
    );
    let seen = storage.seen();
    let [place, piece] = &seen[..] else {
        panic!("{} requests", seen.len());
    };
    assert!(place.cookie().contains("MUSIC_U="));
    assert_eq!(
        (piece.header("x-nos-token"), &piece.body[..]),
        ("t", &b"jpeg"[..])
    );
    assert!(
        piece.cookie().is_empty(),
        "the storage must not get any cookies"
    );

    refused.store(true, Relaxed);
    let error = set(&bench).expect_err("refused");
    assert_eq!(error.notice.as_deref(), Some("words"));
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn an_order_has_to_have_every_song() {
    let bench = Bench::signed_in();
    let path = "/api/v1/playlist/manipulate/tracks";
    bench.service.say(path, ok());
    let order = |there: Value, songs: &[u64]| {
        let reply = json!({"code": 200, "playlist": {"id": 11, "trackIds": there}});
        bench
            .service
            .say("/api/v6/playlist/detail", Say::json(reply));
        let songs = songs.iter().copied().map(SongId).collect();
        block_on(bench.api.order_playlist(PlaylistId(11), songs))
    };
    let three = || json!([{"id": 1}, {"id": 2}, {"id": 3}]);
    for songs in [&[3, 1][..], &[3, 2, 1, 4], &[3, 2, 2], &[]] {
        let error = order(three(), songs).expect_err("not all of them");
        assert_eq!(error.kind, ErrorKind::Outdated);
    }
    for there in [json!([{"id": 1}, {"id": "?"}]), json!(null)] {
        let error = order(there, &[1]).expect_err("the songs are not known");
        assert_eq!(error.kind, ErrorKind::Protocol);
    }
    assert_eq!(bench.service.count(path), 0);
    assert_eq!(order(three(), &[3, 1, 2]), Ok(()));
}

#[test]
fn only_a_list_of_ones_own_making_is_changed_as_a_whole() {
    let bench = Bench::signed_in();
    let api = &bench.api;
    let edit = PlaylistEdit {
        title: Some("t".into()),
        ..PlaylistEdit::default()
    };
    // The liked songs, a subscribed playlist, and a playlist that is unrelated
    // to the account.
    for id in [10, 12, 30].map(PlaylistId) {
        let cover = api.set_playlist_cover(id, Bytes::from_static(b"jpeg"));
        for refused in [
            block_on(api.edit_playlist(id, edit.clone())).err(),
            block_on(api.publish_playlist(id)).err(),
            block_on(api.delete_playlist(id)).err(),
            block_on(cover).err(),
        ] {
            assert_eq!(refused.expect("refused").kind, ErrorKind::Refused);
        }
    }
    for path in [
        "/api/batch",
        "/api/playlist/update/privacy",
        "/api/playlist/delete",
        "/api/playlist/cover/update",
    ] {
        assert_eq!(bench.service.count(path), 0);
    }
}

#[test]
fn a_list_made_on_another_device_is_ones_own() {
    let bench = Bench::signed_in();
    block_on(bench.api.my_playlists()).expect("playlists");
    let list = json!({"id": 40, "name": "Phone", "userId": "7", "specialType": "0"});
    let reply = json!({"code": 200, "playlist": list});
    bench
        .service
        .say("/api/playlist/v4/detail", Say::json(reply));
    let list = json!({"id": 40, "name": "Phone", "userId": 7, "trackIds": [{"id": 1}]});
    let own = "/api/v6/playlist/detail";
    bench
        .service
        .say(own, Say::json(json!({"code": 200, "playlist": list})));
    let list = block_on(bench.api.playlist(PlaylistId(40))).expect("a playlist");
    assert_eq!(
        (list.summary.kind, list.entries.len()),
        (PlaylistKind::Own, 1)
    );

    // The account's own playlist is never shown with parts missing.
    for (field, value) in [
        ("trackIds", json!([{"id": 1}, {"id": null}])),
        ("trackIds", json!(null)),
        ("description", json!(5)),
        ("tags", json!([{}])),
    ] {
        let mut list = json!({"id": 40, "name": "Phone", "userId": 7, "trackIds": []});
        list[field] = value;
        bench
            .service
            .say(own, Say::json(json!({"code": 200, "playlist": list})));
        let error = block_on(bench.api.playlist(PlaylistId(40))).expect_err("a part is missing");
        assert_eq!(error.kind, ErrorKind::Protocol, "{field}");
    }
}
