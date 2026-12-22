//! Where the sound is.

use std::time::Duration;

use lapis_model::{
    AudioRequest, Block, DislikeAbout, DislikeReason, EpisodeId, ErrorKind, FileId, Media,
    MediaRequest, MetIn, Picks, PlayReport, Playability, Purpose, Quality, Recommendations,
    Reporting, Roamed, Scene, Social, SongId, Sound, Track,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
    sound,
};

pub fn serve(service: &Service) {
    service.on("/api/song/enhance/privilege", |request| {
        let ids = request.params["ids"].as_str().expect("text");
        let ids: Vec<String> = serde_json::from_str(ids).expect("a list");
        let id: u64 = ids[0].parse().expect("a number");
        let flag = if id == 6 { 1 << 17 } else { 0 };
        Say::json(json!({"code": 200, "data": [{"id": id, "flag": flag}]}))
    });
    service.on("/api/song/enhance/player/url/v1", |_| {
        Say::json(json!({"code": 200, "data": [{
            "id": 1, "code": 200, "url": "http://m7.music.126.net/x/abc.mp3?vuutv=1",
            "br": 320000, "size": 1234, "md5": "ABCDEF", "type": "mp3", "level": "exhigh",
            "gain": -9.5, "peak": 0.75, "expi": 1200, "time": 30000,
            "freeTrialInfo": {"start": 30, "end": 60},
        }]}))
    });
}

#[test]
fn a_whole_file_has_the_length_of_the_song() {
    let bench = Bench::signed_in();
    let ask = || {
        block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
    };
    assert_eq!(ask().expect("an address").duration, None, "an excerpt");
    for (time, duration) in [(61_000, Some(Duration::from_secs(61))), (0, None)] {
        let item = json!({
            "code": 200, "url": "http://m7.music.126.net/x", "md5": "a", "time": time,
        });
        let reply = json!({"code": 200, "data": [item]});
        bench
            .service
            .say("/api/song/enhance/player/url/v1", Say::json(reply));
        assert_eq!(ask().expect("an address").duration, duration);
    }
}

#[test]
fn a_visitor_plays_from_nowhere_in_particular() {
    let bench = Bench::new();
    block_on(bench.api.media(sound(1, Quality::Standard, Scene::Daily))).expect("an address");
    let seen = bench.service.seen();
    assert_eq!(seen.last().expect("a request").params["trialMode"], "-1");
}

#[test]
fn a_song_can_fail_by_itself() {
    let bench = Bench::signed_in();
    let path = "/api/song/enhance/player/url/v1";
    for (item, kind) in [
        (
            json!({"id": 1, "code": 404, "url": null}),
            ErrorKind::Denied,
        ),
        (
            json!({"id": 1, "code": 200, "url": null, "md5": null}),
            ErrorKind::Denied,
        ),
        (
            json!({"id": 1, "code": -460, "message": "m"}),
            ErrorKind::Server,
        ),
    ] {
        bench
            .service
            .say(path, Say::json(json!({"code": 200, "data": [item]})));
        let error = block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
        .expect_err("no media");
        assert_eq!(error.kind, kind);
    }
}

#[test]
fn a_loudness_nobody_measured_is_missing() {
    let bench = Bench::signed_in();
    for (gain, peak) in [(json!(0), json!(null)), (json!(-0.00005), json!(0))] {
        let item = json!({
            "code": 200, "url": "http://m7.music.126.net/x", "md5": "a", "gain": gain, "peak": peak,
        });
        bench.service.say(
            "/api/song/enhance/player/url/v1",
            Say::json(json!({"code": 200, "data": [item]})),
        );
        let media = block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
        .expect("an address");
        assert_eq!((media.gain, media.peak), (None, None));
    }
}

#[test]
fn special_qualities_are_asked_for_only_where_they_exist() {
    let bench = Bench::signed_in();
    let level = |song| {
        block_on(
            bench
                .api
                .media(sound(song, Quality::JyMaster, Scene::Elsewhere)),
        )
        .expect("an address");
        bench.service.seen().last().expect("a request").params["level"].clone()
    };
    // Unknown so far, so the service is asked; the second time it is known.
    assert_eq!(level(1), "hires");
    assert_eq!(level(1), "hires");
    assert_eq!(level(6), "jyeffect");
    assert_eq!(bench.service.count("/api/song/enhance/privilege"), 2);
}

