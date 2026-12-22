//! What the account collected and what it played.

use lapis_model::{ErrorKind, Library, SongId};
use serde_json::json;

use super::{
    Bench, block_on,
    server::{Say, Service},
};

pub fn serve(service: &Service) {
    service.on("/api/user/playlist", |request| {
        if request.params["uid"] != "7" {
            return Say::json(json!({"code": 200, "more": false, "playlist": [
                {"id": 12, "name": "Theirs", "userId": 8},
                {"id": 13, "name": "Likes", "userId": 8, "specialType": 5},
            ]}));
        }
        Say::json(json!({"code": 200, "more": false, "playlist": [
            {"id": 12, "name": "Theirs", "userId": 8, "creator": {"userId": 8, "nickname": "o"},
             "subscribed": true, "trackCount": 2, "specialType": 5, "tracks": null},
            {"id": 10, "name": "Liked", "userId": 7, "creator": null, "subscribed": false,
             "trackCount": 3, "cloudTrackCount": 1, "specialType": 5, "privacy": 0},
            {"id": 11, "name": "Mine", "userId": 7, "subscribed": null, "privacy": 10},
        ]}))
    });
}

#[test]
fn liked_songs_are_the_entries_of_their_playlist() {
    let bench = Bench::signed_in();
    let ids = [1, 2, 3, 4].map(SongId).to_vec();
    assert_eq!(block_on(bench.api.liked_songs()), Ok(ids.clone()));
    let seen = bench.service.seen();
    let request = seen.last().expect("a request");
    assert_eq!(
        request.business(),
        json!({"id": "10", "n": "0", "newStyle": "true", "checkToken": ""})
    );
    // The lists are known by now.
    assert_eq!(block_on(bench.api.liked_songs()), Ok(ids));
    assert_eq!(bench.service.count("/api/user/playlist"), 1);

    let none = json!({"code": 200, "more": false, "playlist": []});
    bench.service.say("/api/user/playlist", Say::json(none));
    block_on(bench.api.my_playlists()).expect("no playlists");
    assert_eq!(block_on(bench.api.liked_songs()), Ok(Vec::new()));

    let bench = Bench::new();
    let error = block_on(bench.api.liked_songs()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
}

#[test]
fn playlists_without_end_come_to_one() {
    let bench = Bench::signed_in();
    let page = json!({"code": 200, "more": true, "playlist": [{"id": 1, "name": "again"}]});
    bench.service.say("/api/user/playlist", Say::json(page));
    let lists = block_on(bench.api.my_playlists()).expect("playlists");
    assert_eq!(lists.len(), 1);
    assert_eq!(bench.service.count("/api/user/playlist"), 2);
}
