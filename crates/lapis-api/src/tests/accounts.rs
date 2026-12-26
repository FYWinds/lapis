//! Signing in and out.

use std::{collections::VecDeque, sync::Mutex, thread, time::Duration};

use futures_util::StreamExt;
use lapis_model::{
    Accounts, Catalog, DeviceKey, ErrorKind, Library, LoginStep, Membership, SessionEnd,
    SessionEndCause, SongId,
};
use serde_json::json;

use super::{
    Bench, Running, SECRET, STILL, block_on, config, eventually, glance, identity,
    server::{Say, Service},
    tuning, wait_for,
};
use crate::{Config, Connection, SignerConfig, Upkeep};

const ACCOUNT: &str = "/api/w/nuser/account/get";
const LOGIN: &str = "/api/login/qrcode/client/login";
const MEMBERSHIP: &str = "/api/music-vip-membership/client/vip/info";
const CHECK: &str = "/api/middle/account/token/refresh";

/// The cookies of a sign-in, with values that contain `mark`.
fn cookies(mark: &str) -> Vec<(&'static str, String)> {
    let cookie = |name: &str, value: &str, path: &str| {
        let line = format!("{name}={value}; Max-Age=15552000; Path={path}; Domain=.music.163.com");
        ("Set-Cookie", line)
    };
    vec![
        cookie("MUSIC_U", &format!("{SECRET}-{mark}"), "/"),
        cookie("__csrf", SECRET, "/"),
        cookie(
            "MUSIC_R_U",
            &format!("{SECRET}-{mark}"),
            "/eapi/login/token/refresh",
        ),
        ("Set-Cookie", "MUSIC_SNS=; Max-Age=0; Path=/".to_owned()),
    ]
}

pub fn serve(service: &Service) {
    service.on("/api/register/anonimous", |_| {
        let visitor = |name| {
            (
                "Set-Cookie",
                format!("{name}={SECRET}; Max-Age=15552000; Path=/"),
            )
        };
        Say::json_with(
            vec![visitor("MUSIC_A"), visitor("NMTID")],
            json!({"code": 200, "userId": 1, "createTime": 1}),
        )
    });
    service.on("/api/login/qrcode/unikey", |_| {
        Say::json(json!({"code": 200, "unikey": "00000000-0000-4000-8000-000000000000"}))
    });
    service.on(ACCOUNT, |_| {
        Say::json(json!({
            "code": 200,
            "account": {"id": 7, "vipType": 11},
            "profile": {
                "userId": 7, "nickname": "Somebody", "avatarUrl": "https://p/a.jpg", "vipType": 11,
            },
        }))
    });
    service.on(MEMBERSHIP, |_| {
        Say::json(json!({"code": 200, "data": {
            "now": 1000, "associator": {"expireTime": 2000}, "redplus": {"expireTime": 500},
        }}))
    });
    service.on("/api/login/token/refresh", |_| {
        Say::json_with(cookies("refreshed"), json!({"code": 200, "bizCode": "200"}))
    });
}

impl Service {
    /// Sets the answers to the next status requests for a login code. After
    /// these, the code has expired.
    pub fn login(&self, codes: impl IntoIterator<Item = i64>) {
        let codes: Mutex<VecDeque<i64>> = Mutex::new(codes.into_iter().collect());
        self.on("/api/login/qrcode/client/login", move |_| {
            let code = codes.lock().expect("no panic").pop_front().unwrap_or(800);
            let headers = if code == 803 {
                cookies("first")
            } else {
                Vec::new()
            };
            let body = json!({
                "code": code, "message": "m", "nickname": "Somebody", "avatarUrl": "",
            });
            Say::json_with(headers, body)
        });
    }
}

