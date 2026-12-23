//! What the service suggests.

use std::{thread::sleep, time::Duration};

use lapis_model::{Discovery, ErrorKind, HomeContent, HomeKind, PlaylistId};
use serde_json::{Value, json};

use super::{
    Bench, block_on, eventually, glance,
    server::{Say, Seen, Service},
};

const HOME: &str = "/api/homepage/block/page";

pub fn serve(service: &Service) {
    service.on(HOME, |request| {
        let blocks: Vec<Value> = wanted(request)
            .iter()
            .filter_map(|code| block(code))
            .collect();
        Say::json(json!({"code": 200, "data": {"blocks": blocks, "hasMore": false}}))
    });
}

/// Which blocks a request asks for.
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
    // Time for a busy machine to ask for all of them.
    let bench = Bench::tuned(|tuning| tuning.gathering = Duration::from_millis(500));
    let given_up = bench.api.home_section(HomeKind::StyleSongs);
    // So that it is the first.
    sleep(Duration::from_millis(50));
    let mut good = bench.api.home_section(HomeKind::Playlists);
    let bad = bench.api.home_section(HomeKind::SimilarSongs);
    let missing = bench.api.home_section(HomeKind::MemberSongs);
    // Giving the first one up does not take the others along.
    drop(given_up);
    let mut answer = None;
    eventually("an answer", || {
        answer = glance(&mut good);
        answer.is_some()
    });
    let section = answer.expect("an answer").expect("no error");
    // Without what this client does not know.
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
