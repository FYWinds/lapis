//! Behavior that all requests share.

use std::sync::{Arc, PoisonError};

use lapis_device::Identity;
use lapis_model::{
    Accounts, Catalog, ErrorKind, Library, PlaylistId, Quality, Scene, SongId, Sound,
};
use serde_json::json;

use super::{
    Bench, LOG, SECRET, block_on, eventually, identity,
    server::{Say, Seen},
    sound,
};
use crate::{
    SignerConfig, Upkeep,
    client::{Client, Epoch},
    params::Params,
    transport::Request,
    version::Version,
};

const THING: &str = "/api/thing/change";

fn change(bench: &Bench, during: Option<Epoch>) -> Result<(), ErrorKind> {
    let mut request = Request::new(THING, Params::default());
    if let Some(epoch) = during {
        request = request.during(epoch);
    }
    let answer = bench
        .api
        .run(async move |client: Arc<Client>| client.change(request, &[]).await.map(drop));
    block_on(answer).map_err(|error| error.kind)
}

#[test]
fn a_change_goes_out_once_and_only_as_whoever_made_it() {
    let bench = Bench::signed_in();
    let before = bench.api.client.state().epoch();
    // It is not known whether the change was made, so a retry could repeat it.
    bench.service.say(THING, Say::Goodbye);
    assert_eq!(change(&bench, Some(before)), Err(ErrorKind::Offline));
    assert_eq!(bench.service.count(THING), 1);

    block_on(bench.api.sign_out()).expect("signed out");
    assert_eq!(change(&bench, None), Err(ErrorKind::SignedOut));
    bench.sign_in();
    assert_eq!(change(&bench, Some(before)), Err(ErrorKind::SignedOut));
    assert_eq!(bench.service.count(THING), 1);
}

#[test]
fn every_secret_goes_only_where_it_belongs() {
    let mut bench = Bench::new();
    assert_eq!(block_on(bench.api.account()), Ok(None));
    assert!(bench.service.seen().is_empty(), "nothing is sent at first");
    bench.sign_in();
    block_on(bench.api.my_playlists()).expect("playlists");

    let seen = bench.service.seen();
    let has = |request: &Seen, name| request.cookie().contains(&format!("; {name}="));
    let confirmed = |request: &Seen| request.path == "/api/w/nuser/account/get";
    let confirmed = seen
        .iter()
        .position(confirmed)
        .expect("the account request");
    assert!(!seen[0].cookie().contains("MUSIC_"));
    for request in &seen[1..confirmed] {
        assert!(has(request, "MUSIC_A") && !has(request, "MUSIC_U"));
    }
    for request in &seen[confirmed + 1..] {
        assert!(has(request, "MUSIC_U") && !has(request, "MUSIC_A"));
        assert!(!has(request, "MUSIC_R_U"));
    }

    // The next run continues the session with a new token.
    bench.reopen(SignerConfig::default(), Upkeep::default());
    assert!(block_on(bench.api.account()).expect("an answer").is_some());
    let refresh = "/api/login/token/refresh";
    eventually("the session is refreshed", || {
        bench.service.count(refresh) == 1
    });
    assert!(has(&bench.service.last(refresh), "MUSIC_R_U"));
    eventually("there is a new token", || {
        let state = bench.api.client.state();
        state
            .token()
            .is_some_and(|token| token.contains("refreshed"))
    });
    block_on(bench.api.my_playlists()).expect("playlists");
    let lists = "/api/user/playlist";
    assert!(bench.service.last(lists).cookie().contains("refreshed"));

    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(log.contains(lists));
    assert!(!log.contains(SECRET), "{log}");
}