const MEDIA: &str = "/api/song/enhance/player/url/v1";

#[test]
fn what_was_not_bought_is_not_for_this_account() {
    let bench = Bench::signed_in();
    let item = json!({"code": -110, "url": null, "md5": null, "level": null, "fee": 4});
    let reply = json!({"code": 200, "data": [item]});
    bench.service.say(MEDIA, Say::json(reply));
    let wanted = sound(1, Quality::Standard, Scene::Elsewhere);
    let error = block_on(bench.api.media(wanted)).expect_err("no media");
    assert_eq!(error.kind, ErrorKind::Denied);
}

fn episode(id: u64) -> MediaRequest {
    MediaRequest {
        track: Track::Episode(EpisodeId(id)),
        quality: Quality::Lossless,
        scene: Scene::Liked,
    }
}

#[test]
fn an_episode_is_heard_by_the_number_of_its_sound() {
    const CHECK: &str = "/api/dj/play/url/check";
    const DETAIL: &str = "/api/dj/program/detail";
    let bench = Bench::signed_in();
    let detail = json!({"code": 200, "program": {"id": 5, "mainTrackId": 50}});
    bench.service.say(DETAIL, Say::json(detail));
    let check = json!({"code": 200, "data": {"canPlay": true, "feeConfigs": null}});
    bench.service.say(CHECK, Say::json(check));
    // The service does not name the quality of these.
    let item = json!({
        "code": 200, "url": "http://m7.music.126.net/x", "md5": "a", "level": null, "br": 128000,
    });
    let reply = json!({"code": 200, "data": [item]});
    bench.service.say(MEDIA, Say::json(reply));

    for _ in 0..2 {
        let media = block_on(bench.api.media(episode(5))).expect("an address");
        assert_eq!(media.track, Track::Episode(EpisodeId(5)));
        assert_eq!(media.quality, Quality::Standard);
        assert_eq!(media.valid_for, Duration::from_secs(1200));
    }
    let asked = bench.service.last(MEDIA).business();
    assert_eq!(
        (&asked["ids"], &asked["trialMode"]),
        (&json!(r#"["50"]"#), &json!("-1"))
    );
    assert_eq!(
        bench.service.last(CHECK).business(),
        json!({"voiceId": "5"})
    );
    assert_eq!(bench.service.count(DETAIL), 1);

    let check = json!({"code": 200, "data": {
        "canPlay": false, "cannotPlayReason": null, "feeConfigs": [{"guideText": "buy it"}],
    }});
    bench.service.say(CHECK, Say::json(check));
    let error = block_on(bench.api.media(episode(5))).expect_err("not allowed");
    assert_eq!(
        (error.kind, error.notice.as_deref()),
        (ErrorKind::Denied, Some("buy it"))
    );
    assert_eq!(bench.service.count(MEDIA), 2);
}

const DOWNLOAD: &str = "/api/song/enhance/download/url/v1";

#[test]
fn a_file_to_keep_comes_with_its_label() {
    let bench = Bench::signed_in();
    let song = json!({
        "id": 1, "name": "One", "alia": ["a"], "tns": ["t"], "al": {"id": 2, "pic": 9}, "mv": 3,
        "fee": 1,
    });
    let songs = json!({"code": 200, "songs": [song], "privileges": []});
    bench.service.say("/api/v3/song/detail", Say::json(songs));
    let file = json!({
        "code": 200, "url": "http://m7.music.126.net/x.flac", "md5": "AB", "size": 9,
        "level": "lossless", "type": "flac", "br": 900000, "flag": 4, "payed": 1, "fee": 1,
        "gain": -3.5, "expi": 600,
    });
    let reply = json!({"code": 200, "data": file});
    bench.service.say(DOWNLOAD, Say::json(reply));

    let track = Track::Song(SongId(1));
    let file = block_on(bench.api.download(track, Quality::Lossless)).expect("a file");
    assert_eq!(
        bench.service.last(DOWNLOAD).business(),
        json!({"id": "1", "level": "lossless", "immerseType": "c51"})
    );
    let label = file.label;
    assert!(label.sealed && file.episode.is_none());
    assert_eq!((&*label.aliases[0], &*label.translations[0]), ("a", "t"));
    assert_eq!((label.artwork, label.video), (9, 3));
    assert_eq!((label.fee, label.flag), (1, 4));
    let media = file.media;
    assert_eq!(
        (&*media.url, media.size),
        ("https://m7.music.126.net/x.flac", 9)
    );
    assert_eq!((media.quality, media.gain), (Quality::Lossless, Some(-3.5)));
    assert_eq!(media.valid_for, Duration::from_secs(600));
}

#[test]
fn reasons_for_not_giving_a_file_are_told_apart() {
    let bench = Bench::signed_in();
    let songs = json!({"code": 200, "songs": [{"id": 1}], "privileges": []});
    bench.service.say("/api/v3/song/detail", Say::json(songs));
    let refused = || {
        let answer = bench.api.download(Track::Song(SongId(1)), Quality::ExHigh);
        block_on(answer).expect_err("no file")
    };
    for (code, fee, kind) in [
        (-103, 1, ErrorKind::Limit),
        (-110, 1, ErrorKind::Limit),
        (-110, 4, ErrorKind::Denied),
        (-105, 1, ErrorKind::Denied),
        (-145, 0, ErrorKind::Refused),
        (-104, 0, ErrorKind::Server),
        (404, 0, ErrorKind::NotFound),
    ] {
        let file = json!({"code": code, "url": null, "fee": fee, "message": "m"});
        let reply = json!({"code": 200, "data": file});
        bench.service.say(DOWNLOAD, Say::json(reply));
        let error = refused();
        assert_eq!(
            (error.kind, error.notice.as_deref()),
            (kind, Some("m")),
            "{code}"
        );
    }
    // Nothing is asked for that could not be labelled.
    let sent = bench.service.count(DOWNLOAD);
    let none = json!({"code": 200, "songs": [], "privileges": []});
    bench.service.say("/api/v3/song/detail", Say::json(none));
    assert_eq!(refused().kind, ErrorKind::NotFound);
    assert_eq!(bench.service.count(DOWNLOAD), sent);
}

#[test]
fn an_episode_to_keep_says_what_it_is() {
    let bench = Bench::signed_in();
    let detail = json!({"code": 200, "program": {
        "id": 5, "mainTrackId": 50, "serialNum": 7, "dj": {"userId": 8, "brand": "b"},
        "radio": {"id": 6, "desc": "d", "categoryId": 3, "category": "c", "radioFeeType": 0, "feeScope": 1},
    }});
    let path = "/api/dj/program/detail";
    bench.service.say(path, Say::json(detail));
    let file = json!({"code": 200, "url": "http://m7.music.126.net/x.mp3", "md5": "a", "br": 1});
    let reply = json!({"code": 200, "data": file});
    bench.service.say(DOWNLOAD, Say::json(reply));

    let track = Track::Episode(EpisodeId(5));
    let file = block_on(bench.api.download(track, Quality::ExHigh)).expect("a file");
    assert_eq!(bench.service.last(DOWNLOAD).params["id"], "50");
    assert_eq!(file.media.track, track);
    // Members only.
    assert!(file.label.sealed);
    let label = file.episode.expect("a label");
    assert_eq!((label.sound, label.serial), (SongId(50), 7));
    assert_eq!((&*label.brand, &*label.category_name), ("b", "c"));
}

#[test]
fn roaming_starts_once_and_goes_on() {
    const GET: &str = "/api/v1/radio/get";
    let bench = Bench::signed_in();
    let reply = json!({"code": 200, "data": [
        {"id": 1, "name": "One", "artists": [], "album": null, "duration": 1000, "alg": "x",
         "privilege": {"id": 1, "pl": 320000}},
        {"name": "without a number"},
        {"id": 2, "name": "Two", "alg": 3, "reason": "r", "privilege": {"id": 2, "st": -200}},
    ]});
    bench.service.say(GET, Say::Status(500));
    block_on(bench.api.roam(Vec::new())).expect_err("broken");
    bench.service.say(GET, Say::json(reply));
    let Picks { picks, songs } = block_on(bench.api.roam(Vec::new())).expect("songs");
    // The first time came to nothing.
    assert_eq!(bench.service.last(GET).business(), json!({"imageFm": "1"}));
    assert_eq!(songs.len(), 2);
    let read: Vec<_> = picks
        .iter()
        .map(|pick| (pick.song.0, pick.alg.as_deref()))
        .collect();
    assert_eq!(read, [(1, Some("x")), (2, None)]);
    assert_eq!(picks[0].play, Some(Playability::Playable));
    assert_eq!(
        picks[1].play,
        Some(Playability::Blocked(Block::NoCopyright))
    );

    block_on(bench.api.roam(Vec::new())).expect("more songs");
    assert_eq!(bench.service.last(GET).business(), json!({"imageFm": "0"}));

    block_on(bench.api.roam([3, 4].map(SongId).to_vec())).expect("songs like these");
    let expected = json!({"imageFm": "0", "mode": "FAMILIAR", "sourceIds": r#"["3","4"]"#});
    assert_eq!(bench.service.last(GET).business(), expected);

    let nobody = Bench::new();
    let error = block_on(nobody.api.roam(Vec::new())).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn skipped_songs_go_back_with_their_reason() {
    let bench = Bench::signed_in();
    let path = "/api/v1/radio/skip";
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "songs": []})));
    let skipped = Roamed {
        song: SongId(1),
        alg: Some("x".into()),
    };
    let listened = Duration::from_millis(12_900);
    block_on(bench.api.skip_roamed(skipped, listened)).expect("told");
    assert_eq!(
        bench.service.last(path).business(),
        json!({"alg": "x", "songId": "1", "time": "12"})
    );
}

#[test]
fn a_dislike_goes_there_and_back() {
    const REASONS: &str = "/api/common/resource/dislike/reason";
    const DISLIKE: &str = "/api/common/feed/resource/dislike";
    const UNDO: &str = "/api/music-blacklist/delete";
    let bench = Bench::signed_in();
    let option = |id: Value, kind: &str| json!({"id": id, "reason": kind, "type": kind});
    let reasons = json!({"code": 200, "data": {"reasonOptions": [
        {"id": "9", "reason": "group", "type": "dislike:x", "childOptions": [
            option(json!("11"), "dislike:song"),
            option(json!(22), "dislike:artist"),
            option(json!("page"), "dislike:somethingElse"),
        ]},
        {"reason": "empty", "childOptions": null},
        {"childOptions": [option(json!("33"), "disinterest:song"), {"id": "4"}]},
    ]}});
    bench.service.say(REASONS, Say::json(reasons));
    let reasons = block_on(bench.api.dislike_reasons(SongId(1), MetIn::Roam)).expect("reasons");
    assert_eq!(
        bench.service.last(REASONS).business(),
        json!({"targetId": "1", "targetType": "song", "targetScene": "PRIVATE_FM", "newVersion": "true"})
    );
    let read: Vec<_> = reasons
        .iter()
        .map(|reason| (&*reason.label, reason.about, reason.undoable))
        .collect();
    assert_eq!(
        read,
        [
            ("dislike:song", DislikeAbout::Song, true),
            ("dislike:artist", DislikeAbout::Artist, true),
            ("dislike:somethingElse", DislikeAbout::Song, false),
            ("disinterest:song", DislikeAbout::Song, false),
        ]
    );

    bench
        .service
        .say(DISLIKE, Say::json(json!({"code": 200, "data": null})));
    let song = Roamed {
        song: SongId(1),
        alg: Some("x".into()),
    };
    let [by_song, by_artist, _, opinion] = &reasons[..] else {
        panic!("four reasons");
    };
    block_on(bench.api.dislike_roamed(song, by_artist.clone())).expect("done");
    assert_eq!(
        bench.service.last(DISLIKE).business(),
        json!({
            "targetId": "1", "targetType": "song", "dislikeScene": "PRIVATE_FM",
            "dislikeReasonType": "dislike:artist", "dislikeReasonId": "22",
            "filterResourceIds": "[]", "alg": "x", "newVersion": "true",
        })
    );

    bench.service.say(UNDO, Say::json(json!({"code": 200})));
    let undo = |reason: &DislikeReason| block_on(bench.api.undo_dislike(SongId(1), reason.clone()));
    undo(by_song).expect("taken back");
    assert_eq!(
        bench.service.last(UNDO).business(),
        json!({"contentType": "song", "contentIdList": "[1]"})
    );
    let artists = json!([{"id": 21, "name": "A"}, {"id": 22, "name": "B"}, {"id": 0, "name": "C"}]);
    let song = json!({"code": 200, "songs": [{"id": 1, "ar": artists}]});
    bench.service.say("/api/v3/song/detail", Say::json(song));
    undo(by_artist).expect("taken back");
    assert_eq!(
        bench.service.last(UNDO).business(),
        json!({"contentType": "artist", "contentIdList": "[22]"})
    );
    // It names somebody else: nobody is taken off the list in their place.
    let artists = json!([{"id": 21, "name": "A"}]);
    let song = json!({"code": 200, "songs": [{"id": 1, "ar": artists}]});
    bench.service.say("/api/v3/song/detail", Say::json(song));
    let sent = bench.service.count(UNDO);
    undo(by_artist).expect_err("nobody it could be");
    assert_eq!(bench.service.count(UNDO), sent);
    assert_eq!(
        undo(opinion).expect_err("for good").kind,
        ErrorKind::Refused
    );
}

#[test]
fn a_heartbeat_mixes_new_songs_with_liked_ones() {
    const LIST: &str = "/api/playmode/intelligence/list";
    let bench = Bench::signed_in();
    let new = json!({"id": 8, "name": "New", "privilege": {"id": 8, "pl": 1}});
    let reply = json!({"code": 200, "data": [
        {"id": 2, "alg": "seed", "recommended": false},
        {"id": 3, "alg": "liked", "recommended": false, "songInfo": null},
        {"id": 8, "alg": "new", "recommended": true, "songInfo": new},
        {"id": 9, "recommended": true},
        {"alg": "nothing"},
    ]});
    bench.service.say(LIST, Say::json(reply));
    let Picks { picks, songs } = block_on(bench.api.heartbeat(SongId(2))).expect("songs");
    assert_eq!(
        bench.service.last(LIST).business(),
        json!({
            "playlistId": "10", "songId": "2", "type": "fromPlayOne", "startMusicId": "1",
            "count": "4", "checkToken": "",
        })
    );
    assert_eq!(songs.len(), 1);
    let read: Vec<_> = picks
        .iter()
        .map(|pick| {
            (
                pick.song.0,
                pick.recommended,
                pick.alg.as_deref(),
                pick.play,
            )
        })
        .collect();
    assert_eq!(
        read,
        [
            (3, false, Some("liked"), None),
            (8, true, Some("new"), Some(Playability::Playable)),
            (9, true, None, None),
        ]
    );
}

#[test]
fn files_of_this_machine_are_nothing_to_the_service() {
    let bench = Bench::reporting();
    let sent = bench.service.seen().len();
    let track = Track::File(FileId(1));
    let media = Media {
        track,
        url: "https://m7.music.126.net/x".into(),
        quality: Quality::Standard,
        container: None,
        size: 1,
        bitrate: 1,
        gain: None,
        peak: None,
        md5: None,
        valid_for: Duration::ZERO,
        duration: None,
        trial: None,
    };
    let audio = AudioRequest {
        media,
        range: 0..1,
        duration: Duration::ZERO,
        purpose: Purpose::Play,
    };
    let wanted = MediaRequest {
        track,
        ..sound(1, Quality::Standard, Scene::Elsewhere)
    };
    let errors = [
        block_on(bench.api.media(wanted)).err(),
        block_on(bench.api.download(track, Quality::Standard)).err(),
        block_on(bench.api.audio(audio)).err(),
        block_on(bench.api.reactions(track)).err(),
        block_on(bench.api.report(PlayReport {
            track,
            ..super::reports::started(1)
        }))
        .err(),
    ];
    for error in errors {
        assert_eq!(error.expect("refused").kind, ErrorKind::NotFound);
    }
    assert_eq!(bench.service.seen().len(), sent);
}