#[test]
fn a_membership_can_begin() {
    let mut bench = Bench::new();
    let who = |id: u64, vip: i64| {
        let reply = json!({"code": 200, "profile": {"userId": id, "vipType": vip}});
        bench.service.say(ACCOUNT, Say::json(reply));
    };
    let paid = |until: i64| {
        let terms = json!({"now": 1000, "redplus": {"expireTime": until}});
        let reply = json!({"code": 200, "data": terms});
        bench.service.say(MEMBERSHIP, Say::json(reply));
    };
    let ask = || {
        let account = block_on(bench.api.refresh_account());
        account.map(|account| account.membership)
    };
    // Signing in does not depend on the membership.
    bench.service.say(MEMBERSHIP, Say::Status(502));
    bench.sign_in();
    paid(500);
    assert_eq!(ask(), Ok(Membership::None), "the expiry dates decide");
    let package = json!({"now": 1000, "musicPackage": {"expireTime": 2000}});
    let reply = json!({"code": 200, "data": package});
    bench.service.say(MEMBERSHIP, Say::json(reply));
    let account = block_on(bench.api.refresh_account()).expect("the account");
    let found = (account.membership, account.music_package);
    assert_eq!(found, (Membership::None, true));
    paid(2000);
    assert_eq!(ask(), Ok(Membership::Svip));

    // If the type is unknown, the old one is kept. A lost membership is not.
    bench.service.say(MEMBERSHIP, Say::Status(502));
    assert_eq!(ask(), Ok(Membership::Svip));
    who(7, 0);
    assert_eq!(ask(), Ok(Membership::None));

    // An answer for another account is not accepted.
    who(8, 11);
    let error = ask().expect_err("another account");
    assert_eq!(error.kind, ErrorKind::SignedOut);
    bench.reopen(SignerConfig::default(), STILL);
    let account = block_on(bench.api.account()).expect("an answer");
    assert_eq!(account.expect("an account").user.id.0, 7);
}

#[test]
fn the_service_is_asked_about_a_code_only_now_and_then() {
    let pause = Duration::from_secs(1);
    let bench = Bench::tuned(|tuning| tuning.poll_interval = pause);
    bench.service.login([801, 801, 803]);
    let refused = Say::json(json!({"code": 500}));
    bench.service.say(ACCOUNT, refused);
    let code = block_on(bench.api.login_code()).expect("a code");
    // First the status of the code, then the account that confirmed it.
    for asked in [1, 2, 3, 4, 5] {
        let step = bench.api.login_step(&code);
        bench.clock.pass(pause);
        let _ = block_on(step);
        let count = |path| bench.service.count(path);
        assert_eq!(count(LOGIN), asked.min(3));
        assert_eq!(count(ACCOUNT), asked.saturating_sub(2));
    }
}

#[test]
fn an_interrupted_confirmation_is_not_lost_and_not_half_done() {
    let bench = Bench::new();
    bench.service.login([803]);
    bench.service.say(ACCOUNT, Say::Nothing);
    let code = block_on(bench.api.login_code()).expect("a code");
    let step = bench.api.login_step(&code);
    eventually("the account is requested", || {
        bench.service.count(ACCOUNT) > 0
    });
    drop(step);

    assert_eq!(block_on(bench.api.account()), Ok(None));
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    let seen = bench.service.seen();
    let last = seen.last().expect("a request").cookie().to_owned();
    assert!(last.contains("MUSIC_A") && !last.contains("MUSIC_U"));

    // The code is used up, so the sign-in needs the cookies from the
    // confirmation.
    bench.service.usual(ACCOUNT);
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
}

#[test]
fn a_lost_answer_about_a_code_still_counts() {
    let bench = Bench::new();
    bench.service.login([803]);
    let code = block_on(bench.api.login_code()).expect("a code");
    // The answer arrives after the step has been dropped.
    let held = bench.service.hold(LOGIN);
    let step = bench.api.login_step(&code);
    eventually("the status is requested", || {
        bench.service.count(LOGIN) == 1
    });
    drop(step);
    drop(held);
    // Another request would be told that the code has been used.
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
    assert_eq!(bench.service.count(LOGIN), 1);
}

#[test]
fn a_late_answer_does_not_sign_in_again() {
    let bench = Bench::signed_in();
    let path = "/api/v3/song/detail";
    let answer = json!({"code": 200, "songs": []});
    bench
        .service
        .say(path, Say::json_with(cookies("late"), answer));
    let held = bench.service.hold(path);
    let songs = bench.api.songs(vec![SongId(1)]);
    eventually("the request arrives", || bench.service.count(path) == 1);
    block_on(bench.api.sign_out()).expect("signed out");
    drop(held);
    block_on(songs).expect("an answer");
    assert_eq!(bench.api.client.state().token(), None);
}