#[test]
fn requests_look_like_the_original() {
    let bench = Bench::signed_in();
    block_on(bench.api.playlist(PlaylistId(10))).expect("a playlist");
    let request = bench.service.last("/api/v6/playlist/detail");

    let names: Vec<&str> = request.headers.iter().map(|(name, _)| &**name).collect();
    let order = "user-agent accept cookie content-type mconfig-info x-client-enc-state \
        x-degrade-reason x-demote-scene x-embedded-cached x-last-cached host content-length";
    assert_eq!(names.join(" "), order);
    let Version {
        user_agent, appver, ..
    } = Version::builtin();
    assert_eq!(request.header("user-agent"), user_agent);
    assert_eq!(request.header("x-degrade-reason"), "EncryptFailed");

    let Identity {
        device_id,
        client_sign,
        ..
    } = identity();
    let osver = lapis_device::os_version();
    let cookie = request.cookie();
    assert!(
        cookie.starts_with(&format!(
            // A semicolon in the model name would start another cookie.
            "os=pc; deviceId={device_id}; channel=netease; clientSign={client_sign}; \
             mode=Model X1; osver={osver}; appver={appver}; WEVNSM=1.0.0; WNMCID="
        )),
        "{cookie}"
    );
    assert_eq!(
        request.params["header"],
        format!(
            r#"{{"clientSign":"{client_sign}","os":"pc","appver":"{appver}","deviceId":"{device_id}","requestId":0,"osver":"{osver}","X-antiCheatToken":""}}"#
        )
    );
}

#[test]
fn requests_at_once_register_the_device_once() {
    let bench = Bench::new();
    let answers: Vec<_> = (1..=8)
        .map(|id| bench.api.songs(vec![SongId(id)]))
        .collect();
    for answer in answers {
        block_on(answer).expect("songs");
    }
    assert_eq!(bench.service.count("/api/register/anonimous"), 1);
}

#[test]
fn a_refused_visitor_registers_again_but_not_forever() {
    let bench = Bench::new();
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    bench
        .service
        .say("/api/v3/song/detail", Say::json(json!({"code": 301})));
    for _ in 0..6 {
        block_on(bench.api.songs(vec![SongId(1)])).expect_err("refused");
    }
    // Once at the start, then until it has happened four times within a minute.
    assert_eq!(bench.service.count("/api/register/anonimous"), 4);
}

#[test]
fn a_service_without_answers_is_offline_after_three_attempts() {
    let bench = Bench::signed_in();
    let path = "/api/song/enhance/player/url/v1";
    bench.service.say(path, Say::Goodbye);
    let wanted = sound(1, Quality::Standard, Scene::Elsewhere);
    let error = block_on(bench.api.media(wanted)).expect_err("no answer");
    assert_eq!(error.kind, ErrorKind::Offline);
    assert!(!error.detail.contains("127.0.0.1") && !error.detail.contains(SECRET));
    assert_eq!(bench.service.count(path), 3);
}

#[test]
fn useless_answers_say_what_kind_they_are() {
    let bench = Bench::signed_in();
    for (say, kind) in [
        (Say::Status(502), ErrorKind::Server),
        // From a server in front of the service, without encryption.
        (
            Say::Bytes(br#"{"code":404,"msg":"m"}"#.to_vec()),
            ErrorKind::NotFound,
        ),
        (Say::Bytes(b"<html>".to_vec()), ErrorKind::Protocol),
        (Say::json(json!({"code": 200})), ErrorKind::Protocol),
        (Say::json(json!({"code": "311"})), ErrorKind::SignedOut),
    ] {
        bench.service.say("/api/v6/playlist/detail", say);
        let error = block_on(bench.api.playlist(PlaylistId(10))).expect_err("useless");
        assert_eq!(error.kind, kind, "{error}");
    }
}

#[test]
fn a_dropped_answer_is_a_cancelled_request() {
    let bench = Bench::signed_in();
    let path = "/api/v3/song/detail";
    bench.service.say(path, Say::Nothing);
    let answer = bench.api.songs(vec![SongId(1)]);
    eventually("the request arrives", || bench.service.count(path) == 1);
    drop(answer);
    eventually("the connection is closed", || bench.service.hung_up() == 1);
}

#[test]
fn a_change_is_carried_out_although_nobody_waits_for_it() {
    let bench = Bench::signed_in();
    let held = bench.service.hold("/api/user/playlist");
    let answer = bench.api.delete_playlist(PlaylistId(11));
    eventually("the account's playlists are requested", || {
        bench.service.count("/api/user/playlist") == 1
    });
    drop(answer);
    drop(held);
    let path = "/api/playlist/delete";
    eventually("the change arrives", || bench.service.count(path) == 1);
}
