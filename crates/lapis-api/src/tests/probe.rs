//! What keeps the tools that look at answers from doing harm.

use std::time::Duration;

use lapis_model::Library;
use serde_json::json;

use super::{Bench, block_on, server::Say};
use crate::probe::is_read;

#[test]
fn the_tools_change_nothing_and_stop_at_an_alarm() {
    for path in [
        "/api/song/like",
        "/api/Song/LIKE",
        "/api/v1/something/new",
        "/api/song/lik%65",
        "/api/x?y=/api/djradio/get/subed",
        "/api/user/getfollows/../follow/12",
    ] {
        assert!(!is_read(path), "{path}");
    }

    let bench = Bench::signed_in();
    bench.api.careful(Duration::from_millis(1));
    let alarm = Say::json(json!({"code": 301}));
    bench.service.say("/api/user/playlist", alarm);
    block_on(bench.api.my_playlists()).expect_err("a refusal");
    assert!(bench.api.pace().alarm.is_some());
    let sent = bench.service.seen().len();
    block_on(bench.api.liked_songs()).expect_err("nothing goes out");
    assert_eq!(bench.service.seen().len(), sent);
}
