//! What the service has, looked up by its number.

use lapis_model::{Catalog, SongId};
use serde_json::{Value, json};

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/v6/playlist/detail", |request| {
        let mut playlist = json!({
            "id": 10, "name": "Liked", "userId": 7, "description": "", "tags": null,
            "createTime": 1, "updateTime": 2, "trackCount": 3, "cloudTrackCount": 1,
            "trackIds": [
                {"id": 1, "at": 1000}, {"id": 2, "at": 900}, {"id": 3}, {"id": 4, "at": 700},
            ],
            "tracks": [],
        });
        if request.params["n"] == "0" {
            return Say::json(json!({"code": 200, "playlist": playlist, "privileges": []}));
        }
        playlist["tracks"] = json!([
            {"id": 1, "name": "First", "tns": ["Erstes"], "alia": ["1st"], "dt": 61000,
             "ar": [{"id": 5, "name": "A"}],
             "al": {"id": 6, "name": "B", "picUrl": "https://p/1.jpg"}},
            {"id": 2, "name": "Second", "ar": [], "al": {"id": 0, "name": null}, "dt": 1},
            {"id": 3, "name": {"unexpected": true}},
        ]);
        let privileges = json!([
            {"id": 2, "st": -200, "pl": 0},
            {"id": 1, "fee": 1, "payed": 1, "pl": 320000, "maxBrLevel": "hires",
             "freeTrialPrivilege": null},
        ]);
        Say::json(json!({"code": 200, "playlist": playlist, "privileges": privileges}))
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

/// Songs from 1000 on exist unless their number ends in two zeros; the fourth
/// is a file the catalogue does not know.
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
fn many_songs_come_in_batches_and_in_order() {
    let bench = Bench::signed_in();
    // 1000 and up exist, except the multiples of 100.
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

    let sent = bench.service.seen().len();
    assert_eq!(block_on(bench.api.songs(Vec::new())), Ok(Vec::new()));
    assert_eq!(bench.service.seen().len(), sent);
}
