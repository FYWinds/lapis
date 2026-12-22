//! Looking at answers nobody has described yet.

use std::time::{Duration, Instant};

use lapis_model::{AlbumId, Catalog, ErrorKind, Library};
use serde_json::json;

use super::{Bench, block_on, server::Say};
use crate::probe::{Answers, alarm, code, fill, is_read, references, shape};

#[test]
fn only_known_reads_are_let_through() {
    for path in [
        "/api/song/like",
        "/api/playlist/subscribe",
        "/api/playlist/unsubscribe",
        "/api/v1/playlist/manipulate/tracks",
        "/api/playlist/create",
        "/api/playlist/delete",
        "/api/cloud/del",
        "/api/playlist/update/playcount",
        "/api/resource/comments/add",
        "/api/v1/resource/comments/reply",
        "/api/common/feed/resource/dislike",
        "/api/v1/radio/skip",
        "/api/user/follow/12",
        "/api/user/delfollow/12",
        "/api/clientlog/encrypt/upload",
        "/api/feedback/weblog",
        "/api/song/enhance/download/url/v1",
        "/api/batch",
        "/api/login/token/refresh",
        "/api/login/qrcode/unikey",
        "/api/register/anonimous",
        "/api/middle/account/token/refresh",
        "/api/middle/user/security/device/kickoff",
        "/api/Song/LIKE",
        // Nothing in their names warns of these.
        "/api/playlist/track/insert",
        "/api/play/record/empty",
        "/api/cloud/pub/v2",
        "/api/v1/something/new",
        // Ways around.
        "/api/song/lik%65",
        "/api/x?y=/api/djradio/get/subed",
        "/api/user/getfollows/../follow/12",
        "/api/user/getfollows/12/follow",
        "/eapi/song/detail",
        "api/song/detail",
    ] {
        assert!(!is_read(path), "{path}");
    }
    for path in [
        "/api/w/nuser/account/get",
        "/api/pc/daily/rcmd/block",
        "/api/homepage/block/page",
        "/api/pc/voicelist/rcmd/list",
        "/api/playlist/category/list",
        "/api/v1/radio/get",
        "/api/playmode/intelligence/list",
        "/api/toplist/detail/v2",
        "/api/playlist/v4/detail",
        "/api/v6/playlist/detail",
        "/api/album/v3/detail",
        "/api/play-record/song/list",
        "/api/play-record/djradio/list",
        "/api/djradio/get/subed",
        "/api/search/pc/chart/list",
        "/api/search/pc/suggest/keyword/get",
        "/api/search/pc/complex/page/v3",
        "/api/search/resource/lyric",
        "/api/search/voicelist/get",
        "/api/djradio/v3/get",
        "/api/dj/program/detail",
        "/api/dj/program/batch/detail",
        "/api/song/enhance/player/url/v1",
        "/api/dj/radio/category/list",
        "/api/dj/radio/category/radio/list",
        "/api/dj/radio/program/search",
        "/api/v1/resource/comments/R_SO_4_123",
        "/api/v1/resource/hotcomments/R_SO_4_123",
        "/api/resource/commentInfo/list",
        "/api/cloud/lyric/get",
        "/api/w/v1/user/detail/12",
        "/api/user/getfollows/12",
        "/api/cloud/dowonload",
        "/api/search/match/new",
        "/api/user/playlist",
        "/api/common/resource/dislike/reason",
    ] {
        assert!(is_read(path), "{path}");
    }
}

