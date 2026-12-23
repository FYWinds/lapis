//! URLs of songs, episodes and downloads, and disliking songs.

use lapis_model::{
    DislikeReason, EpisodeId, ErrorKind, FileId, MediaRequest, MetIn, PlayReport, Quality,
    Recommendations, Reporting, Roamed, Scene, Social, SongId, Sound, Track,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
    sound,
};

const MEDIA: &str = "/api/song/enhance/player/url/v1";
const DOWNLOAD: &str = "/api/song/enhance/download/url/v1";

pub fn serve(service: &Service) {
    service.on("/api/song/enhance/privilege", |request| {
        let ids = request.params["ids"].as_str().expect("text");
        let ids: Vec<String> = serde_json::from_str(ids).expect("a list");
        let id: u64 = ids[0].parse().expect("a number");
        let flag = if id == 6 { 1 << 17 } else { 0 };
        Say::json(json!({"code": 200, "data": [{"id": id, "flag": flag}]}))
    });
    service.on(MEDIA, |_| {
        Say::json(json!({"code": 200, "data": [{
            "id": 1, "code": 200, "url": "http://m7.music.126.net/x/abc.mp3?vuutv=1",
            "br": 320000, "size": 1234, "md5": "ABCDEF", "type": "mp3", "level": "exhigh",
            "gain": -9.5, "peak": 0.75, "expi": 1200, "time": 30000,
            "freeTrialInfo": {"start": 30, "end": 60},
        }]}))
    });
}

#[test]
fn what_nobody_measured_is_missing() {
    let bench = Bench::signed_in();
    let ask = || {
        let wanted = sound(1, Quality::Standard, Scene::Elsewhere);
        block_on(bench.api.media(wanted)).expect("a URL")
    };
    // It is not known whether this is the length of the preview clip or the
    // song.
    assert_eq!(ask().duration, None);
    let item = json!({"code": 200, "url": "http://m7.music.126.net/x", "md5": "a",
        "time": 0, "gain": -0.00005, "peak": 0});
    let reply = json!({"code": 200, "data": [item]});
    bench.service.say(MEDIA, Say::json(reply));
    let media = ask();
    assert_eq!((media.duration, media.gain, media.peak), (None, None, None));
}

#[test]
fn a_song_can_fail_by_itself() {
    let bench = Bench::signed_in();
    for (item, kind) in [
        (json!({"code": 404, "url": null}), ErrorKind::Denied),
        (json!({"code": -110, "url": null}), ErrorKind::Denied),
        (json!({"code": 200, "url": null}), ErrorKind::Denied),
        (json!({"code": -460}), ErrorKind::Server),
    ] {
        let reply = json!({"code": 200, "data": [item]});
        bench.service.say(MEDIA, Say::json(reply));
        let wanted = sound(1, Quality::Standard, Scene::Elsewhere);
        let error = block_on(bench.api.media(wanted)).expect_err("no media");
        assert_eq!(error.kind, kind);
    }
}

#[test]
fn it_is_asked_once_which_special_qualities_a_song_has() {
    let bench = Bench::signed_in();
    let level = |song| {
        let wanted = sound(song, Quality::JyMaster, Scene::Elsewhere);
        block_on(bench.api.media(wanted)).expect("a URL");
        bench.service.last(MEDIA).params["level"].clone()
    };
    assert_eq!(level(1), "hires");
    assert_eq!(level(1), "hires");
    assert_eq!(level(6), "jyeffect");
    assert_eq!(bench.service.count("/api/song/enhance/privilege"), 2);
}

