//! Finding things by words.

use std::sync::PoisonError;

use lapis_model::{
    AlbumId, BestMatch, Cursor, ErrorKind, Exact, HotMark, HotSearch, Page, PlaylistId, PodcastId,
    Search, SearchKind, SearchQuery, Song, SongId, Suggestions, Tag,
};
use serde_json::{Value, json};

use super::{
    Bench, LOG, SECRET, block_on,
    server::{Say, Service},
};

const OVERVIEW: &str = "/api/search/pc/complex/page/v3";
const SONGS: &str = "/api/search/song/list/page";

pub fn serve(service: &Service) {
    // Twelve songs, of which one cannot be read.
    service.on(SONGS, |request| {
        let number = |name: &str| -> u64 {
            let text = request.params[name].as_str().expect("text");
            text.parse().expect("a number")
        };
        let (offset, limit) = (number("offset"), number("limit"));
        let resources: Vec<Value> = (offset + 1..=12)
            .take(limit as usize)
            .map(|id| match id {
                3 => json!({"baseInfo": {"simpleSongData": null}}),
                _ => json!({"baseInfo": {"simpleSongData": {
                    "id": id, "name": "found", "privilege": {"id": id, "fee": 1, "pl": 1}}}}),
            })
            .collect();
        Say::json(json!({"code": 200, "data": {
            "resources": resources, "totalCount": 12, "hasMore": offset + limit < 12}}))
    });
}

fn query() -> SearchQuery {
    SearchQuery::new("some words")
}

impl Bench {
    fn last(&self) -> Value {
        self.service.seen().last().expect("a request").business()
    }
}

#[test]
fn songs_come_page_by_page() {
    let bench = Bench::new();
    let songs = |from: Option<Cursor>| -> Page<Song> {
        block_on(bench.api.search_songs(query(), from)).expect("songs")
    };
    let first = songs(None);
    assert_eq!((first.items.len(), first.total), (9, Some(12)));
    assert_eq!(first.items[0].access.tag, Some(Tag::Vip));
    assert_eq!(
        bench.last(),
        json!({"keyword": "some words", "scene": "normal", "limit": "10", "offset": "0",
               "needCorrect": "true", "channel": "typing", "checkToken": ""})
    );
    let second = songs(first.next);
    let ids: Vec<SongId> = second.items.iter().map(|song| song.id).collect();
    assert_eq!(ids, [11, 12].map(SongId));
    assert_eq!(second.next, None);

    let sent = bench.service.count(SONGS);
    let elsewhere = Some(Cursor::new("?"));
    let error = block_on(bench.api.search_songs(query(), elsewhere)).expect_err("a cursor");
    assert_eq!(error.kind, ErrorKind::Protocol);
    assert_eq!(bench.service.count(SONGS), sent);
}

#[test]
fn insisting_on_the_words_turns_the_correction_off() {
    let bench = Bench::new();
    let insisting = || SearchQuery {
        exact: Some(Exact::new("back_1")),
        ..query()
    };
    let is_exact = |sent: Value| {
        assert_eq!(sent["needCorrect"], "false");
        assert_eq!(sent["channel"], "back_1");
    };
    block_on(bench.api.search_songs(insisting(), None)).expect("songs");
    is_exact(bench.last());

    let none = json!({"code": 200, "result": {}});
    bench
        .service
        .say("/api/v1/search/album/get", Say::json(none));
    let albums = block_on(bench.api.search_albums(insisting(), None)).expect("albums");
    assert!(albums.items.is_empty() && albums.next.is_none());
    assert_eq!(
        bench.last(),
        json!({"s": "some words", "limit": "10", "offset": "0", "queryCorrect": "false"})
    );

    bench
        .service
        .say(OVERVIEW, Say::json(json!({"code": 200, "data": null})));
    block_on(bench.api.search(insisting())).expect("nothing");
    is_exact(bench.last());
}

