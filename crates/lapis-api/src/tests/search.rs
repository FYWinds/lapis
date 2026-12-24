//! Keyword search.

use std::sync::PoisonError;

use lapis_model::{Cursor, Exact, Search, SearchKind, SearchQuery};
use serde_json::{Value, json};

use super::{Bench, LOG, SECRET, block_on, server::Say};

const OVERVIEW: &str = "/api/search/pc/complex/page/v3";
const LYRICS: &str = "/api/search/resource/lyric";

fn query() -> SearchQuery {
    SearchQuery::new("some words")
}

#[test]
fn there_is_more_although_the_service_does_not_say_so() {
    let bench = Bench::new();
    // If the answer does not say whether there is more, the total decides.
    let found = json!({"albums": [{"id": 6}, {"name": "lost"}], "albumCount": 5});
    let answer = json!({"code": 200, "result": found});
    let path = "/api/v1/search/album/get";
    bench.service.say(path, Say::json(answer));
    let albums = block_on(bench.api.search_albums(query(), None)).expect("albums");
    assert_eq!(albums.next, Some(Cursor::new("2")));

    // `more` is false although there is more.
    let found = json!({"song": {"id": 1}, "highlightText": "words",
        "matchedLyric": "a\nwith words\nb"});
    let data = json!({"resources": [found], "totalCount": 60, "more": false});
    let answer = json!({"code": 200, "data": data});
    bench.service.say(LYRICS, Say::json(answer));
    let lyrics = block_on(bench.api.search_lyrics(query(), None)).expect("lyrics");
    assert_eq!(&*lyrics.items[0].line, "with words");
    assert_eq!(lyrics.next, Some(Cursor::new("1")));
}

#[test]
fn an_overview_has_what_can_be_read_of_it() {
    let bench = Bench::new();
    let block =
        |code: &str, info: Value| json!({"blockCode": code, "resources": [{"baseInfo": info}]});
    let artist = json!({"artistDTO": {"id": 5, "name": "A"}});
    let blocks = [
        block(
            "search_block_correction",
            json!({"queryRewriteDTO": {
                "type": "query_correct", "keyword": "some words", "rewriteQuery": "same words",
                "searchQcReminder": {"qcReminderChannel": "back_1"}}}),
        ),
        block("search_block_artist", artist.clone()),
        block("search_block_album", json!({"albumData": "?"})),
        block("search_block_new", json!(null)),
        block("search_block_song", json!({"simpleSongData": {"id": 1}})),
        block("search_block_artist", artist),
        json!({}),
    ];
    // The code means failure, but there are results.
    let answer = json!({"code": 599, "data": {"blocks": blocks}});
    bench.service.say(OVERVIEW, Say::json(answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    let correction = found.corrected.expect("a correction");
    assert_eq!(&*correction.words, "same words");
    assert_eq!(correction.original.exact, Some(Exact::new("back_1")));
    assert_eq!(found.songs.items.len(), 1);
    // One kind is unreadable, and one is there twice.
    assert_eq!(found.order, [SearchKind::Artists, SearchKind::Songs]);
}

#[test]
fn who_asked_does_not_get_into_errors_and_logs() {
    let bench = Bench::new();
    // Answers to searches repeat who sent the request, and from where.
    let who = json!({"deviceId": SECRET, "userId": SECRET, "ip": SECRET, "header": {"ip": SECRET}});
    let mut answers = Vec::new();
    for (code, data) in [
        (
            200,
            json!({"resources": [who], "blocks": [who], "logInfo": who}),
        ),
        (200, json!({"resources": who, "blocks": SECRET})),
        (500, who.clone()),
    ] {
        answers.push(json!({"code": code, "data": data, "extra": who}));
    }
    // Text in place of an object.
    answers.push(json!({"code": 200, "data": SECRET}));
    for answer in answers {
        bench.service.say(OVERVIEW, Say::json(answer.clone()));
        bench.service.say(LYRICS, Say::json(answer));
        let errors = [
            block_on(bench.api.search(query())).err(),
            block_on(bench.api.search_lyrics(query(), None)).err(),
        ];
        for error in errors {
            let error = error.expect("nothing to show");
            assert!(!format!("{error:?}").contains(SECRET), "{error:?}");
        }
    }
    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(log.contains(LYRICS) && !log.contains(SECRET));
}

#[test]
fn podcasts_are_found_although_the_service_repeats_itself() {
    let bench = Bench::new();
    // `json!` cannot write duplicate fields.
    let podcast = r#"{"id":4,"name":"Show","subed":false,"programCount":2,"subed":false}"#;
    let info = format!(r#"{{"baseInfo":{{"pubDJRadioData":{podcast}}}}}"#);
    let block = format!(r#"{{"blockCode":"search_block_voicelist","resources":[{info}]}}"#);
    // There are duplicate fields at the top level as well.
    let answer = format!(r#"{{"code":200,"code":200,"data":{{"blocks":[{block}]}}}}"#);
    bench.service.say(OVERVIEW, Say::text(&answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    assert_eq!(found.podcasts.items[0].episode_count, 2);
}
