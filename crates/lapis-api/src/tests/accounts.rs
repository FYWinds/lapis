//! Signing in and out.

use std::{
    collections::VecDeque,
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use lapis_model::{
    Accounts, Catalog, DeviceKey, DeviceKind, ErrorKind, Library, LoginStep, Membership,
    SessionEnd, SessionEndCause, SongId,
};
use serde_json::json;

use super::{
    Bench, SECRET, STILL, block_on, config, eventually, glance, identity, open,
    server::{Say, Service},
    tuning,
};
use crate::{Api, Config, Connection, SignerConfig, Upkeep};

const MEMBERSHIP: &str = "/api/music-vip-membership/client/vip/info";

/// Signs in with cookies that carry `mark`.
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
    service.on("/api/w/nuser/account/get", |_| {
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
    /// What the next questions about a login code get. After them it is used up.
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
    let who = |vip: i64| {
        Say::json(json!({
            "code": 200, "account": {"vipType": vip},
            "profile": {"userId": 7, "nickname": "Somebody", "vipType": vip},
        }))
    };
    let paid = |redplus: i64| {
        Say::json(json!({"code": 200, "data": {
            "now": 1000, "redplus": {"expireTime": redplus}, "associator": {"expireTime": redplus},
        }}))
    };
    bench.service.say("/api/w/nuser/account/get", who(0));
    bench.service.say(MEMBERSHIP, paid(500));
    bench.sign_in();
    let seen = bench.service.seen();
    let request = seen.iter().find(|request| request.path == MEMBERSHIP);
    let request = request.expect("the question");
    assert_eq!(request.business(), json!({"userId": "7"}));
    assert!(request.cookie().contains("-first"), "not signed in");
    let membership = |bench: &Bench| {
        let account = block_on(bench.api.account()).expect("an answer");
        account.expect("somebody").membership
    };
    assert_eq!(membership(&bench), Membership::None);

    bench.service.say("/api/w/nuser/account/get", who(11));
    let account = block_on(bench.api.refresh_account()).expect("the account");
    assert_eq!(account.membership, Membership::None, "the dates decide");
    bench.service.say(MEMBERSHIP, paid(2000));
    let account = block_on(bench.api.refresh_account()).expect("the account");
    assert_eq!(account.membership, Membership::Svip);
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(membership(&bench), Membership::Svip);

    // Not knowing the kind does not take it away; being none does.
    bench
        .service
        .say(MEMBERSHIP, Say::json(json!({"code": 500})));
    let account = block_on(bench.api.refresh_account()).expect("the account");
    assert_eq!(account.membership, Membership::Svip);
    bench.service.say("/api/w/nuser/account/get", who(0));
    let account = block_on(bench.api.refresh_account()).expect("the account");
    assert_eq!(account.membership, Membership::None);

    // A stranger's answer is not taken for the account's.
    let stranger = json!({"code": 200, "profile": {"userId": 8, "nickname": "Else"}});
    bench
        .service
        .say("/api/w/nuser/account/get", Say::json(stranger));
    let error = block_on(bench.api.refresh_account()).expect_err("somebody else");
    assert_eq!(error.kind, ErrorKind::SignedOut);
    assert_eq!(membership(&bench), Membership::None);
}

#[test]
fn signing_in_does_not_depend_on_the_membership() {
    for say in [
        Say::Status(502),
        Say::json(json!({"code": 301})),
        Say::json(json!({"code": 200, "data": null})),
    ] {
        let bench = Bench::new();
        bench.service.say(MEMBERSHIP, say);
        bench.sign_in();
        let account = block_on(bench.api.account()).expect("an answer");
        assert_eq!(account.expect("somebody").membership, Membership::Vip);
    }
}

#[test]
fn an_expired_code_ends_its_attempt() {
    let bench = Bench::new();
    bench.service.login([801, 800]);
    let code = block_on(bench.api.login_code()).expect("a code");
    assert_eq!(
        block_on(bench.api.login_step(&code)),
        Ok(LoginStep::Waiting)
    );
    assert_eq!(
        block_on(bench.api.login_step(&code)),
        Ok(LoginStep::Expired)
    );
    assert_eq!(block_on(bench.api.account()), Ok(None));

    bench.service.login([8821]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let error = block_on(bench.api.login_step(&code)).expect_err("a slider");
    assert_eq!(error.kind, ErrorKind::Verification);
}

#[test]
fn questions_about_a_code_keep_their_distance() {
    let bench = Bench::new();
    bench.service.login([801, 801, 801, 801]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let start = Instant::now();
    for _ in 0..4 {
        block_on(bench.api.login_step(&code)).expect("a step");
    }
    assert!(start.elapsed() >= Duration::from_millis(3 * 20));
}

#[test]
fn an_interrupted_confirmation_is_not_lost_and_not_half_done() {
    let bench = Bench::new();
    bench.service.login([803]);
    bench.service.say("/api/w/nuser/account/get", Say::Nothing);
    let code = block_on(bench.api.login_code()).expect("a code");
    let step = bench.api.login_step(&code);
    eventually("the account is asked for", || {
        bench.service.count("/api/w/nuser/account/get") > 0
    });
    drop(step);

    assert_eq!(block_on(bench.api.account()), Ok(None));
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    let seen = bench.service.seen();
    let last = seen.last().expect("a request").cookie().to_owned();
    assert!(last.contains("MUSIC_A") && !last.contains("MUSIC_U"));

    // The code is used up; only what came with the confirmation can finish it.
    bench.service.usual("/api/w/nuser/account/get");
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
}

#[test]
fn a_lost_answer_about_a_code_still_counts() {
    let bench = Bench::new();
    bench.service.login([803]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let path = "/api/login/qrcode/client/login";
    // It is answered after nobody waits for it any more.
    let held = bench.service.hold(path);
    let step = bench.api.login_step(&code);
    eventually("the question is asked", || bench.service.count(path) == 1);
    drop(step);
    drop(held);
    // Another question would be told that the code is used up.
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn steps_at_once_do_not_spoil_each_other() {
    let bench = Bench::new();
    bench.service.login([803]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let steps = [bench.api.login_step(&code), bench.api.login_step(&code)];
    let done = steps
        .into_iter()
        .map(|step| block_on(step).expect("a step"))
        .filter(|step| matches!(step, LoginStep::Done(_)))
        .count();
    assert_eq!(done, 1);
    assert!(block_on(bench.api.account()).expect("an answer").is_some());
}

#[test]
fn asking_whose_confirmation_it_is_keeps_its_distance() {
    let bench = Bench::new();
    bench.service.login([803]);
    bench
        .service
        .say("/api/w/nuser/account/get", Say::json(json!({"code": 500})));
    let code = block_on(bench.api.login_code()).expect("a code");
    block_on(bench.api.login_step(&code)).expect_err("nobody");
    let start = Instant::now();
    for _ in 0..4 {
        block_on(bench.api.login_step(&code)).expect_err("nobody");
    }
    assert!(start.elapsed() >= Duration::from_millis(3 * 20));
}

#[test]
fn a_second_sign_in_is_a_visitors_until_it_succeeds() {
    let bench = Bench::signed_in();
    let sent = bench.service.seen().len();
    bench.service.login([801, 803]);
    let code = block_on(bench.api.login_code()).expect("a code");
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert_eq!(step, LoginStep::Waiting);
    let seen = bench.service.seen();
    assert_eq!(seen[sent].path, "/api/register/anonimous");
    for request in &seen[sent..] {
        assert!(!request.cookie().contains("MUSIC_U"), "{}", request.path);
    }
    assert!(seen[sent + 1].cookie().contains("; MUSIC_A="));

    // Meanwhile the first account goes on.
    block_on(bench.api.my_playlists()).expect("playlists");
    let step = block_on(bench.api.login_step(&code)).expect("a step");
    assert!(matches!(step, LoginStep::Done(_)));
    block_on(bench.api.my_playlists()).expect("playlists");
    let seen = bench.service.seen();
    assert!(!seen.last().expect("a request").cookie().contains("MUSIC_A"));
}

#[test]
fn a_session_stays_with_its_device() {
    let bench = Bench::signed_in();
    let Bench { api, service, dir } = bench;
    drop(api);
    // The setting was changed by hand.
    let other = Config {
        random_device: true,
        ..config(dir.path())
    };
    let api = Api::with_tuning(other, tuning(&service.base)).expect("an API");
    assert_eq!(block_on(api.account()), Ok(None));
    let end = block_on(api.session_ends().next()).expect("the news");
    assert_eq!(end.cause, SessionEndCause::OtherDevice);
    block_on(api.songs(vec![SongId(1)])).expect("songs");
    let seen = service.seen();
    let cookie = seen.last().expect("a request").cookie();
    assert!(!cookie.contains("MUSIC_U") && !cookie.contains(&identity().device_id));

    // It does not come back with the first device either.
    drop(api);
    let api = open(dir.path(), &service.base, SignerConfig::default(), STILL);
    assert_eq!(block_on(api.account()), Ok(None));
}

#[test]
fn another_device_starts_over_and_stays_the_same_one() {
    let mut bench = Bench::signed_in();
    let device = |bench: &Bench| {
        block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
        let last = bench.service.last("/api/v3/song/detail");
        let body = last.params["header"].as_str().map(str::to_owned);
        let of = |text: &str| {
            let (_, rest) = text.split_once("; deviceId=").expect("a device");
            rest.split(';').next().expect("its number").to_owned()
        };
        let id = of(last.cookie());
        assert!(body.expect("a header").contains(&id));
        (id, last.cookie().contains("MUSIC_U="))
    };
    let real = identity().device_id;
    assert_eq!(device(&bench), (real.clone(), true));

    let set = |bench: &Bench, random| block_on(bench.api.set_random_device(random));
    // Nothing to do.
    assert_eq!(set(&bench, false), Ok(()));
    assert_eq!(device(&bench), (real.clone(), true));

    let registered = bench.service.count("/api/register/anonimous");
    assert_eq!(set(&bench, true), Ok(()));
    assert_eq!(block_on(bench.api.account()), Ok(None));
    let (made_up, signed_in) = device(&bench);
    assert!(made_up != real && !signed_in);
    assert_eq!(
        bench.service.count("/api/register/anonimous"),
        registered + 1
    );
    bench.sign_in();
    assert_eq!(device(&bench), (made_up.clone(), true));

    // Back, and there once more: neither session is left, both devices are.
    assert_eq!(set(&bench, false), Ok(()));
    assert_eq!(device(&bench), (real.clone(), false));
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(device(&bench), (real, false));
    assert_eq!(set(&bench, true), Ok(()));
    assert_eq!(device(&bench), (made_up, false));
}

#[test]
fn a_refusal_during_a_refresh_does_not_end_the_new_session() {
    let mut bench = Bench::signed_in();
    let refresh = "/api/login/token/refresh";
    let check = "/api/middle/account/token/refresh";
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    bench.service.say(
        check,
        Say::json(json!({"code": 200, "data": {"action": 2}})),
    );
    let held = bench.service.hold(refresh);
    bench.reopen(SignerConfig::default(), Upkeep::default());
    block_on(bench.api.account()).expect("an answer");
    eventually("the refresh is asked for", || {
        bench.service.count(refresh) > 0
    });
    let lists = bench.api.my_playlists();
    eventually("the old token is refused", || {
        bench.service.count("/api/user/playlist") == 1
    });
    drop(held);
    block_on(lists).expect_err("refused");
    assert_eq!(bench.service.count(check), 0);
    assert!(block_on(bench.api.account()).expect("an answer").is_some());
}

#[test]
fn a_sign_in_ends_only_when_the_service_says_so() {
    let bench = Bench::signed_in();
    let check = "/api/middle/account/token/refresh";
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));

    // Still valid; and for a while there is no need to ask again.
    bench.service.say(
        check,
        Say::json(json!({"code": 200, "data": {"action": 1}})),
    );
    for _ in 0..2 {
        let error = block_on(bench.api.my_playlists()).expect_err("refused");
        assert_eq!(error.kind, ErrorKind::SignedOut);
    }
    assert_eq!(bench.service.count(check), 1);
    assert!(block_on(bench.api.account()).expect("an answer").is_some());

    let mut bench = Bench::signed_in();
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    bench.service.say(
        check,
        Say::json(json!({"code": 200, "data": {"action": 2, "title": "t", "message": "m", "followAction": 1}})),
    );
    let mut early = bench.api.session_ends();
    assert!(glance(&mut early.next()).is_none());
    block_on(bench.api.my_playlists()).expect_err("refused");
    assert_eq!(block_on(bench.api.account()), Ok(None));
    // Whoever listened when it happened gave up; the next one still hears it.
    drop(early);
    assert_eq!(
        block_on(bench.api.session_ends().next()),
        Some(SessionEnd {
            cause: SessionEndCause::Removed,
            title: Some("t".into()),
            message: Some("m".into()),
            clear_queue: true,
        })
    );
    assert!(
        glance(&mut bench.api.session_ends().next()).is_none(),
        "told once"
    );
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(block_on(bench.api.account()), Ok(None), "also on the disk");
    let error = block_on(bench.api.my_playlists()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs for a visitor");
    let seen = bench.service.seen();
    assert!(!seen.last().expect("a request").cookie().contains("MUSIC_U"));
}

#[test]
fn three_failed_checks_end_a_sign_in() {
    let bench = Bench::signed_in();
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    bench.service.say(
        "/api/middle/account/token/refresh",
        Say::json(json!({"code": 500})),
    );
    for signed_in in [true, true, false] {
        block_on(bench.api.my_playlists()).expect_err("refused");
        let account = block_on(bench.api.account()).expect("an answer");
        assert_eq!(account.is_some(), signed_in);
    }
    let end = block_on(bench.api.session_ends().next()).expect("the news");
    assert_eq!(end.cause, SessionEndCause::Unknown);
}

#[test]
fn whoever_waits_hears_of_the_end() {
    let bench = Bench::signed_in();
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    bench.service.say(
        "/api/middle/account/token/refresh",
        Say::json(json!({"code": 200, "data": {"action": 2}})),
    );
    let mut ends = bench.api.session_ends();
    let waiting = thread::spawn(move || block_on(ends.next()));
    block_on(bench.api.my_playlists()).expect_err("refused");
    let end = waiting.join().expect("no panic");
    let removed = SessionEnd {
        cause: SessionEndCause::Removed,
        ..SessionEnd::default()
    };
    assert_eq!(end, Some(removed));

    // Nobody hears of the second end before somebody signs in again.
    bench.sign_in();
    block_on(bench.api.my_playlists()).expect_err("refused");
    bench.sign_in();
    let mut ends = bench.api.session_ends();
    assert!(glance(&mut ends.next()).is_none(), "old news");
    // One's own signing out is none either.
    block_on(bench.api.sign_out()).expect("signed out");
    assert!(glance(&mut ends.next()).is_none());

    drop(bench);
    assert!(block_on(ends.next()).is_none(), "not left waiting forever");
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
    assert!(told.cookie().contains("MUSIC_U"), "whose session it is");

    // There is nothing to tell the second time.
    assert_eq!(block_on(bench.api.sign_out()), Ok(()));
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(block_on(bench.api.account()), Ok(None));
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn a_question_about_an_old_code_leaves_the_new_one_alone() {
    let bench = Bench::new();
    let old = block_on(bench.api.login_code()).expect("a code");
    let path = "/api/login/qrcode/unikey";
    let answer = json!({"code": 200, "unikey": "another"});
    bench.service.say(path, Say::json(answer));
    let new = block_on(bench.api.login_code()).expect("a code");
    bench.service.login([803]);
    let step = |code| block_on(bench.api.login_step(code)).expect("a step");
    assert_eq!(step(&old), LoginStep::Expired);
    assert!(matches!(step(&new), LoginStep::Done(_)));
}

#[test]
fn devices_are_listed_while_they_are_signed_in() {
    let bench = Bench::signed_in();
    let path = "/api/middle/user/device/list";
    let list = json!([
        {"deviceKey": "a", "deviceName": "Desk", "os": "pc", "ifLoginDevice": true, "status": "1",
         "loginPlace": "Here", "region": "There", "lastActiveTime": 5, "loginType": "code"},
        {"deviceKey": "b", "deviceName": "Pocket", "os": "new", "hardwareTypeCode": "mobile",
         "loginPlace": "", "region": "There", "lastActiveTime": null, "status": 1},
        {"deviceKey": "c", "os": "ipad", "status": "0"},
        {"deviceName": "no key"},
    ]);
    let limits = json!({"deviceLimit": 6});
    bench.service.say(
        path,
        Say::json(json!({"code": 200, "data": {
            "userDeviceList": list, "userDeviceLimitInfoDTO": limits,
        }})),
    );
    let devices = block_on(bench.api.devices()).expect("devices");
    assert_eq!(devices.limit, 6);
    let [desk, pocket] = &devices.list[..] else {
        panic!("{:?}", devices.list);
    };
    assert_eq!((&*desk.name, desk.kind), ("Desk", DeviceKind::Computer));
    assert!(desk.current && !pocket.current);
    assert_eq!(desk.place.as_deref(), Some("Here"));
    assert_eq!(pocket.place.as_deref(), Some("There"));
    assert_eq!((pocket.kind, pocket.last_active), (DeviceKind::Phone, None));
    assert_eq!(
        bench.service.last(path).business(),
        json!({"excStatus": "9"})
    );

    // What members may have, when the service does not say.
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": {}})));
    let devices = block_on(bench.api.devices()).expect("devices");
    assert_eq!((devices.list.len(), devices.limit), (0, 8));
}

#[test]
fn a_device_may_need_a_code_to_be_removed() {
    let bench = Bench::signed_in();
    let path = "/api/middle/user/security/device/kickoff";
    let remove = || block_on(bench.api.remove_device(&DeviceKey("b".into())));
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": true})));
    assert_eq!(remove(), Ok(()));
    assert_eq!(
        bench.service.last(path).business(),
        json!({"deviceKey": "b"})
    );
    for (code, kind) in [(401, ErrorKind::Verification), (400, ErrorKind::Refused)] {
        bench.service.say(path, Say::json(json!({"code": code})));
        assert_eq!(remove().expect_err("not removed").kind, kind);
    }

    let sent = bench.service.count(path);
    let this = DeviceKey(super::identity().device_id.into());
    let error = block_on(bench.api.remove_device(&this)).expect_err("this one");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(bench.service.count(path), sent);
}
