//! Songs, albums and artists looked up by ID.

use std::time::Duration;

use lapis_model::{AlbumId, ArtistId, Block, Catalog, FileTags, Playability, SongId};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/v6/playlist/detail", |request| {
        assert_eq!(request.params["n"], "0", "songs are requested separately");
        let playlist = json!({
            "id": 10, "name": "Liked", "userId": 7, "description": "", "tags": null,
            "createTime": 1, "updateTime": 2, "trackCount": 3, "cloudTrackCount": 1,
            "trackIds": [
                {"id": 1, "at": 1000}, {"id": 2, "at": 900}, {"id": 3}, {"id": 4, "at": 700},
            ],
            "tracks": [],
        });
        Say::json(json!({"code": 200, "playlist": playlist, "privileges": []}))
    });
    service.on("/api/playlist/v4/detail", |_| {
        Say::json(json!({"code": 200, "playlist": {
            "id": 12, "name": "Theirs", "userId": 8, "subscribed": null, "tracks": [],
            "trackIds": [{"id": 1, "at": 1}, {"id": 2, "at": 1}],
        }}))
    });
    service.on("/api/v3/song/detail", |request| {
        Say::json(songs(request.params["c"].as_str().expect("text")))
    });
}

/// Songs exist unless their ID ends in two zeros. Song 4 is a file that is not
/// in the catalog.
fn songs(wanted: &str) -> Value {
    let wanted: Vec<Value> = serde_json::from_str(wanted).expect("a list");
    let ids: Vec<u64> = wanted
        .iter()
        .map(|song| {
            song["id"]
                .as_str()
                .expect("text")
                .parse()
                .expect("a number")
        })
        .collect();
    let songs: Vec<Value> = ids
        .iter()
        .filter(|id| *id % 100 != 0)
        .map(|id| match id {
            4 => json!({"id": 4, "name": null, "ar": [{"id": 0, "name": null}], "al": null,
                        "pc": {"sn": "uploaded", "ar": "me", "fn": "uploaded.mp3"}}),
            _ => json!({"id": id, "name": id.to_string(), "ar": [], "dt": 1}),
        })
        .collect();
    let privileges: Vec<Value> = ids.iter().map(|id| json!({"id": id, "pl": 1})).collect();
    json!({"code": 200, "songs": songs, "privileges": privileges})
}

#[test]
fn a_song_is_read_with_what_the_account_may_do() {
    let bench = Bench::signed_in();
    let songs = json!([{"id": 1}, {"id": 2}, {"id": {"unexpected": true}}]);
    // Matched by ID, because the order is different.
    let privileges = json!([{"id": 2, "st": -200}, {"id": 1, "pl": 320_000}]);
    let answer = json!({"code": 200, "songs": songs, "privileges": privileges});
    bench.service.say("/api/v3/song/detail", Say::json(answer));

    // The third song is unreadable and left out. The others are not affected.
    let ids = [1, 2, 3].map(SongId).to_vec();
    let songs = block_on(bench.api.songs(ids)).expect("songs");
    let play: Vec<_> = songs.iter().map(|song| song.access.play).collect();
    let blocked = Playability::Blocked(Block::NoCopyright);
    assert_eq!(play, [Playability::Playable, blocked]);
}

#[test]
fn the_same_recording_stands_in_for_a_song_that_is_not_given() {
    let bench = Bench::signed_in();
    // For the last one there is only a different recording.
    let songs = [(1, 1), (2, 1), (3, 1), (4, 3)]
        .map(|(id, kind)| json!({"id": id, "noCopyrightRcmd": {"type": kind, "songId": id + 10}}));
    let privileges = json!([
        {"id": 1, "st": -200},
        {"id": 2, "fee": 4},
        {"id": 3, "pl": 320_000},
        {"id": 4, "st": -200},
    ]);
    let answer = json!({"code": 200, "songs": songs, "privileges": privileges});
    bench.service.say("/api/v3/song/detail", Say::json(answer));

    let songs = block_on(bench.api.songs((1..=4).map(SongId).collect())).expect("songs");
    let stand_ins: Vec<_> = songs.iter().map(|song| song.access.stand_in).collect();
    let expected = [Some(SongId(11)), None, None, None];
    assert_eq!(stand_ins, expected, "only for songs that cannot be bought");
    assert_eq!(songs[0].access.play, Playability::Playable);
}