#[test]
fn every_kind_is_read_from_its_own_place() {
    let bench = Bench::new();
    let say = |path: &str, place: &str, found: Value| {
        bench
            .service
            .say(path, Say::json(json!({"code": 200, place: found})));
    };

    // Without a word about more, the total tells.
    say(
        "/api/v1/search/album/get",
        "result",
        json!({"albums": [{"id": 6, "name": "B"}, {"name": "lost"}], "albumCount": 5}),
    );
    let albums = block_on(bench.api.search_albums(query(), None)).expect("albums");
    assert_eq!((albums.items.len(), albums.total), (1, Some(5)));
    assert_eq!(albums.next, Some(Cursor::new("2")));

    say(
        "/api/v1/search/artist/get",
        "result",
        json!({"artists": [{"id": 5, "name": "A"}], "artistCount": 1, "hasMore": false}),
    );
    let artists = block_on(bench.api.search_artists(query(), None)).expect("artists");
    assert_eq!((artists.items.len(), artists.next), (1, None));
    assert_eq!(bench.last()["limit"], "20");

    say(
        "/api/v1/search/user/get",
        "result",
        json!({"userprofiles": [{"userId": 8, "nickname": "o"}, {}], "userprofileCount": "?",
               "hasMore": true}),
    );
    let users = block_on(bench.api.search_users(query(), None)).expect("users");
    assert_eq!((users.items.len(), users.total), (1, None));
    assert_eq!(users.next, Some(Cursor::new("2")));

    say(
        "/api/v1/search/playlist/get",
        "result",
        json!({"playlists": [{"id": 12, "name": "P"}], "playlistCount": 1, "hasMore": false}),
    );
    let lists = block_on(bench.api.search_playlists(query(), None)).expect("playlists");
    assert_eq!(lists.items[0].id, PlaylistId(12));

    say(
        "/api/search/voicelist/get",
        "data",
        json!({"resources": [{"baseInfo": {"id": 4, "name": "Show"}}], "hasMore": false}),
    );
    let podcasts = block_on(bench.api.search_podcasts(query(), None)).expect("podcasts");
    assert_eq!(&*podcasts.items[0].title, "Show");

    say(
        "/api/search/voice/get",
        "data",
        json!({"resources": [{"baseInfo": {"id": 41, "name": "Talk"}}], "hasMore": false}),
    );
    let episodes = block_on(bench.api.search_episodes(query(), None)).expect("episodes");
    assert_eq!(&*episodes.items[0].title, "Talk");
    assert_eq!(
        bench.last(),
        json!({"keyword": "some words", "scene": "normal", "limit": "10", "offset": "0"})
    );

    // Its `more` is false while there is more.
    say(
        "/api/search/resource/lyric",
        "data",
        json!({"resources": [{"song": {"id": 1}, "highlightText": "words",
                              "matchedLyric": "a\nwith words\nb"}],
               "totalCount": 60, "more": false}),
    );
    let lyrics = block_on(bench.api.search_lyrics(query(), None)).expect("lyrics");
    assert_eq!(&*lyrics.items[0].line, "with words");
    assert_eq!(lyrics.next, Some(Cursor::new("1")));
}

#[test]
fn a_search_that_fails_says_so() {
    let bench = Bench::new();
    let failure = |answer: Value| {
        bench.service.say(SONGS, Say::json(answer));
        block_on(bench.api.search_songs(query(), None)).expect_err("a failure")
    };
    let error = failure(json!({"code": 405, "message": "slow down"}));
    assert_eq!(error.kind, ErrorKind::Server);
    assert_eq!(error.notice.as_deref(), Some("slow down"));
    let error = failure(json!({"code": 200, "data": {"resources": {"a": 1}}}));
    assert_eq!(error.kind, ErrorKind::Protocol);
}

