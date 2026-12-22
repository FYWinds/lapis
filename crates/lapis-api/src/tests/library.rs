//! What the account collected and what it played.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering::Relaxed},
};

use bytes::Bytes;
use lapis_model::{
    AlbumId, ArtistId, Artwork, Catalog, DeviceKind, ErrorKind, LastRank, Library, NewPlaylist,
    PlaylistEdit, PlaylistId, PlaylistKind, SongId, TrackEntry,
};
use serde_json::json;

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

#[test]
fn liked_songs_are_the_entries_of_their_playlist() {
    let bench = Bench::signed_in();
    let ids = [1, 2, 3, 4].map(SongId).to_vec();
    assert_eq!(block_on(bench.api.liked_songs()), Ok(ids.clone()));
    let seen = bench.service.seen();
    let request = seen.last().expect("a request");
    assert_eq!(
        request.business(),
        json!({"id": "10", "n": "0", "newStyle": "true", "checkToken": ""})
    );
    // The lists are known by now.
    assert_eq!(block_on(bench.api.liked_songs()), Ok(ids));
    assert_eq!(bench.service.count("/api/user/playlist"), 1);

    let none = json!({"code": 200, "more": false, "playlist": []});
    bench.service.say("/api/user/playlist", Say::json(none));
    block_on(bench.api.my_playlists()).expect("no playlists");
    assert_eq!(block_on(bench.api.liked_songs()), Ok(Vec::new()));

    let bench = Bench::new();
    let error = block_on(bench.api.liked_songs()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn the_lists_are_asked_for_once_for_everybody() {
    let bench = Bench::signed_in();
    let answers: Vec<_> = (0..6).map(|_| bench.api.liked_songs()).collect();
    for answer in answers {
        block_on(answer).expect("songs");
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

const OK: i64 = 200;

fn ok() -> Say {
    Say::json(json!({"code": OK}))
}

#[test]
fn liking_a_song_names_the_user() {
    let bench = Bench::signed_in();
    let path = "/api/song/like";
    bench.service.say(path, ok());
    for liked in [true, false] {
        assert_eq!(block_on(bench.api.set_liked(SongId(1), liked)), Ok(()));
        assert_eq!(
            bench.service.last(path).business(),
            json!({"trackId": "1", "userid": "7", "like": liked.to_string(), "checkToken": ""})
        );
    }
    let refusal = json!({"code": 512, "msg": "words"});
    bench.service.say(path, Say::json(refusal));
    let error = block_on(bench.api.set_liked(SongId(1), true)).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(error.notice.as_deref(), Some("words"));
}

#[test]
fn a_new_playlist_is_known_as_ones_own() {
    let bench = Bench::signed_in();
    block_on(bench.api.my_playlists()).expect("playlists");
    let path = "/api/playlist/create";
    let made = json!({"id": 20, "name": "New", "userId": 7, "privacy": 10});
    bench.service.say(
        path,
        Say::json(json!({"code": 200, "id": 20, "playlist": made})),
    );
    let new = |private| NewPlaylist {
        title: "New".into(),
        private,
    };
    let list = block_on(bench.api.create_playlist(new(true))).expect("a playlist");
    assert_eq!((list.id.0, list.kind), (20, PlaylistKind::Own));
    assert!(list.private);
    assert_eq!(
        bench.service.last(path).business(),
        json!({"uid": "7", "name": "New", "privacy": "10", "checkToken": ""})
    );
    // One's own come from an endpoint of their own.
    let own = "/api/v6/playlist/detail";
    block_on(bench.api.playlist(PlaylistId(20))).expect("a playlist");
    assert_eq!(bench.service.last(own).params["id"], "20");

    // It was made even if the answer has little to say about it.
    for reply in [
        json!({"code": 200, "id": 21}),
        json!({"code": 200, "id": 21, "playlist": 1}),
    ] {
        bench.service.say(path, Say::json(reply));
        let list = block_on(bench.api.create_playlist(new(false))).expect("a playlist");
        assert_eq!((list.id.0, &*list.title, list.private), (21, "New", false));
        assert_eq!(bench.service.last(path).params["privacy"], "0");
    }

    bench.service.say(path, Say::json(json!({"code": 521})));
    let error = block_on(bench.api.create_playlist(new(true))).expect_err("no phone");
    assert_eq!(error.kind, ErrorKind::PhoneNeeded);
}

#[test]
fn an_edit_is_done_when_all_its_parts_are() {
    let bench = Bench::signed_in();
    let path = "/api/batch";
    let (name, tags, words) = (
        "/api/playlist/update/name",
        "/api/playlist/tags/update",
        "/api/playlist/desc/update",
    );
    let edit = || {
        let edit = PlaylistEdit {
            title: Some("A \"b\"".into()),
            description: Some("".into()),
            tags: Some(vec!["x".into(), "y".into()]),
        };
        block_on(bench.api.edit_playlist(PlaylistId(11), edit))
    };
    let done = json!({"code": 200});
    let all = json!({"code": 200, name: done, tags: done, words: done});
    bench.service.say(path, Say::json(all));
    assert_eq!(edit(), Ok(()));
    assert_eq!(
        bench.service.last(path).business(),
        json!({
            name: r#"{"id":"11","name":"A \"b\""}"#,
            tags: r#"{"id":"11","tags":"x;y"}"#,
            words: r#"{"id":"11","desc":""}"#,
        })
    );

    let failed = json!({"code": 400, "msg": "too long"});
    let part = json!({"code": 200, name: done, tags: failed, words: done});
    bench.service.say(path, Say::json(part));
    let error = edit().expect_err("a part failed");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(error.notice.as_deref(), Some("too long"));
    assert!(error.detail.contains(tags));

    bench.service.say(path, ok());
    assert_eq!(edit().expect_err("no answer").kind, ErrorKind::Protocol);

    // What is not mentioned stays as it is.
    let edit = |edit| block_on(bench.api.edit_playlist(PlaylistId(11), edit));
    bench
        .service
        .say(path, Say::json(json!({"code": 200, words: done})));
    let only_words = PlaylistEdit {
        description: Some("w".into()),
        ..PlaylistEdit::default()
    };
    assert_eq!(edit(only_words), Ok(()));
    let expected = json!({words: r#"{"id":"11","desc":"w"}"#});
    assert_eq!(bench.service.last(path).business(), expected);
    let sent = bench.service.seen().len();
    assert_eq!(edit(PlaylistEdit::default()), Ok(()));
    assert_eq!(bench.service.seen().len(), sent);
}

#[test]
fn songs_go_in_and_out_and_change_places() {
    let bench = Bench::signed_in();
    let path = "/api/v1/playlist/manipulate/tracks";
    bench.service.say(path, ok());
    let list = PlaylistId(11);
    let songs = || vec![SongId(2), SongId(1)];
    let there = json!({"id": 11, "trackIds": [{"id": 1}, {"id": "2"}]});
    let detail = "/api/v6/playlist/detail";
    bench
        .service
        .say(detail, Say::json(json!({"code": 200, "playlist": there})));
    let api = &bench.api;
    // What the service adds last comes first.
    for (answer, change, sent) in [
        (api.add_to_playlist(list, songs()), "add", r#"["1","2"]"#),
        (
            api.remove_from_playlist(list, songs()),
            "del",
            r#"["2","1"]"#,
        ),
        (api.order_playlist(list, songs()), "update", r#"["2","1"]"#),
    ] {
        assert_eq!(block_on(answer), Ok(()));
        // They may have been sent in any order.
        let expected = json!({
            "op": change, "pid": "11", "trackIds": sent, "checkToken": "",
        });
        let seen = bench.service.seen();
        assert!(seen.iter().any(|request| request.business() == expected));
    }
    let sent = bench.service.count(path);
    assert_eq!(block_on(api.add_to_playlist(list, Vec::new())), Ok(()));
    assert_eq!(bench.service.count(path), sent);

    bench.service.say(path, Say::json(json!({"code": 502})));
    let error = block_on(api.add_to_playlist(list, songs())).expect_err("in it");
    assert_eq!(error.kind, ErrorKind::Duplicate);
}

#[test]
fn a_list_is_the_accounts_until_it_is_given_up() {
    let bench = Bench::signed_in();
    block_on(bench.api.my_playlists()).expect("playlists");
    let kind = |id| {
        let list = block_on(bench.api.playlist(PlaylistId(id))).expect("a playlist");
        list.summary.kind
    };
    for path in [
        "/api/playlist/subscribe",
        "/api/playlist/unsubscribe",
        "/api/playlist/delete",
        "/api/playlist/update/privacy",
    ] {
        bench.service.say(path, ok());
    }

    assert_eq!(kind(30), PlaylistKind::Other);
    let subscribe = |on| block_on(bench.api.set_playlist_subscribed(PlaylistId(30), on));
    assert_eq!(subscribe(true), Ok(()));
    assert_eq!(
        bench.service.last("/api/playlist/subscribe").business(),
        json!({"id": "30", "checkToken": ""})
    );
    assert_eq!(kind(30), PlaylistKind::Subscribed);
    assert_eq!(subscribe(false), Ok(()));
    assert_eq!(
        bench.service.last("/api/playlist/unsubscribe").business(),
        json!({"id": "30"})
    );
    assert_eq!(kind(30), PlaylistKind::Other);

    assert_eq!(block_on(bench.api.publish_playlist(PlaylistId(11))), Ok(()));
    assert_eq!(
        bench
            .service
            .last("/api/playlist/update/privacy")
            .business(),
        json!({"id": "11", "privacy": "0"})
    );

    assert_eq!(kind(11), PlaylistKind::Own);
    assert_eq!(block_on(bench.api.delete_playlist(PlaylistId(11))), Ok(()));
    assert_eq!(
        bench.service.last("/api/playlist/delete").business(),
        json!({"pid": "11"})
    );
    assert_eq!(kind(11), PlaylistKind::Other);
    assert_eq!(bench.service.count("/api/user/playlist"), 1);

    // What was turned down has changed nothing.
    let refused = Say::json(json!({"code": 400}));
    bench.service.say("/api/playlist/delete", refused);
    block_on(bench.api.delete_playlist(PlaylistId(10))).expect_err("refused");
    assert_eq!(kind(10), PlaylistKind::Liked);
}

#[test]
fn tags_stand_in_the_groups_of_the_service() {
    let bench = Bench::new();
    let path = "/api/playlist/tags";
    let reply = json!({
        "code": 200,
        "categories": {"10": "Mood", "2": "Style", "3": "Empty"},
        "tags": [
            {"name": "calm", "category": 10}, {"name": "folk", "category": 2, "hot": true},
            {"name": null}, {"name": "rock", "category": 2}, {"name": "lost", "category": 9},
        ],
    });
    bench.service.say(path, Say::json(reply));
    let groups = block_on(bench.api.playlist_tags()).expect("tags");
    let read: Vec<(&str, Vec<&str>)> = groups
        .iter()
        .map(|group| (&*group.name, group.tags.iter().map(|tag| &**tag).collect()))
        .collect();
    assert_eq!(
        read,
        [("Style", vec!["folk", "rock"]), ("Mood", vec!["calm"])]
    );
    bench.service.say(path, Say::json(json!({"code": 500})));
    block_on(bench.api.playlist_tags()).expect_err("broken");
}

#[test]
fn song_tags_come_with_their_songs() {
    let bench = Bench::signed_in();
    let path = "/api/star/song/filter/tag/list";
    let reply = json!({"code": 200, "data": {
        "tagList": [
            {"category": "a", "categoryName": "Language", "tags": ["one", "two", "three"]},
            {"category": "b", "categoryName": "Style", "tags": null},
        ],
        "tagSongMapping": {"two": [2, 1], "one": [1], "three": []},
    }});
    bench.service.say(path, Say::json(reply));
    let entry = |id, added_at| TrackEntry {
        song: SongId(id),
        added_at,
        last_rank: LastRank::Unknown,
    };
    let entries = [entry(1, Some(1000)), entry(2, None)];
    let groups = block_on(bench.api.song_tags(entries.into())).expect("tags");
    assert_eq!(groups.len(), 1);
    let tags: Vec<(&str, usize)> = groups[0]
        .tags
        .iter()
        .map(|tag| (&*tag.name, tag.songs.len()))
        .collect();
    assert_eq!(tags, [("one", 1), ("two", 2)]);
    assert_eq!(
        bench.service.last(path).business(),
        json!({"trackIds": r#"[{"id":1,"at":1000},{"id":2,"at":0}]"#})
    );

    bench.service.say(path, ok());
    let groups = block_on(bench.api.song_tags(entries.into()));
    assert_eq!(groups, Ok(Vec::new()));
    let sent = bench.service.count(path);
    assert_eq!(block_on(bench.api.song_tags([].into())), Ok(Vec::new()));
    assert_eq!(bench.service.count(path), sent);
}

#[test]
fn recent_songs_are_looked_up_again() {
    let bench = Bench::signed_in();
    let path = "/api/play-record/song/list";
    let reply = json!({"code": 200, "data": {"total": 4, "list": [
        {"resourceId": "1002", "playTime": 30, "data": {"id": 1002},
         "multiTerminalInfo": {"os": "iphone"}},
        {"resourceId": "1100", "playTime": 20},
        {"resourceId": "?", "playTime": 15},
        {"resourceId": 1001, "playTime": 10, "multiTerminalInfo": "?"},
    ]}});
    bench.service.say(path, Say::json(reply));
    let songs = block_on(bench.api.recent_songs()).expect("songs");
    let read: Vec<_> = songs
        .iter()
        .map(|played| (played.item.id.0, played.at, played.device))
        .collect();
    // The service has lost one of them.
    assert_eq!(
        read,
        [(1002, 30, Some(DeviceKind::Phone)), (1001, 10, None)]
    );
    assert_eq!(bench.service.last(path).business(), json!({"limit": "300"}));

    let bench = Bench::new();
    let error = block_on(bench.api.recent_songs()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn other_things_were_played_too() {
    let bench = Bench::signed_in();
    let recent = |path: &str, record: serde_json::Value| {
        let played = json!({"resourceId": "10", "playTime": 5, "os": "ipad", "data": record});
        let list = json!([played, {"resourceId": "3", "playTime": 4, "data": null}]);
        let reply = json!({"code": 200, "data": {"list": list}});
        bench.service.say(path, Say::json(reply));
    };

    let path = "/api/play-record/playlist/list";
    recent(
        path,
        json!({"id": 10, "name": "Liked", "creator": {"userId": 7}}),
    );
    let lists = block_on(bench.api.recent_playlists()).expect("playlists");
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].item.kind, PlaylistKind::Liked);
    assert_eq!(
        (lists[0].at, lists[0].device),
        (5, Some(DeviceKind::Tablet))
    );
    assert_eq!(bench.service.last(path).business(), json!({"limit": "100"}));

    let path = "/api/play-record/album/list";
    recent(path, json!({"id": 6, "name": "B"}));
    let albums = block_on(bench.api.recent_albums()).expect("albums");
    assert_eq!((albums.len(), &*albums[0].item.title), (1, "B"));

    let path = "/api/play-record/djradio/list";
    recent(path, json!({"id": 40, "name": "Talk"}));
    let podcasts = block_on(bench.api.recent_podcasts()).expect("podcasts");
    assert_eq!((podcasts.len(), &*podcasts[0].item.title), (1, "Talk"));
    assert_eq!(
        bench.service.last(path).business(),
        json!({"filterVoiceBook": "true"})
    );

    let path = "/api/play-record/voice/list";
    recent(
        path,
        json!({"commentCount": 0, "icon": null, "replaceName": null, "pubDJProgramData":
            {"id": 41, "name": "First", "songs": null, "serialNum": 1_700_000_000_000_u64,
             "radio": {"id": 40, "name": "Talk", "dj": null, "extProperties": {"subed": false}}}}),
    );
    let episodes = block_on(bench.api.recent_episodes()).expect("episodes");
    assert_eq!((episodes.len(), &*episodes[0].item.title), (1, "First"));
    let podcast = &episodes[0].item.podcast;
    assert_eq!((podcast.id.0, &*podcast.title), (40, "Talk"));
    assert_eq!(bench.service.last(path).business(), json!({"7": ""}));

    recent(path, json!({"id": 41, "name": "not in its place"}));
    let error = block_on(bench.api.recent_episodes()).expect_err("unreadable");
    assert_eq!(error.kind, ErrorKind::Protocol);
}

#[test]
fn collected_albums_come_in_pieces() {
    let bench = Bench::signed_in();
    let path = "/api/album/sublist";
    let reply = json!({"code": 200, "count": 3, "hasMore": true, "data": [
        {"id": 6, "name": "B", "artists": [{"id": 5, "name": "A"}]}, {"name": "no number"},
    ]});
    bench.service.say(path, Say::json(reply));
    let page = block_on(bench.api.saved_albums(None)).expect("albums");
    assert_eq!((page.items.len(), page.total), (1, Some(3)));
    assert_eq!(
        bench.service.last(path).business(),
        json!({"limit": "50", "offset": "0", "total": "true"})
    );
    block_on(bench.api.saved_albums(page.next)).expect("albums");
    assert_eq!(bench.service.last(path).params["offset"], "2");

    for (saved, path) in [(true, "/api/album/sub"), (false, "/api/album/unsub")] {
        bench.service.say(path, ok());
        let answer = block_on(bench.api.set_album_saved(AlbumId(6), saved));
        assert_eq!(answer, Ok(()));
        assert_eq!(bench.service.last(path).business(), json!({"id": "6"}));
    }
}

#[test]
fn followed_artists_come_without_other_people() {
    let bench = Bench::signed_in();
    let path = "/api/user/follow/users/mixed/get/v2";
    let page = |cursor: &str| {
        Say::json(json!({"code": 200, "data": {
            "records": [
                {"artistInfo": {"id": 5, "name": "A", "albumSize": 3}, "userProfile": null},
                {"artistInfo": null, "userProfile": {"userId": 8}},
                {"artistInfo": {"id": null, "name": "nobody"}},
            ],
            "page": {"cursor": cursor, "more": true, "size": 19},
        }}))
    };
    bench.service.say(path, page("19"));
    let first = block_on(bench.api.followed_artists(None)).expect("artists");
    assert_eq!(first.items.len(), 1);
    assert_eq!(
        (&*first.items[0].name, first.items[0].album_count),
        ("A", 3)
    );
    let asked = bench.service.last(path).business();
    assert_eq!(asked["page"], r#"{"size":19,"cursor":"0"}"#);
    assert_eq!(
        (&asked["scene"], &asked["authority"]),
        (&json!("1"), &json!("false"))
    );

    // The same place again would never end.
    let second = block_on(bench.api.followed_artists(first.next)).expect("artists");
    let asked = bench.service.last(path).business();
    assert_eq!(asked["page"], r#"{"size":19,"cursor":"19"}"#);
    assert_eq!(second.next, None);

    let follow = "/api/artist/sub";
    bench.service.say(follow, Say::json(json!({"code": 201})));
    let answer = block_on(bench.api.set_artist_followed(ArtistId(5), true));
    assert_eq!(answer, Ok(()));
    assert_eq!(
        bench.service.last(follow).business(),
        json!({"artistId": "5", "checkToken": ""})
    );
    let leave = "/api/artist/unsub";
    bench.service.say(leave, Say::json(json!({"code": 400})));
    let error = block_on(bench.api.set_artist_followed(ArtistId(5), false)).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(
        bench.service.last(leave).business(),
        json!({"artistIds": "[5]"})
    );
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
    assert!(place.target.contains("/music.163.com/api/nos/token/alloc?"));
    assert!(place.target.contains("type=image&bucket=yyimgs"));
    assert!(place.cookie().contains("MUSIC_U="));
    assert!(piece.target.contains("offset=0&complete=true"));
    assert_eq!(piece.header("x-nos-token"), "t");
    assert_eq!(piece.header("content-type"), "image/jpeg");
    assert_eq!(piece.header("content-md5").len(), 32);
    assert!(
        piece.cookie().is_empty(),
        "the storage is no place for them"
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
    let order = |there: serde_json::Value, songs: &[u64]| {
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
        let error = order(there, &[1]).expect_err("nobody can tell");
        assert_eq!(error.kind, ErrorKind::Protocol);
    }
    assert_eq!(bench.service.count(path), 0);
    assert_eq!(order(three(), &[3, 1, 2]), Ok(()));
}

#[test]
fn only_a_list_of_ones_own_making_is_changed_as_a_whole() {
    let bench = Bench::signed_in();
    let mut asked = 0;
    for (id, refused) in [(10, true), (12, true), (30, true), (11, false)] {
        let (api, id) = (&bench.api, PlaylistId(id));
        let edit = PlaylistEdit {
            title: Some("t".into()),
            ..PlaylistEdit::default()
        };
        let changes: [(&str, &dyn Fn() -> _); 3] = [
            ("/api/batch", &|| api.edit_playlist(id, edit.clone())),
            ("/api/playlist/update/privacy", &|| api.publish_playlist(id)),
            ("/api/playlist/delete", &|| api.delete_playlist(id)),
        ];
        for (path, change) in changes {
            let done = json!({"code": 200, "/api/playlist/update/name": {"code": 200}});
            bench.service.say(path, Say::json(done));
            let answer = block_on(change()).map_err(|error| error.kind);
            assert_eq!(
                answer,
                if refused {
                    Err(ErrorKind::Refused)
                } else {
                    Ok(())
                }
            );
            asked += usize::from(!refused);
            let count = |path| bench.service.count(path);
            let all = count("/api/batch")
                + count("/api/playlist/update/privacy")
                + count("/api/playlist/delete");
            assert_eq!(all, asked, "{path} {id}");
        }
        if refused {
            let error = block_on(api.set_playlist_cover(id, Bytes::from_static(b"jpeg")));
            assert_eq!(error.expect_err("refused").kind, ErrorKind::Refused);
        }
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

    // Something of one's own that cannot be read whole is not shown shorter.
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

#[test]
fn a_change_that_was_made_is_not_reported_as_failed() {
    let bench = Bench::signed_in();
    let reply = json!({"code": 200, "id": "20", "message": 0, "msg": {}});
    bench.service.say("/api/playlist/create", Say::json(reply));
    let new = NewPlaylist {
        title: "New".into(),
        private: true,
    };
    let list = block_on(bench.api.create_playlist(new)).expect("a playlist");
    assert_eq!(list.id, PlaylistId(20));

    let leave = "/api/artist/unsub";
    bench.service.say(leave, Say::json(json!({"code": 201})));
    let error = block_on(bench.api.set_artist_followed(ArtistId(5), false));
    assert_eq!(error.expect_err("only 200 is").kind, ErrorKind::Refused);
}