#[test]
fn values_come_from_earlier_answers() {
    let mut answers = Answers::new();
    answers.insert(
        "lists".to_owned(),
        json!({"playlist": [{"id": 10, "name": "x"}], "none": null}),
    );
    let fill = |text: &str| fill(text, &answers);
    assert_eq!(
        fill(r#"[{"id":"${lists:/playlist/0/id}","v":0}]"#).as_deref(),
        Ok(r#"[{"id":"10","v":0}]"#)
    );
    assert_eq!(
        fill("${lists:/playlist/0/name}-${lists:/playlist/0/id}").as_deref(),
        Ok("x-10")
    );
    assert_eq!(fill("plain {}").as_deref(), Ok("plain {}"));
    for text in [
        "${lists:/playlist/1/id}",
        "${lists:/none}",
        "${other:/id}",
        "${lists}",
        "${lists:/x",
    ] {
        assert!(fill(text).is_err(), "{text}");
    }
    assert_eq!(references("a ${b:/c} ${d:/e}"), Ok(vec!["b", "d"]));
}

#[test]
fn alarms_are_found_on_answers_and_records() {
    assert_eq!(alarm(&json!({"code": 301})), Some(301));
    assert_eq!(alarm(&json!({"code": "8821"})), Some(8821));
    assert_eq!(alarm(&json!({"code": 405})), Some(405));
    let record = json!({"code": 200, "data": [{"code": 200}, {"code": -460}]});
    assert_eq!(alarm(&record), Some(-460));
    assert_eq!(alarm(&json!({"code": 404, "data": {"code": 400}})), None);
    assert_eq!(code(&json!({"code": "404"})), 404);
    assert_eq!(code(&json!({"data": 1})), 200);
}

#[test]
fn a_shape_keeps_what_is_the_same_for_everybody() {
    let shape = shape(&json!({
        "code": 200, "more": false, "score": 0.5, "nothing": null, "count": 3,
        "showType": "HOMEPAGE_SLIDE", "level": "exhigh", "resourceType": "song",
        "list": [{"lastRank": -1}, {"lastRank": 4}],
        "ext": "{\"paid\":1,\"id\":5}",
        "deviceLimitRule": {"0": 5, "15": 10},
    }));
    assert_eq!(
        shape,
        json!({
            "code": 200, "more": false, "score": 0.5, "nothing": null, "count": 3,
            "showType": "HOMEPAGE_SLIDE", "level": "exhigh", "resourceType": "song",
            "list": {"(list)": 2, "items": [{"lastRank": -1}, {"lastRank": 4}]},
            "ext": {"(JSON in text)": {"paid": 1, "id": "number (hidden)"}},
            "deviceLimitRule": {"0": 5, "15": 10},
        })
    );
}

#[test]
fn a_shape_gives_nobody_away() {
    let private = json!({
        "userId": 987654321, "uid": "987654321", "trackIds": [987654321, 987654321],
        "nickname": "SOMEBODY", "name": "HELLO", "songName": "WORLD", "title": "UPPER",
        "token": "ABCDEF987654321", "MUSIC_U": "ABCDEF", "deviceKey": "ABCDEF",
        "signature": "HELLO", "content": "a comment", "createTime": 1700000000123_i64,
        "avatarUrl": "https://p1.music.126.net/x/987654321.jpg", "artist": "BAND",
        "987654321": {"x": 1}, "摇滚": [1], "level": "a sentence, not a word",
        "keyword": "SECRET", "type": "987654321",
        "R_SO_4_987654321": 5, "from": "R_SO_4_987654321", "picture": 100000000000000003_i64,
        "sum": "9F86D081884C7D659A2FEAA0C55AD015", "province": 440000, "since": 1700000001,
    });
    let shape = shape(&private).to_string();
    for word in [
        "987654321",
        "SOMEBODY",
        "HELLO",
        "WORLD",
        "UPPER",
        "ABCDEF",
        "comment",
        "1700000000123",
        "https",
        "BAND",
        "摇滚",
        "sentence",
        "SECRET",
        "R_SO",
        "10000000",
        "9F86",
        "440000",
        "1700000001",
    ] {
        assert!(!shape.contains(word), "{word} in {shape}");
    }
    assert!(shape.contains(r#""trackIds":{"(list)":2"#), "{shape}");
    assert!(shape.contains(r#""content":"text (9)""#), "{shape}");
}

#[test]
fn a_probe_returns_answers_of_any_code_and_sends_nothing_for_writes() {
    let bench = Bench::signed_in();
    let path = "/api/toplist/detail/v2";
    bench
        .service
        .say(path, Say::json(json!({"code": 404, "x": [1]})));
    let params = vec![("a".to_owned(), "1".to_owned())];
    let answer = block_on(bench.api.probe(path.to_owned(), params)).expect("an answer");
    assert_eq!(answer, json!({"code": 404, "x": [1]}));
    let seen = bench.service.seen();
    let request = seen.last().expect("a request");
    assert_eq!(request.business(), json!({"a": "1"}));
    assert_eq!(request.header("x-demote-scene"), "recommendPage");

    // Not even a refused session is acted upon.
    bench.service.say(path, Say::json(json!({"code": 301})));
    let sent = bench.service.seen().len();
    block_on(bench.api.probe(path.to_owned(), Vec::new())).expect("an answer");
    assert_eq!(bench.service.seen().len(), sent + 1);

    let error =
        block_on(bench.api.probe("/api/song/like".to_owned(), Vec::new())).expect_err("a write");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(bench.service.seen().len(), sent + 1);
}

#[test]
fn with_care_requests_keep_apart_and_end_at_an_alarm() {
    let pause = Duration::from_millis(30);
    let bench = Bench::signed_in();
    bench.api.careful(pause);
    let start = Instant::now();
    // Three at once, by itself.
    block_on(bench.api.album(AlbumId(1))).expect_err("nothing there");
    assert!(start.elapsed() >= pause * (bench.api.pace().requests as u32 - 1));
    let alarm = bench.api.pace().alarm.expect("another status than 200");
    assert!(alarm.contains("HTTP 501"), "{alarm}");
    let sent = bench.service.seen().len();
    block_on(bench.api.liked_songs()).expect_err("nothing goes out");
    assert_eq!(bench.service.seen().len(), sent);

    let bench = Bench::signed_in();
    bench.api.careful(pause);
    let path = "/api/user/playlist";
    for (code, goes_on) in [(400, true), (301, false)] {
        bench.service.say(path, Say::json(json!({"code": code})));
        block_on(bench.api.my_playlists()).expect_err("a refusal");
        assert_eq!(bench.api.pace().alarm.is_none(), goes_on, "{code}");
    }
    // Somebody has looked at it.
    bench.api.careful(pause);
    bench.service.usual(path);
    block_on(bench.api.my_playlists()).expect("playlists");
}