#[test]
fn an_episode_is_heard_by_the_number_of_its_sound() {
    const CHECK: &str = "/api/dj/play/url/check";
    let bench = Bench::signed_in();
    let detail = json!({"code": 200, "program": {"id": 5, "mainTrackId": 50}});
    bench
        .service
        .say("/api/dj/program/detail", Say::json(detail));
    let ask = |check: Value| {
        let reply = json!({"code": 200, "data": check});
        bench.service.say(CHECK, Say::json(reply));
        block_on(bench.api.media(MediaRequest {
            track: Track::Episode(EpisodeId(5)),
            ..sound(0, Quality::Lossless, Scene::Liked)
        }))
    };
    let media = ask(json!({"canPlay": true})).expect("a URL");
    assert_eq!(media.track, Track::Episode(EpisodeId(5)));
    assert_eq!(bench.service.last(MEDIA).params["ids"], r#"["50"]"#);

    let paid = json!({"canPlay": false, "feeConfigs": [{"guideText": "buy it"}]});
    let error = ask(paid).expect_err("not allowed");
    assert_eq!(error.kind, ErrorKind::Denied);
    assert_eq!(error.notice.as_deref(), Some("buy it"));
    assert_eq!(bench.service.count(MEDIA), 1);
}

#[test]
fn reasons_for_not_giving_a_file_are_told_apart() {
    let bench = Bench::signed_in();
    let refused = || {
        let answer = bench.api.download(Track::Song(SongId(1)), Quality::ExHigh);
        block_on(answer).expect_err("no file").kind
    };
    // The same code means that the monthly limit is used up, or that the song
    // was not bought.
    for (code, fee, kind) in [
        (-110, 1, ErrorKind::Limit),
        (-110, 4, ErrorKind::Denied),
        (-104, 0, ErrorKind::Server),
    ] {
        let reply = json!({"code": 200, "data": {"code": code, "fee": fee}});
        bench.service.say(DOWNLOAD, Say::json(reply));
        assert_eq!(refused(), kind, "{code}");
    }
    // Requests count toward the limit, so none is sent if there is no metadata.
    let sent = bench.service.count(DOWNLOAD);
    let none = json!({"code": 200, "songs": []});
    bench.service.say("/api/v3/song/detail", Say::json(none));
    assert_eq!(refused(), ErrorKind::NotFound);
    assert_eq!(bench.service.count(DOWNLOAD), sent);
}

#[test]
fn a_dislike_goes_there_and_back() {
    const DISLIKE: &str = "/api/common/feed/resource/dislike";
    const UNDO: &str = "/api/music-blacklist/delete";
    let bench = Bench::signed_in();
    let option = |id: u64, kind: &str| json!({"id": id, "reason": kind, "type": kind});
    let options = [
        option(11, "dislike:song"),
        option(22, "dislike:artist"),
        option(33, "disinterest:song"),
    ];
    let reply = json!({"code": 200, "data": {"reasonOptions": [{"childOptions": options}]}});
    let path = "/api/common/resource/dislike/reason";
    bench.service.say(path, Say::json(reply));
    let reasons = block_on(bench.api.dislike_reasons(SongId(1), MetIn::Roam)).expect("reasons");
    let [by_song, by_artist, opinion] = &reasons[..] else {
        panic!("{reasons:?}");
    };

    let done = Say::json(json!({"code": 200, "data": null}));
    bench.service.say(DISLIKE, done.clone());
    bench.service.say(UNDO, done);
    let song = Roamed {
        song: SongId(1),
        alg: Some("x".into()),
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

    let undo = |reason: &DislikeReason| {
        let answer = bench.api.undo_dislike(SongId(1), reason.clone());
        block_on(answer).map(|()| bench.service.last(UNDO).business())
    };
    let sent = json!({"contentType": "song", "contentIdList": "[1]"});
    assert_eq!(undo(by_song), Ok(sent));
    let made_by = |ids: &[u64]| {
        let artists: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id": id, "name": "A"}))
            .collect();
        let reply = json!({"code": 200, "songs": [{"id": 1, "ar": artists}]});
        bench.service.say("/api/v3/song/detail", Say::json(reply));
    };
    made_by(&[21, 22]);
    let sent = json!({"contentType": "artist", "contentIdList": "[22]"});
    assert_eq!(undo(by_artist), Ok(sent));
    // The reason names another artist, so nothing is removed from the list.
    made_by(&[21]);
    undo(by_artist).expect_err("no matching artist");
    undo(opinion).expect_err("cannot be undone");
    assert_eq!(bench.service.count(UNDO), 2);
}

#[test]
fn files_of_this_machine_are_nothing_to_the_service() {
    let bench = Bench::reporting();
    let sent = bench.service.seen().len();
    let track = Track::File(FileId(1));
    let mut audio = super::audio::request(1, 0..1);
    audio.media.track = track;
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
