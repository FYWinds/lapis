//! Background information about songs.

use std::sync::PoisonError;

use lapis_model::{
    Artwork, Catalog, ErrorKind, Library, PlaylistId, PlaylistKind, SongId, SongMemory, SongWiki,
};
use serde_json::{Value, json};

use super::{Bench, LOG, SECRET, block_on, server::Say};

const WIKI: &str = "/api/link/page/parent/relation/construct/info";
const MEMORY: &str = "/api/content/activity/music/first/listen/info";

const SONG: SongId = SongId(7);

fn read(bench: &Bench, blocks: Value) -> SongWiki {
    let reply = json!({"code": 200, "data": {"blocks": blocks}});
    bench.service.say(WIKI, Say::json(reply));
    block_on(bench.api.song_wiki(SONG)).expect("a wiki")
}

fn about(blocks: Value) -> Value {
    json!([{"positionCode": "songDetailNewSongWiki", "rnData": {"blocks": blocks}}])
}

#[test]
fn the_parts_of_a_wiki_are_found_by_their_codes() {
    let bench = Bench::new();
    let element = |title: &str, metas: Value| json!({"title": title, "wikiSubMetaVos": metas});
    let wiki = read(
        &bench,
        json!([
            {"positionCode": "songDetailNewSongWiki", "rnData": {"blocks": [
                {"blockCode": "wikiSubBlockBaseInfoVo", "blockInfo": {"wikiSubElementVos": [
                    {"title": "Genre", "pattern": 1, "wikiSubMetaVos": [
                        {"id": "3", "text": "A"}, {"id": null, "text": "B"}]},
                    {"title": "Tempo", "pattern": 6, "content": "96", "wikiSubMetaVos": null},
                    {"title": "Nothing", "pattern": 1},
                    {"content": "no title"},
                ]}},
                {"blockCode": "wikiSubBlockSongInfoVo", "blockInfo": {
                    "desc": "An introduction",
                    "wikiSubElementVos": [
                        element("Lyrics", json!([{"id": 21, "text": "C"}])),
                        element("Drums", json!([{"text": "D"}])),
                        element("Lyrics", json!([{"id": 0, "text": "E"}])),
                    ],
                }},
                {"blockCode": "wikiSubBlockAwardRecordVo", "blockInfo": {"wikiSubElementVos": [
                    {"title": "Awards", "content": "won", "subTitle": "Best song", "imgUrl": "x"},
                ]}},
                {"blockCode": "wikiSubBlockEntertainmentVo", "blockInfo": null},
                {"blockCode": "somethingNew", "blockInfo": {"wikiSubElementVos": 5}},
            ]}},
            {"positionCode": "songWikiMoreVersions", "rnData": {"moreVersionSongs": [
                {"id": 8}, {"id": 7}, {"id": "9"}, {"id": 8}]}},
            {"positionCode": "songWikiSimSongs", "rnData": {}},
            {"positionCode": "songWikiSimPlaylist", "rnData": {"simPlaylist": [
                {"playlistId": 31, "name": "Related", "trackCount": 12, "playCount": 3}]}},
            {"positionCode": "songWikiPodcast"},
        ]),
    );
    let sent = bench.service.last(WIKI).business();
    assert_eq!(sent["positionCode"], "songWikiMainPosition");
    let place: Value = serde_json::from_str(sent["extJson"].as_str().expect("text")).expect("JSON");
    let current = json!({"current": "7", "scene": "songWiki"});
    assert_eq!(place, json!({"states": {"playingResource": current}}));

    let facts = wiki
        .facts
        .iter()
        .map(|fact| (&*fact.name, fact.values.join("+")));
    let facts: Vec<_> = facts.collect();
    assert_eq!(facts, [("Genre", "A+B".into()), ("Tempo", "96".to_owned())]);
    assert_eq!(wiki.introduction.as_deref(), Some("An introduction"));
    let credits = wiki.credits.iter().map(|credit| {
        let people = credit.people.iter();
        let people: Vec<_> = people.map(|it| (&*it.name, it.id.map(|id| id.0))).collect();
        (&*credit.role, people)
    });
    let credits: Vec<_> = credits.collect();
    // The two entries for one role are merged.
    assert_eq!(
        credits,
        [
            ("Lyrics", vec![("C", Some(21)), ("E", None)]),
            ("Drums", vec![("D", None)]),
        ]
    );
    let award = &wiki.awards[0];
    assert_eq!(
        (&*award.title, award.prize.as_deref(), &award.artwork),
        ("Awards", Some("Best song"), &Artwork::Remote("x".into()))
    );
    // Without the song itself, and each only once.
    assert_eq!(wiki.versions, [SongId(8), SongId(9)]);
    let playlist = &wiki.playlists[0];
    assert_eq!(
        (playlist.id, playlist.kind, playlist.song_count),
        (PlaylistId(31), PlaylistKind::Other, Some(12))
    );
}

#[test]
fn a_song_without_a_wiki_is_not_an_error() {
    let bench = Bench::new();
    for blocks in [
        json!([]),
        json!(null),
        about(json!(null)),
        about(json!([{"blockCode": "wikiSubBlockBaseInfoVo"}])),
        json!([{"positionCode": "songDetailNewSongWiki", "rnData": "text"}]),
    ] {
        assert!(read(&bench, blocks).is_empty());
    }
}

#[test]
fn comments_in_a_wiki_stay_out_of_the_log() {
    // They contain phone numbers and addresses of other users.
    let bench = Bench::new();
    let private = json!({"phone": SECRET, "lastLoginIp": SECRET});
    let comments = json!({"commentList": [{"userProfileData": private}]});
    let wiki = read(
        &bench,
        json!([{"positionCode": "songWikiSongCommentV2",
            "rnData": {"wonderfulComment": comments}}]),
    );
    assert!(wiki.is_empty());
    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(!log.contains(SECRET), "{log}");
}

#[test]
fn a_memory_needs_an_account_and_something_to_remember() {
    let bench = Bench::signed_in();
    let read = |data: Value| {
        let reply = json!({"code": 200, "data": data});
        bench.service.say(MEMORY, Say::json(reply));
        block_on(bench.api.song_memory(SONG)).expect("no error")
    };
    let whole = json!({
        "musicFirstListenDto": {"listenTime": 1_700_000_000_000_i64, "date": "-"},
        "musicTotalPlayDto": {"playCount": 12, "maxPlayTimes": []},
        "musicLikeSongDto": {"like": false, "redTime": null, "redTimeStamp": 0},
        "musicCommentDto": null,
    });
    let memory = SongMemory {
        first_played_at: Some(1_700_000_000_000),
        play_count: Some(12),
        liked_at: None,
    };
    assert_eq!(read(whole), Some(memory));
    assert_eq!(
        bench.service.last(MEMORY).business(),
        json!({"songId": "7"})
    );
    // The service answers like this for a song that was never played.
    for nothing in [
        json!({}),
        json!(null),
        json!({"musicTotalPlayDto": {"playCount": 0}}),
    ] {
        assert_eq!(read(nothing), None);
    }

    let visitor = Bench::new();
    let error = block_on(visitor.api.song_memory(SONG)).expect_err("no account");
    assert_eq!(error.kind, ErrorKind::SignedOut);
    assert_eq!(visitor.service.count(MEMORY), 0);
}