fn overview() -> Value {
    let one =
        |code: &str, info: Value| json!({"blockCode": code, "resources": [{"baseInfo": info}]});
    json!([
        one("search_block_correction", json!({"queryRewriteDTO": {
            "type": "query_correct", "keyword": "some words", "rewriteQuery": "same words",
            "searchQcReminder": {"qcReminderChannel": "back_1", "qcReminders": []}}})),
        {"blockCode": "search_block_best_match", "resources": [
            {"type": "mv", "baseInfo": {"squareFeedDto": {}}},
            {"type": "artist", "baseInfo": {"artistDTO": {"id": 5, "name": "A"}}},
            {"type": "playlist", "baseInfo": {"pubPlaylistData": {"id": 12}}},
        ]},
        {"blockCode": "search_block_song", "more": {"text": "查看全部302首单曲", "totalHit": null},
         "resources": [{"baseInfo": {"simpleSongData": {"id": 1}}}, {"baseInfo": {}}]},
        one("search_block_playlist", json!({"pubPlaylistData": {"id": 12}, "playCount": 9})),
        one("search_block_album", json!({"albumData": "?"})),
        one("search_block_artist", json!({"artistDTO": {"id": 5, "name": "A"}})),
        one("search_block_voicelist", json!({"pubDJRadioData": {"id": 4, "name": "Show",
            "category": "", "categoryId": 0, "desc": "", "shortName": "", "subed": false}})),
        one("search_block_voice", json!({"pubDJProgramData": {"id": 41, "name": "Talk",
            "songs": null, "category": null,
            "radio": {"id": 4, "name": "Show", "dj": null, "subed": false}}})),
        one("search_block_user", json!({"pubUserProfileData": {"userId": 8, "nickname": "o"}})),
        one("search_block_new", json!(null)),
        {},
    ])
}