#[test]
fn a_second_sign_in_is_a_visitors_until_it_succeeds() {
    let bench = Bench::signed_in();
    let sent = bench.service.seen().len();
    bench.service.login([801, 803]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert_eq!(step, LoginStep::Waiting);
    for request in &bench.service.seen()[sent..] {
        assert!(!request.cookie().contains("MUSIC_U"), "{}", request.path);
    }

    // Meanwhile the first account stays signed in.
    block_on(bench.api.my_playlists()).expect("playlists");
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
}

#[test]
fn a_session_stays_with_its_device() {
    let bench = Bench::signed_in();
    let Bench {
        api, service, dir, ..
    } = bench;
    drop(api);
    let open = |random_device| {
        let config = Config {
            random_device,
            ..config(dir.path())
        };
        let tuning = tuning(&service.base, &Default::default());
        Running::start(config, tuning)
    };
    // The setting was changed by hand.
    let api = open(true);
    assert_eq!(block_on(api.account()), Ok(None));
    let end = block_on(api.session_ends().next()).expect("the end of the session");
    assert_eq!(end.cause, SessionEndCause::OtherDevice);
    block_on(api.songs(vec![SongId(1)])).expect("songs");
    let seen = service.seen();
    let cookie = seen.last().expect("a request").cookie();
    assert!(!cookie.contains("MUSIC_U") && !cookie.contains(&identity().device_id));

    // The session does not come back with the first device either.
    drop(api);
    let api = open(false);
    assert_eq!(block_on(api.account()), Ok(None));
}

#[test]
fn another_device_starts_over_and_stays_the_same_one() {
    let mut bench = Bench::signed_in();
    let device = |bench: &Bench| {
        block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
        let last = bench.service.last("/api/v3/song/detail");
        let (_, rest) = last.cookie().split_once("; deviceId=").expect("a device");
        let id = rest.split(';').next().expect("its ID").to_owned();
        let body = last.params["header"].as_str().expect("a header");
        assert!(body.contains(&id));
        (id, last.cookie().contains("MUSIC_U="))
    };
    let set = |bench: &Bench, random| block_on(bench.api.set_random_device(random));
    let real = identity().device_id;
    // This changes nothing.
    assert_eq!(set(&bench, false), Ok(()));
    assert_eq!(device(&bench), (real.clone(), true));

    assert_eq!(set(&bench, true), Ok(()));
    assert_eq!(block_on(bench.api.account()), Ok(None));
    let (made_up, signed_in) = device(&bench);
    assert!(made_up != real && !signed_in);
    bench.sign_in();

    // Switch back and forth again: both sessions are gone, but both devices are
    // kept.
    assert_eq!(set(&bench, false), Ok(()));
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(device(&bench), (real, false));
    assert_eq!(set(&bench, true), Ok(()));
    assert_eq!(device(&bench), (made_up, false));
}

#[test]
fn a_refusal_during_a_refresh_does_not_end_the_new_session() {
    let mut bench = Bench::signed_in();
    let refresh = "/api/login/token/refresh";
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    bench.service.say(
        CHECK,
        Say::json(json!({"code": 200, "data": {"action": 2}})),
    );
    let held = bench.service.hold(refresh);
    bench.reopen(SignerConfig::default(), Upkeep::default());
    block_on(bench.api.account()).expect("an answer");
    eventually("the refresh is requested", || {
        bench.service.count(refresh) > 0
    });
    let lists = bench.api.my_playlists();
    eventually("the old token is refused", || {
        bench.service.count("/api/user/playlist") == 1
    });
    drop(held);
    block_on(lists).expect_err("refused");
    assert_eq!(bench.service.count(CHECK), 0);
    assert!(block_on(bench.api.account()).expect("an answer").is_some());
}

#[test]
fn a_sign_in_ends_only_when_the_service_says_so() {
    let mut bench = Bench::signed_in();
    let refused = Say::json(json!({"code": 301}));
    bench.service.say("/api/user/playlist", refused);
    let verdict = |data| {
        let reply = json!({"code": 200, "data": data});
        bench.service.say(CHECK, Say::json(reply));
    };
    // The session is still valid, and is not checked again for a while.
    verdict(json!({"action": 1}));
    for _ in 0..2 {
        let error = block_on(bench.api.my_playlists()).expect_err("refused");
        assert_eq!(error.kind, ErrorKind::SignedOut);
    }
    assert_eq!(bench.service.count(CHECK), 1);
    assert!(block_on(bench.api.account()).expect("an answer").is_some());

    bench.reopen(SignerConfig::default(), STILL);
    let reply = json!({"action": 2, "title": "t", "message": "m", "followAction": 1});
    let reply = json!({"code": 200, "data": reply});
    bench.service.say(CHECK, Say::json(reply));
    let mut early = bench.api.session_ends();
    assert!(glance(&mut early.next()).is_none());
    block_on(bench.api.my_playlists()).expect_err("refused");
    assert_eq!(block_on(bench.api.account()), Ok(None));
    // The first listener stopped waiting, but the next one still gets the
    // event.
    drop(early);
    let end = SessionEnd {
        cause: SessionEndCause::Removed,
        title: Some("t".into()),
        message: Some("m".into()),
        clear_queue: true,
    };
    assert_eq!(block_on(bench.api.session_ends().next()), Some(end));
    let mut again = bench.api.session_ends();
    assert!(glance(&mut again.next()).is_none(), "reported once");
    drop(again);

    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(block_on(bench.api.account()), Ok(None), "also saved");
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs for a visitor");
    let seen = bench.service.seen();
    assert!(!seen.last().expect("a request").cookie().contains("MUSIC_U"));
}

#[test]
fn three_failed_checks_end_a_sign_in() {
    let bench = Bench::signed_in();
    let refused = Say::json(json!({"code": 301}));
    bench.service.say("/api/user/playlist", refused);
    bench.service.say(CHECK, Say::json(json!({"code": 500})));
    for signed_in in [true, true, false] {
        block_on(bench.api.my_playlists()).expect_err("refused");
        let account = block_on(bench.api.account()).expect("an answer");
        assert_eq!(account.is_some(), signed_in);
    }
}

#[test]
fn whoever_waits_hears_of_the_end() {
    let bench = Bench::signed_in();
    let refused = Say::json(json!({"code": 301}));
    bench.service.say("/api/user/playlist", refused);
    let over = json!({"code": 200, "data": {"action": 2}});
    bench.service.say(CHECK, Say::json(over));
    let mut ends = bench.api.session_ends();
    let waiting = thread::spawn(move || block_on(ends.next()));
    block_on(bench.api.my_playlists()).expect_err("refused");
    assert!(waiting.join().expect("no panic").is_some());

    // The second end is not reported if the user signs in again first.
    bench.sign_in();
    block_on(bench.api.my_playlists()).expect_err("refused");
    bench.sign_in();
    let mut ends = bench.api.session_ends();
    assert!(glance(&mut ends.next()).is_none(), "the event is outdated");
    // The user's own sign-out is not reported either.
    block_on(bench.api.sign_out()).expect("signed out");
    assert!(glance(&mut ends.next()).is_none());

    drop(bench);
    assert!(wait_for("the end of the stream", ends.next()).is_none());
}

#[test]
fn signing_out_does_not_wait_for_the_service() {
    let mut bench = Bench::signed_in();
    let path = "/api/logout";
    bench.service.say(path, Say::Nothing);
    assert_eq!(block_on(bench.api.sign_out()), Ok(()));
    assert_eq!(block_on(bench.api.account()), Ok(None));
    eventually("the service is told", || bench.service.count(path) == 1);
    let told = bench.service.last(path);
    assert!(told.cookie().contains("MUSIC_U"), "the session to end");

    // The second sign-out is not reported to the service.
    assert_eq!(block_on(bench.api.sign_out()), Ok(()));
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(block_on(bench.api.account()), Ok(None));
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn another_device_can_be_signed_out_but_not_this_one() {
    let bench = Bench::signed_in();
    let path = "/api/middle/user/security/device/kickoff";
    let remove = |key: &str| block_on(bench.api.remove_device(&DeviceKey(key.into())));
    // The service requires a code from the phone.
    bench.service.say(path, Say::json(json!({"code": 401})));
    let error = remove("b").expect_err("not removed");
    assert_eq!(error.kind, ErrorKind::Verification);
    let sent = bench.service.last(path).business();
    assert_eq!(sent, json!({"deviceKey": "b"}));

    let error = remove(&identity().device_id).expect_err("this one");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(bench.service.count(path), 1);
}