#[test]
fn many_songs_come_in_batches_and_in_order() {
    let bench = Bench::signed_in();
    // All of these exist except the multiples of 100.
    let mut ids: Vec<SongId> = (1001..2101).rev().map(SongId).collect();
    ids.push(SongId(1001));
    let songs = block_on(bench.api.songs(ids.clone())).expect("songs");
    let expected: Vec<SongId> = ids.into_iter().filter(|id| id.0 % 100 != 0).collect();
    let got: Vec<SongId> = songs.iter().map(|song| song.id).collect();
    assert_eq!(got, expected);

    let mut sizes: Vec<usize> = bench
        .service
        .seen()
        .iter()
        .filter(|request| request.path == "/api/v3/song/detail")
        .map(|request| {
            let list = request.params["c"].as_str().expect("text");
            serde_json::from_str::<Vec<Value>>(list)
                .expect("a list")
                .len()
        })
        .collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [100, 500, 500]);

    // A batch with nothing readable does not affect the others.
    bench.service.on("/api/v3/song/detail", |request| {
        let wanted = request.params["c"].as_str().expect("text");
        if wanted.contains(r#""3""#) {
            return Say::json(json!({"code": 200, "songs": [{"name": "?"}]}));
        }
        Say::json(self::songs(wanted))
    });
    let ids: Vec<SongId> = (1001..1501).chain([3]).map(SongId).collect();
    assert_eq!(
        block_on(bench.api.songs(ids)).expect("the others").len(),
        496 - 1
    );
    block_on(bench.api.songs(vec![SongId(3)])).expect_err("nothing at all");
}

#[test]
fn an_album_can_do_without_its_numbers() {
    let bench = Bench::signed_in();
    let page = "/api/album/v3/detail";
    let album = json!({"code": 200, "album": {"id": 6, "name": "B"},
        "songs": [{"id": 1}, {"id": 2}], "preSellSongIds": [2]});
    bench.service.say(page, Say::json(album));
    let rights = json!([{"id": 1, "pl": 320_000}, {"id": 2, "st": -200}]);
    let rights = json!({"code": 200, "data": rights});
    bench.service.say("/api/album/privilege", Say::json(rights));
    bench
        .service
        .say("/api/album/detail/dynamic", Say::Status(502));

    let album = block_on(bench.api.album(AlbumId(6))).expect("an album");
    assert!(album.stats.is_none());
    let play: Vec<_> = album.songs.iter().map(|song| song.access.play).collect();
    let unreleased = Playability::Blocked(Block::Unreleased);
    assert_eq!(play, [Playability::Playable, unreleased]);
}

#[test]
fn an_artist_is_followed_when_the_latest_answer_says_so() {
    let bench = Bench::signed_in();
    // The page may have been cached for all users.
    let page = json!({"code": 200, "artist": {"id": 5, "name": "A", "followed": false}});
    bench.service.say("/api/artist/v3/detail", Say::json(page));
    let now = json!({"code": 200, "followed": true});
    bench
        .service
        .say("/api/artist/detail/dynamic", Say::json(now));
    let read = block_on(bench.api.artist(ArtistId(5))).expect("an artist");
    assert!(read.followed);
}

#[test]
fn files_get_their_songs_by_place() {
    let bench = Bench::new();
    let path = "/api/search/match/new";
    // Matches files whose title is a number to the song with that ID, in
    // reverse order.
    bench.service.on(path, |request| {
        let files = request.params["songs"].as_str().expect("text");
        let files: Vec<Value> = serde_json::from_str(files).expect("a list");
        let (mut ids, mut songs) = (Vec::new(), Vec::new());
        for file in files.iter().rev() {
            let title = file["title"].as_str().expect("a title");
            let song = match title.parse::<u64>() {
                Ok(id) => json!({"id": id, "name": title}),
                Err(_) if title == "episode" => json!({"id": 1002, "djProgramId": 9}),
                Err(_) => continue,
            };
            ids.push(file["persistId"].clone());
            songs.push(song);
        }
        Say::json(json!({"code": 200, "result": {"ids": ids, "songs": songs}}))
    });
    let file = |title: &str| FileTags {
        title: title.into(),
        duration: Duration::from_secs(61),
        ..FileTags::default()
    };
    let mut files = vec![file("1001"), file("unknown"), file(""), file("episode")];
    files.extend((1010..1060).map(|id| file(&id.to_string())));
    let songs = block_on(bench.api.identify(files)).expect("an answer");
    let ids: Vec<Option<u64>> = songs
        .iter()
        .map(|song| song.as_ref().map(|song| song.id.0))
        .collect();
    assert_eq!(ids[..4], [Some(1001), None, None, None]);
    assert!(ids[4..].iter().copied().eq((1010..1060).map(Some)));
    assert_eq!(bench.service.count(path), 2);
}

#[test]
fn the_chorus_is_known_for_the_songs_that_have_one() {
    let bench = Bench::signed_in();
    bench.service.on("/api/song/chorus", |request| {
        let ids = request.params["ids"].as_str().expect("text");
        let ids: Vec<String> = serde_json::from_str(ids).expect("a list");
        assert!(ids.len() <= 500, "more are rejected");
        let chorus: Vec<Value> = ids
            .iter()
            .filter(|id| id.ends_with('7'))
            .map(|id| {
                json!({"id": id.parse::<u64>().expect("a number"), "startTime": 61_500,
                             "endTime": 83_000, "ugcLocked": false})
            })
            .collect();
        Say::json(json!({"code": 200, "chorus": chorus, "data": chorus}))
    });
    let ids: Vec<SongId> = (1..=1010).map(SongId).collect();
    let choruses = block_on(bench.api.choruses(ids)).expect("choruses");
    assert_eq!(choruses.len(), 101);
    assert_eq!(choruses[&SongId(1007)], Duration::from_millis(61_500));
}
