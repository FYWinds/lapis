//! Finding things by words.

use lapis_model::{
    BestMatch, Cursor, ErrorKind, Page, PlaylistId, Search, SearchQuery, Song, SongId, Tag,
};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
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

fn query(exact: bool) -> SearchQuery {
    SearchQuery {
        words: "some words".into(),
        exact,
    }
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
        block_on(bench.api.search_songs(query(false), from)).expect("songs")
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
    let error = block_on(bench.api.search_songs(query(false), elsewhere)).expect_err("a cursor");
    assert_eq!(error.kind, ErrorKind::Protocol);
    assert_eq!(bench.service.count(SONGS), sent);
}

#[test]
fn insisting_on_the_words_turns_the_correction_off() {
    let bench = Bench::new();
    block_on(bench.api.search_songs(query(true), None)).expect("songs");
    assert_eq!(bench.last()["needCorrect"], "false");

    let none = json!({"code": 200, "result": {}});
    bench
        .service
        .say("/api/v1/search/album/get", Say::json(none));
    let albums = block_on(bench.api.search_albums(query(true), None)).expect("albums");
    assert!(albums.items.is_empty() && albums.next.is_none());
    assert_eq!(
        bench.last(),
        json!({"s": "some words", "limit": "10", "offset": "0", "queryCorrect": "false"})
    );

    bench
        .service
        .say(OVERVIEW, Say::json(json!({"code": 200, "data": null})));
    block_on(bench.api.search(query(true))).expect("nothing");
    assert_eq!(bench.last()["needCorrect"], "false");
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
    let albums = block_on(bench.api.search_albums(query(false), None)).expect("albums");
    assert_eq!((albums.items.len(), albums.total), (1, Some(5)));
    assert_eq!(albums.next, Some(Cursor::new("2")));

    say(
        "/api/v1/search/artist/get",
        "result",
        json!({"artists": [{"id": 5, "name": "A"}], "artistCount": 1, "hasMore": false}),
    );
    let artists = block_on(bench.api.search_artists(query(false), None)).expect("artists");
    assert_eq!((artists.items.len(), artists.next), (1, None));
    assert_eq!(bench.last()["limit"], "20");

    say(
        "/api/v1/search/user/get",
        "result",
        json!({"userprofiles": [{"userId": 8, "nickname": "o"}, {}], "userprofileCount": "?",
               "hasMore": true}),
    );
    let users = block_on(bench.api.search_users(query(false), None)).expect("users");
    assert_eq!((users.items.len(), users.total), (1, None));
    assert_eq!(users.next, Some(Cursor::new("2")));

    say(
        "/api/v1/search/playlist/get",
        "result",
        json!({"playlists": [{"id": 12, "name": "P"}], "playlistCount": 1, "hasMore": false}),
    );
    let lists = block_on(bench.api.search_playlists(query(false), None)).expect("playlists");
    assert_eq!(lists.items[0].id, PlaylistId(12));

    say(
        "/api/search/voicelist/get",
        "data",
        json!({"resources": [{"baseInfo": {"id": 4, "name": "Show"}}], "hasMore": false}),
    );
    let podcasts = block_on(bench.api.search_podcasts(query(false), None)).expect("podcasts");
    assert_eq!(&*podcasts.items[0].title, "Show");

    say(
        "/api/search/voice/get",
        "data",
        json!({"resources": [{"baseInfo": {"id": 41, "name": "Talk"}}], "hasMore": false}),
    );
    let episodes = block_on(bench.api.search_episodes(query(false), None)).expect("episodes");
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
    let lyrics = block_on(bench.api.search_lyrics(query(false), None)).expect("lyrics");
    assert_eq!(&*lyrics.items[0].line, "with words");
    assert_eq!(lyrics.next, Some(Cursor::new("1")));
}

#[test]
fn a_search_that_fails_says_so() {
    let bench = Bench::new();
    let failure = |answer: Value| {
        bench.service.say(SONGS, Say::json(answer));
        block_on(bench.api.search_songs(query(false), None)).expect_err("a failure")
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
            "type": "query_correct", "keyword": "some words", "rewriteQuery": "same words"}})),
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
        one("search_block_voicelist", json!({"pubDJRadioData": {"id": 4, "name": "Show"}})),
        one("search_block_voice", json!({"pubDJProgramData": {"id": 41, "name": "Talk"}})),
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
    let found = block_on(bench.api.search(query(false))).expect("an overview");
    assert_eq!(
        bench.last(),
        json!({"keyword": "some words", "scene": "normal", "needCorrect": "true",
               "channel": "typing", "bizQueryInfo": ""})
    );
    assert_eq!(found.corrected.as_deref(), Some("same words"));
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
fn results_count_although_the_code_is_a_failure() {
    let bench = Bench::new();
    let answer = json!({"code": 599, "data": {"blocks": overview()}});
    bench.service.say(OVERVIEW, Say::json(answer));
    let found = block_on(bench.api.search(query(false))).expect("an overview");
    assert_eq!(found.songs.items.len(), 1);

    bench.service.say(OVERVIEW, Say::json(json!({"code": 599})));
    let error = block_on(bench.api.search(query(false))).expect_err("nothing in it");
    assert_eq!(error.kind, ErrorKind::Server);
}

#[test]
fn hot_words_are_those_of_the_first_chart() {
    let bench = Bench::new();
    let path = "/api/search/pc/chart/list";
    let answer = json!({"code": 200, "data": {
        "tabInfo": {"list": [{"id": "one#@#"}, {"id": "two#@#"}]},
        "items": {"two#@#": [{"searchWord": "other"}],
                  "one#@#": [{"searchWord": "b"}, {"searchWord": null}, {"searchWord": "a"}]},
    }});
    bench.service.say(path, Say::json(answer));
    let words = block_on(bench.api.hot_searches()).expect("words");
    assert_eq!(words, ["b".into(), "a".into()]);

    let answer = json!({"code": 200, "data": {"itemInfo": {"itemList": [{"searchWord": "c"}]}}});
    bench.service.say(path, Say::json(answer));
    assert_eq!(block_on(bench.api.hot_searches()), Ok(vec!["c".into()]));
}

#[test]
fn suggestions_are_words_to_go_on_with() {
    let bench = Bench::new();
    let path = "/api/search/pc/suggest/keyword/get";
    let marks = r#"[{"text":"so","highLighted":true},{"text":"me","highLighted":false}]"#;
    let answer = json!({"code": 200, "data": {"suggests": [
        {"keyword": "some", "highLightInfo": marks, "resourceType": "entity_card"},
        {"keyword": "some", "highLightInfo": null, "resourceType": null},
        {"keyword": "sole", "highLightInfo": "?"},
        {"keyword": null},
    ]}});
    bench.service.say(path, Say::json(answer));
    let found = block_on(bench.api.suggestions("so".into())).expect("suggestions");
    let words: Vec<_> = found.iter().map(|s| (&*s.words, s.hits.len())).collect();
    assert_eq!(words, [("some", 1), ("sole", 0)]);
    assert_eq!(found[0].hits[0], 0..2);
    assert_eq!(bench.last(), json!({"keyword": "so"}));

    assert_eq!(block_on(bench.api.suggestions(" ".into())), Ok(Vec::new()));
    assert_eq!(bench.service.count(path), 1);
}