#[test]
fn an_overview_has_a_little_of_everything() {
    let bench = Bench::new();
    let answer = json!({"code": 200, "data": {"blocks": overview()}});
    bench.service.say(OVERVIEW, Say::json(answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    assert_eq!(
        bench.last(),
        json!({"keyword": "some words", "scene": "normal", "needCorrect": "true",
               "channel": "typing", "bizQueryInfo": ""})
    );
    let correction = found.corrected.as_ref().expect("a correction");
    assert_eq!(&*correction.words, "same words");
    let original = &correction.original;
    assert_eq!(&*original.words, "some words");
    assert_eq!(original.exact, Some(Exact::new("back_1")));
    assert!(matches!(&found.best, Some(BestMatch::Artist(artist)) if artist.id.0 == 5));
    assert_eq!((found.songs.items.len(), found.songs.total), (1, Some(302)));
    assert_eq!(found.playlists.items[0].play_count, 9);
    // Its only record is unreadable, which is no reason to lose the others.
    assert!(found.albums.items.is_empty());
    assert_eq!(found.artists.items.len(), 1);
    assert_eq!(found.podcasts.items.len(), 1);
    assert_eq!(found.episodes.items.len(), 1);
    assert_eq!(found.users.items.len(), 1);
}

#[test]
fn the_service_says_what_comes_first() {
    let bench = Bench::new();
    let mut blocks = overview();
    let blocks = blocks.as_array_mut().expect("a list");
    blocks.reverse();
    blocks.push(blocks[2].clone());
    let answer = json!({"code": 200, "data": {"blocks": blocks}});
    bench.service.say(OVERVIEW, Say::json(answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    // The albums are unreadable, and one kind is there twice.
    use SearchKind::*;
    assert_eq!(
        found.order,
        [Users, Episodes, Podcasts, Artists, Playlists, Songs]
    );
}

#[test]
fn results_count_although_the_code_is_a_failure() {
    let bench = Bench::new();
    let answer = json!({"code": 599, "data": {"blocks": overview()}});
    bench.service.say(OVERVIEW, Say::json(answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    assert_eq!(found.songs.items.len(), 1);

    bench.service.say(OVERVIEW, Say::json(json!({"code": 599})));
    let error = block_on(bench.api.search(query())).expect_err("nothing in it");
    assert_eq!(error.kind, ErrorKind::Server);
}

#[test]
fn hot_words_are_those_of_the_first_chart() {
    let bench = Bench::new();
    let path = "/api/search/pc/chart/list";
    let answer = json!({"code": 200, "data": {
        "tabInfo": {"list": [{"id": "one#@#"}, {"id": "two#@#"}]},
        "items": {"two#@#": [{"searchWord": "other"}],
                  "one#@#": [{"searchWord": "b", "iconType": 4}, {"searchWord": null},
                            {"searchWord": "a", "iconType": 6}]},
    }});
    bench.service.say(path, Say::json(answer));
    let words = block_on(bench.api.hot_searches()).expect("words");
    let hot = |words: &str, mark| HotSearch {
        words: words.into(),
        mark,
    };
    assert_eq!(words, [hot("b", Some(HotMark::Blazing)), hot("a", None)]);

    let answer = json!({"code": 200, "data": {"itemInfo": {"itemList": [{"searchWord": "c"}]}}});
    bench.service.say(path, Say::json(answer));
    assert_eq!(block_on(bench.api.hot_searches()), Ok(vec![hot("c", None)]));
}

#[test]
fn suggestions_are_words_to_go_on_with() {
    let bench = Bench::new();
    let path = "/api/search/pc/suggest/keyword/get";
    let marks = r#"[{"text":"so","highLighted":true},{"text":"me","highLighted":false}]"#;
    let answer = json!({"code": 200, "data": {"suggests": [
        {"keyword": "Somebody", "relatedResource": {"baseInfo": {"artistDTO": {"id": 5, "name": "A"}}}},
        {"keyword": "Something", "relatedResource": {"baseInfo": {"albumData": {"id": 6}}}},
        {"keyword": "Some show", "relatedResource": {"baseInfo": {"pubDJRadioData": {"id": 4}}}},
        {"keyword": "some", "highLightInfo": marks, "resourceType": "entity_card",
         "relatedResource": {"baseInfo": {"simpleSongData": {"id": 1}}}},
        {"keyword": "some", "highLightInfo": null, "resourceType": null},
        {"keyword": "sole", "highLightInfo": "?"},
        {"keyword": null},
    ]}});
    bench.service.say(path, Say::json(answer));
    let found = block_on(bench.api.suggestions("so".into())).expect("suggestions");
    let [
        BestMatch::Artist(artist),
        BestMatch::Album(album),
        BestMatch::Podcast(podcast),
    ] = &found.direct[..]
    else {
        panic!("{:?}", found.direct);
    };
    assert_eq!(
        (artist.id.0, album.id, podcast.id),
        (5, AlbumId(6), PodcastId(4))
    );
    let found = found.words;
    let words: Vec<_> = found.iter().map(|s| (&*s.words, s.hits.len())).collect();
    assert_eq!(words, [("some", 1), ("sole", 0)]);
    assert_eq!(found[0].hits[0], 0..2);
    assert_eq!(bench.last(), json!({"keyword": "so"}));

    assert_eq!(
        block_on(bench.api.suggestions(" ".into())),
        Ok(Suggestions::default())
    );
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn who_asked_does_not_get_into_errors_and_logs() {
    let bench = Bench::new();
    // Answers to searches repeat who asked, and from where.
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
    // The whole of it in the place of something else.
    answers.push(json!({"code": 200, "data": SECRET}));
    let lyrics = "/api/search/resource/lyric";
    for answer in answers {
        bench.service.say(OVERVIEW, Say::json(answer.clone()));
        bench.service.say(lyrics, Say::json(answer));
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
    assert!(log.contains(lyrics) && !log.contains(SECRET));
}

#[test]
fn podcasts_are_found_although_the_service_repeats_itself() {
    let bench = Bench::new();
    // `json!` cannot write a field twice.
    let podcast = r#"{"id":4,"name":"Show","subed":false,"programCount":2,"subed":false}"#;
    let blocks = format!(
        r#"[{{"blockCode":"search_block_voicelist","more":{{"text":"查看全部41个播客","totalHit":null}},
             "resources":[{{"baseInfo":{{"pubDJRadioData":{podcast}}}}}]}},
            {{"blockCode":"search_block_voice","resources":[
                {{"baseInfo":{{"pubDJProgramData":{{"id":41,"name":"Talk","radio":{podcast}}}}}}}]}}]"#
    );
    let answer = format!(r#"{{"code":200,"data":{{"blocks":{blocks}}}}}"#);
    bench.service.say(OVERVIEW, Say::text(&answer));
    let found = block_on(bench.api.search(query())).expect("an overview");
    assert_eq!(
        (found.podcasts.items.len(), found.podcasts.total),
        (1, Some(41))
    );
    assert_eq!(found.podcasts.items[0].episode_count, 2);
    let podcast = &found.episodes.items[0].podcast;
    assert_eq!((podcast.id, &*podcast.title), (PodcastId(4), "Show"));
}
