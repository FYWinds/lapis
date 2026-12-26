//! Recommendations.

use std::time::Duration;

use jiff::civil::date;
use lapis_model::{Discovery, ErrorKind, HomeContent, HomeKind, PlaylistId, Style};
use serde_json::{Value, json};

use super::{
    Bench, block_on, glance,
    server::{Say, Seen, Service},
};

const HOME: &str = "/api/homepage/block/page";
const PAST: &str = "/api/discovery/recommend/songs/history/recent";
const PAST_DAY: &str = "/api/discovery/recommend/songs/history/detail";
const STYLES: &str = "/api/homepage/daily/song/config/get";
const STYLE_SONGS: &str = "/api/homepage/category/daily/song/list";
const SAVE_STYLE: &str = "/api/homepage/daily/song/tag/save";

pub fn serve(service: &Service) {
    service.on(HOME, |request| {
        let blocks: Vec<Value> = wanted(request)
            .iter()
            .filter_map(|code| block(code))
            .collect();
        Say::json(json!({"code": 200, "data": {"blocks": blocks, "hasMore": false}}))
    });
}

/// Returns the blocks that a request asks for.
fn wanted(request: &Seen) -> Vec<String> {
    let cursor = request.params["cursor"].as_str().expect("text");
    let cursor: Value = serde_json::from_str(cursor).expect("a place");
    let codes = cursor["blockCodeOrderList"].as_array().expect("a list");
    let codes = codes
        .iter()
        .map(|code| code.as_str().expect("text").to_owned());
    codes.collect()
}

fn block(code: &str) -> Option<Value> {
    let look = json!({"mainTitle": {"title": "Named"}});
    let creatives = match code {
        "HOMEPAGE_BLOCK_PLAYLIST_RCMD" => json!([
            {"resources": [{"resourceType": "list", "resourceId": "21", "uiElement": look}]},
            {"resources": [{"resourceType": "list", "resourceId": null, "uiElement": look}]},
            {"resources": [{"resourceType": "game", "resourceId": "x"}]},
            {"resources": null},
        ]),
        "HOMEPAGE_BLOCK_RED_SIMILAR_SONG" => json!("something else"),
        _ => return None,
    };
    Some(json!({"blockCode": code, "creatives": creatives}))
}

#[test]
fn sections_wanted_together_come_together_and_fail_apart() {
    let gathering = Duration::from_secs(1);
    let bench = Bench::tuned(|tuning| tuning.gathering = gathering);
    let _inside = bench.api.runtime().enter();
    let ask = |kind| {
        let mut answer = Box::pin(bench.api.client.clone().home_section(kind));
        assert!(glance(&mut answer).is_none());
        answer
    };
    let given_up = ask(HomeKind::StyleSongs);
    let good = ask(HomeKind::Playlists);
    let bad = ask(HomeKind::SimilarSongs);
    let missing = ask(HomeKind::MemberSongs);
    // Dropping the first one does not affect the others.
    drop(given_up);
    bench.clock.pass(gathering);
    let section = block_on(good).expect("no error");
    // Cards of unknown types are left out.
    let HomeContent::Playlists(cards) = section.expect("a section").content else {
        panic!("not playlists");
    };
    assert_eq!((cards.len(), cards[0].id), (1, PlaylistId(21)));
    let error = block_on(bad).expect_err("unreadable");
    assert_eq!(error.kind, ErrorKind::Protocol);
    assert_eq!(block_on(missing), Ok(None));
    assert_eq!(bench.service.count(HOME), 1);
    assert!(wanted(&bench.service.last(HOME)).len() >= 3);
}

#[test]
fn past_days_are_sorted_and_asked_for_as_they_were_sent() {
    let bench = Bench::signed_in();
    let say = |path, data| {
        let reply = json!({"code": 200, "data": data});
        bench.service.say(path, Say::json(reply));
    };
    let dates = json!([
        "2026-01-09",
        "2026-02-01",
        "soon",
        "2025-12-30",
        "2026-02-01"
    ]);
    say(PAST, json!({"dates": dates, "songs": null}));
    let days = block_on(bench.api.past_days()).expect("days");
    let sorted = [date(2026, 2, 1), date(2026, 1, 9), date(2025, 12, 30)];
    assert_eq!(days, sorted);

    say(
        PAST_DAY,
        json!({"dates": [], "description": null, "songs": [
            {"id": 1, "name": "A", "alg": "x", "privilege": null},
            {"id": 2, "name": "B", "reason": "because"},
        ]}),
    );
    let songs = block_on(bench.api.past_daily(days[1])).expect("songs");
    let sent = bench.service.last(PAST_DAY).business();
    assert_eq!(sent, json!({"date": "2026-01-09"}));
    assert_eq!(songs[0].alg.as_deref(), Some("x"));
    assert_eq!(songs[0].reason, None);
    assert_eq!(songs[1].reason.as_deref(), Some("because"));

    // Without a membership, both lists are empty.
    for data in [json!({"dates": [], "songs": null}), json!({}), json!(null)] {
        say(PAST, data.clone());
        say(PAST_DAY, data);
        assert_eq!(block_on(bench.api.past_days()), Ok(vec![]));
        assert_eq!(block_on(bench.api.past_daily(days[0])), Ok(vec![]));
    }
}

#[test]
fn styles_can_be_chosen_and_their_songs_name_them() {
    let bench = Bench::signed_in();
    let say = |path, reply| bench.service.say(path, Say::json(reply));
    let tag = json!({"categoryId": 10, "tagId": 101, "tagName": "Slow"});
    let groups = json!([
        {"categoryId": 10, "categoryName": "Tempo", "tagVOList": [tag, {"tagId": 102}]},
        {"categoryId": 20, "categoryName": "Empty", "tagVOList": null},
    ]);
    say(
        STYLES,
        json!({"code": 200, "message": "", "data": {"categorys": groups}}),
    );
    let slow = Style {
        group: 10,
        id: 101,
        name: "Slow".into(),
    };
    let groups = block_on(bench.api.daily_styles()).expect("styles");
    assert_eq!((groups.len(), &*groups[0].name), (1, "Tempo"));
    assert_eq!(groups[0].styles, std::slice::from_ref(&slow));

    let songs = json!([{"id": 1, "name": "A", "alg": "x"}]);
    let chosen = json!({"categoryId": 10, "categoryName": "Tempo", "tagVOList": [tag]});
    for (tags, style) in [(chosen, Some(slow.clone())), (json!(null), None)] {
        let data = json!({"tags": tags, "dailySongs": songs, "demote": false});
        say(STYLE_SONGS, json!({"code": 200, "data": data}));
        let daily = block_on(bench.api.style_daily()).expect("songs");
        assert_eq!((daily.style, daily.songs.len()), (style, 1));
    }
    assert_eq!(bench.service.last(STYLE_SONGS).business(), json!({}));

    for (reply, is_saved) in [
        (json!({"code": 200}), true),
        (json!({"code": 200, "data": null}), true),
        (json!({"code": 200, "data": {"saveSuccess": true}}), true),
        (json!({"code": 200, "data": {"saveSuccess": false}}), false),
        (json!({"code": 400}), false),
    ] {
        say(SAVE_STYLE, reply);
        let saved = block_on(bench.api.set_daily_style(slow.clone()));
        assert_eq!(saved.is_ok(), is_saved);
    }
    let sent = bench.service.last(SAVE_STYLE).business();
    let tags = r#"{"categoryId":10,"tagIds":[101]}"#;
    assert_eq!(sent, json!({ "tags": tags }));
}
