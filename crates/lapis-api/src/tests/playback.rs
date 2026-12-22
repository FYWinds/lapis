//! Where the sound is.

use std::time::Duration;

use lapis_model::{ErrorKind, Playback, Quality, Scene};
use serde_json::json;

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
