//! Podcasts and their episodes.

use lapis_model::{
    EpisodeId, EpisodeMark, EpisodeOrder, ErrorKind, PodcastCategoryId, PodcastFee, PodcastId,
    Podcasts,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/djradio/v3/get", |_| {
        Say::json(
            json!({"code": 200, "data": {"id": 1, "name": "Podcast", "radioFeeType": 1,
            "dj": {"userId": 8, "nickname": "host"}, "programCount": 3, "subed": true,
            "finished": false, "feeInfo": {"buyed": true, "finished": true}, "commentCount": 4}}),
        )
    });
    service.on("/api/dj/program/detail", |_| {
        Say::json(json!({"code": 200, "program": episode(5, 3)}))
    });
    service.on("/api/v1/dj/program/tracks", |_| {
        Say::json(json!({"code": 200, "tracks": [
            {"id": 9, "name": "Heard", "artists": [], "album": {"id": 1}}]}))
    });
}

fn episode(id: u64, serial: i64) -> Value {
    json!({"id": id, "name": "Episode", "mainTrackId": id + 1000, "duration": 61000,
        "serialNum": serial, "createTime": 5, "songs": null,
        "radio": {"id": 1, "name": "Podcast", "dj": null}})
}

#[test]
fn subscriptions_are_read_and_changed() {
    let bench = Bench::signed_in();
    let list = "/api/djradio/get/subed";
    let reply = json!({"code": 200, "count": 2, "hasMore": false, "djRadios": [
        {"id": 1, "name": "Podcast", "lastProgramCreateTime": 5, "radioFeeType": 2}, {"id": null}]});
    bench.service.say(list, Say::json(reply));
    let podcasts = block_on(bench.api.my_podcasts()).expect("podcasts");
    assert_eq!(podcasts.len(), 1);
    assert_eq!(
        (podcasts[0].fee, podcasts[0].updated_at),
        (PodcastFee::Whole, Some(5))
    );
    let expected = json!({"targetUserId": "7", "limit": "1000"});
    assert_eq!(bench.service.last(list).business(), expected);

    for (subscribed, path) in [(true, "/api/djradio/sub"), (false, "/api/djradio/unsub")] {
        bench.service.say(path, Say::json(json!({"code": 200})));
        block_on(bench.api.set_podcast_subscribed(PodcastId(1), subscribed)).expect("done");
        assert_eq!(bench.service.last(path).business(), json!({"id": "1"}));
    }
    let nobody = Bench::new();
    let error = block_on(nobody.api.my_podcasts()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn a_podcast_says_whether_it_is_bought() {
    let bench = Bench::new();
    let ask = || block_on(bench.api.podcast(PodcastId(1)));
    let podcast = ask().expect("a podcast");
    assert!(podcast.bought && podcast.subscribed && podcast.finished);
    assert_eq!(podcast.summary.fee, PodcastFee::PerEpisode);
    assert!(podcast.host.is_some() && podcast.comment_count == Some(4));

    let path = "/api/djradio/v3/get";
    for (code, kind) in [(404, ErrorKind::NotFound), (401, ErrorKind::Denied)] {
        bench.service.say(path, Say::json(json!({"code": code})));
        assert_eq!(ask().expect_err("gone").kind, kind);
    }
}

#[test]
fn episodes_are_numbered_by_the_service_or_by_their_place() {
    let bench = Bench::new();
    let path = "/api/v6/dj/program/byradio";
    let serve = |more, asc: Value, serials: [i64; 2]| {
        let programs = [episode(6, serials[0]), episode(5, serials[1])];
        let data = json!({"asc": asc, "count": 4, "more": more, "programs": programs});
        bench
            .service
            .say(path, Say::json(json!({"code": 200, "data": data})));
    };
    let ask = |order, from| {
        let page = block_on(bench.api.podcast_episodes(PodcastId(1), order, from));
        let page = page.expect("episodes");
        let numbers: Vec<_> = page.items.iter().map(|episode| episode.number).collect();
        (numbers, page)
    };

    serve(true, json!(false), [9, 7]);
    let (numbers, first) = ask(EpisodeOrder::Latest, None);
    assert_eq!(numbers, [Some(9), Some(7)]);
    assert_eq!(first.total, Some(4));
    let expected = json!({"radioId": "1", "limit": "100", "offset": "0", "asc": "false",
        "updateOrder": "false"});
    assert_eq!(bench.service.last(path).business(), expected);

    let times = [1_700_000_000_002, 1_700_000_000_001];
    serve(false, Value::Null, times);
    let (numbers, second) = ask(EpisodeOrder::Latest, first.next.clone());
    assert_eq!(numbers, [Some(2), Some(1)]);
    assert_eq!(bench.service.last(path).params["offset"], "2");
    assert_eq!(second.next, None);

    let (numbers, _) = ask(EpisodeOrder::Earliest, first.next);
    assert_eq!(numbers, [Some(3), Some(4)]);
    assert_eq!(bench.service.last(path).params["asc"], "true");

    // With one unreadable, nobody knows the places of the others.
    let programs = json!([{"id": "?"}, episode(5, times[0])]);
    let data = json!({"count": 4, "programs": programs});
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": data})));
    assert_eq!(ask(EpisodeOrder::Latest, None).0, [None]);
}

#[test]
fn an_episode_comes_with_its_songs_if_they_can_be_had() {
    let bench = Bench::new();
    let ask = || block_on(bench.api.episode(EpisodeId(5)));
    let rights = json!({"code": 200, "data": [{"id": 9, "st": -200}]});
    bench
        .service
        .say("/api/song/enhance/privilege", Say::json(rights));
    let episode = ask().expect("an episode");
    assert!(episode.songs[0].access.greyed);
    assert_eq!((episode.number, episode.songs.len()), (Some(3), 1));
    assert_eq!(episode.podcast.id, PodcastId(1));

    let tracks = "/api/v1/dj/program/tracks";
    assert_eq!(bench.service.last(tracks).business(), json!({"id": "5"}));
    bench.service.say(tracks, Say::json(json!({"code": 500})));
    assert!(ask().expect("an episode").songs.is_empty());

    let path = "/api/dj/program/detail";
    let nothing = json!({"code": 200, "program": null});
    bench.service.say(path, Say::json(nothing));
    assert_eq!(ask().expect_err("gone").kind, ErrorKind::NotFound);
}

#[test]
fn many_episodes_come_in_the_order_asked_for() {
    let bench = Bench::new();
    let path = "/api/dj/program/batch/detail";
    bench.service.on(path, |request| {
        let ids = request.params["programIds"].as_str().expect("text");
        let ids: Vec<u64> = serde_json::from_str(ids).expect("a list");
        assert!(ids.len() <= 500);
        let found = ids.iter().filter(|&&id| id != 3);
        let data: Vec<Value> = found.map(|&id| episode(id, 1_700_000_000_000)).collect();
        Say::json(json!({"code": 200, "data": data}))
    });
    let mut ids = vec![700, 3, 700];
    ids.extend(1..=600);
    let ids: Vec<EpisodeId> = ids.into_iter().map(EpisodeId).collect();
    let episodes = block_on(bench.api.episodes(ids.clone())).expect("episodes");
    let found: Vec<EpisodeId> = episodes.iter().map(|episode| episode.id).collect();
    let expected: Vec<EpisodeId> = ids.into_iter().filter(|id| id.0 != 3).collect();
    assert_eq!(found, expected);
    assert_eq!(episodes[0].number, None);
    assert_eq!(bench.service.count(path), 2);
}

#[test]
fn episodes_are_found_liked_and_checked() {
    let bench = Bench::signed_in();
    let search = "/api/dj/radio/program/search";
    let reply = json!({"code": 200, "data": [episode(5, 1_700_000_000_000)]});
    bench.service.say(search, Say::json(reply));
    let found = block_on(bench.api.find_episodes(PodcastId(1), "words".into())).expect("episodes");
    assert_eq!((found.len(), found[0].number), (1, None));
    let expected = json!({"radioId": "1", "keyword": "words"});
    assert_eq!(bench.service.last(search).business(), expected);

    for (liked, path) in [
        (true, "/api/resource/like"),
        (false, "/api/resource/unlike"),
    ] {
        bench.service.say(path, Say::json(json!({"code": 200})));
        block_on(bench.api.set_episode_liked(EpisodeId(5), liked)).expect("done");
        let expected = json!({"threadId": "A_DJ_1_5", "checkToken": ""});
        assert_eq!(bench.service.last(path).business(), expected);
    }

    let check = "/api/dj/play/url/check";
    let reply = json!({"code": 200, "data": {"canPlay": false}});
    bench.service.say(check, Say::json(reply));
    assert_eq!(
        block_on(bench.api.can_play_episode(EpisodeId(5))),
        Ok(false)
    );
}

#[test]
fn updates_go_on_from_the_time_of_the_last_one() {
    let bench = Bench::signed_in();
    let path = "/api/social/my/recent/update/voice/list/v1";
    let reply = json!({"code": 200, "data": {"data": [episode(5, 0)], "hasMore": true,
        "updateTime": 1_700_000_000_000_u64}});
    bench.service.say(path, Say::json(reply));
    let first = block_on(bench.api.podcast_updates(None)).expect("episodes");
    assert_eq!(bench.service.last(path).business(), json!({}));
    assert_eq!(first.items.len(), 1);

    let nothing = json!({"code": 200, "data": {"data": null, "hasMore": false,
        "updateTime": null}});
    bench.service.say(path, Say::json(nothing));
    let second = block_on(bench.api.podcast_updates(first.next)).expect("nothing");
    let expected = json!({"updateTime": "1700000000000"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert!(second.items.is_empty() && second.next.is_none());
}

#[test]
fn charts_are_in_the_order_of_their_ranks() {
    let bench = Bench::new();
    let podcasts = "/api/charts/voicelist";
    let reply = json!({"code": 200, "data": [
        {"chartMetaVO": {"rank": 3}, "voicelistMetaVO": {"id": 2, "name": "b"}},
        {"chartMetaVO": {"rank": 2}, "voicelistMetaVO": null},
        {"chartMetaVO": {"rank": 1}, "voicelistMetaVO": {"id": 1, "name": "a"}}]});
    bench.service.say(podcasts, Say::json(reply));
    let top = block_on(bench.api.top_podcasts()).expect("podcasts");
    let ids: Vec<u64> = top.iter().map(|podcast| podcast.id.0).collect();
    assert_eq!(ids, [1, 2]);
    assert_eq!(
        bench.service.last(podcasts).business(),
        json!({"chartType": "7"})
    );

    let episodes = "/api/charts/voice";
    let reply = json!({"code": 200, "data": [
        {"voiceMetaVO": {"id": 5, "radioName": "Podcast", "playCount": 3}}]});
    bench.service.say(episodes, Say::json(reply));
    let whole = "/api/dj/program/batch/detail";
    bench.service.say(whole, Say::json(json!({"code": 500})));
    let ask = || block_on(bench.api.top_episodes()).expect("episodes");
    let top = ask();
    assert_eq!((&*top[0].podcast.title, top[0].play_count), ("Podcast", 3));
    // Which podcast that is stands elsewhere.
    let episode = json!({"id": 5, "radio": {"id": 1, "name": "Podcast", "radioFeeType": 2}});
    let reply = json!({"code": 200, "data": [episode]});
    bench.service.say(whole, Say::json(reply));
    let top = ask();
    assert_eq!((top[0].podcast.id, top[0].play_count), (PodcastId(1), 3));
    assert_eq!(top[0].mark, Some(EpisodeMark::Paid));
    assert_eq!(
        bench.service.last(episodes).business(),
        json!({"chartType": "3"})
    );
}

#[test]
fn categories_lead_to_their_podcasts() {
    let bench = Bench::new();
    let list = "/api/dj/radio/category/list";
    let reply = json!({"code": 200, "data": {"parentCategoryVoList": [
        {"id": "0010", "name": "a", "coverUrl": "p", "desc": "d",
         "subCategoryVO": [{"id": "000", "name": "all"}, {"id": "11", "name": "b"}, {"id": "?"}]},
        {"id": 12, "name": "c", "subCategoryVO": null}]}});
    bench.service.say(list, Say::json(reply));
    let categories = block_on(bench.api.podcast_categories()).expect("categories");
    assert_eq!(categories.len(), 2);
    // The zeros belong to them.
    assert_eq!(&*categories[0].id.0, "0010");
    let parts: Vec<&str> = categories[0].parts.iter().map(|part| &*part.id.0).collect();
    assert_eq!(parts, ["000", "11"]);

    let path = "/api/dj/radio/category/radio/list";
    let reply = json!({"code": 200, "data": {"page": {"cursor": "20", "more": true},
        "radioList": [{"id": "1", "name": "Podcast", "creatorName": "host", "score": "9.5",
            "programCount": 3, "radioType": "podcast", "lastProgram": {"id": 5, "createTime": 6}}]}});
    bench.service.say(path, Say::json(reply));
    let ask = |category: &str, part: Option<&str>, from| {
        let part = part.map(|part| PodcastCategoryId(part.into()));
        block_on(
            bench
                .api
                .podcasts_in(PodcastCategoryId(category.into()), part, from),
        )
    };
    let first = ask("0010", Some("013"), None).expect("podcasts");
    let expected = json!({"cursor": "", "limit": "20", "parentId": "0010", "subId": "013"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert_eq!(first.items[0].id, PodcastId(1));

    // All of them go by the name of the first part, as it is written.
    let listed = bench.service.count(list);
    let first = ask("0010", None, None).expect("podcasts");
    assert_eq!(bench.service.last(path).params["subId"], "000");
    let second = ask("0010", None, first.next).expect("podcasts");
    let expected = json!({"cursor": "20", "limit": "20", "parentId": "0010", "subId": "000"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert_eq!(bench.service.count(list), listed + 1);
    // The same place again would never end.
    assert_eq!(second.next, None);

    for category in ["12", "10"] {
        let error = ask(category, None, None).expect_err("no part to ask for");
        assert_eq!(error.kind, ErrorKind::NotFound);
    }
}
