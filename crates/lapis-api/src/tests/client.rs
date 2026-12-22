//! What all requests have in common.

use std::{sync::PoisonError, thread, time::Duration};

use lapis_device::Identity;
use lapis_model::{
    Accounts, Artwork, Block, Catalog, Container, ErrorKind, Library, LoginStep, Membership,
    Playability, PlaylistId, PlaylistKind, Quality, Scene, SongId, Sound, Tag,
};
use serde_json::json;

use super::{Bench, LOG, SECRET, block_on, eventually, identity, server::Say, sound};
use crate::{SignerConfig, Upkeep, params::Params, transport::Request, version::Version};

#[test]
fn a_change_is_sent_once_and_says_what_became_of_it() {
    let bench = Bench::signed_in();
    let path = "/api/thing/change";
    let change = || {
        let request = Request::below("/api/thing/", "change", "/api/thing/*", Params::default());
        let answer = bench.api.run(async move |client: std::sync::Arc<_>| {
            let client: std::sync::Arc<crate::client::Client> = client;
            let known = [(502, ErrorKind::Duplicate)];
            client.change(request, &known).await.map(drop)
        });
        block_on(answer)
    };

    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(change(), Ok(()));
    for (code, kind) in [(502, ErrorKind::Duplicate), (512, ErrorKind::Refused)] {
        let reply = json!({"code": code, "message": "words"});
        bench.service.say(path, Say::json(reply));
        let error = change().expect_err("declined");
        assert_eq!((error.kind, error.notice.as_deref()), (kind, Some("words")));
        assert!(error.detail.contains("/api/thing/*"), "{}", error.detail);
    }

    // Nobody knows whether it happened; doing it again could do it twice.
    let sent = bench.service.count(path);
    bench.service.say(path, Say::Goodbye);
    assert_eq!(change().expect_err("silence").kind, ErrorKind::Offline);
    assert_eq!(bench.service.count(path) - sent, 1);

    block_on(bench.api.sign_out()).expect("signed out");
    assert_eq!(change().expect_err("nobody").kind, ErrorKind::SignedOut);
    assert_eq!(bench.service.count(path) - sent, 1);
}

#[test]
fn a_change_does_not_go_out_as_somebody_elses() {
    let bench = Bench::signed_in();
    let path = "/api/thing/change";
    bench.service.say(path, Say::json(json!({"code": 200})));
    let change = |epoch: crate::client::Epoch| {
        let request = Request::new(path, Params::default()).during(epoch);
        let answer = bench.api.run(async move |client: std::sync::Arc<_>| {
            let client: std::sync::Arc<crate::client::Client> = client;
            client.change(request, &[]).await.map(drop)
        });
        block_on(answer).map_err(|error| error.kind)
    };
    let before = bench.api.client.state().epoch();
    assert_eq!(change(before), Ok(()));
    block_on(bench.api.sign_out()).expect("signed out");
    bench.sign_in();
    assert_eq!(change(before), Err(ErrorKind::SignedOut));
    assert_eq!(bench.service.count(path), 1);
}

#[test]
fn from_a_code_to_an_address() {
    let mut bench = Bench::new();
    let (api, service) = (&bench.api, &bench.service);
    assert_eq!(block_on(api.account()), Ok(None));
    assert!(service.seen().is_empty(), "nothing is sent unasked");

    service.login([801, 802, 802, 803]);
    let code = block_on(api.login_code()).expect("a code");
    assert_eq!(
        &*code.content,
        format!("https://music.163.com/login?codekey={}", code.key)
    );
    let mut steps = Vec::new();
    let account = loop {
        match block_on(api.login_step(&code)).expect("a step") {
            LoginStep::Done(account) => break account,
            step => steps.push(step),
        }
    };
    assert_eq!(steps[0], LoginStep::Waiting);
    let LoginStep::Scanned { name, .. } = &steps[1] else {
        panic!("{:?}", steps[1]);
    };
    assert_eq!(&**name, "Somebody");
    assert_eq!(steps.len(), 3);
    assert_eq!((account.user.id.0, &*account.user.name), (7, "Somebody"));
    assert_eq!(account.membership, Membership::Vip);
    assert_eq!(block_on(api.account()), Ok(Some(account.clone())));

    let lists = block_on(api.my_playlists()).expect("playlists");
    let kinds: Vec<_> = lists.iter().map(|list| (list.id.0, list.kind)).collect();
    assert_eq!(
        kinds,
        [
            (10, PlaylistKind::Liked),
            (11, PlaylistKind::Own),
            (12, PlaylistKind::Subscribed),
        ]
    );
    assert_eq!(
        lists[0].song_count,
        Some(4),
        "songs from the cloud drive count"
    );
    assert!(lists[1].private && !lists[0].private);

    let liked = block_on(api.playlist(PlaylistId(10))).expect("a playlist");
    assert_eq!(liked.summary.kind, PlaylistKind::Liked);
    assert_eq!(liked.summary.song_count, Some(4));
    let entries: Vec<_> = liked
        .entries
        .iter()
        .map(|entry| (entry.song.0, entry.added_at))
        .collect();
    assert_eq!(
        entries,
        [(1, Some(1000)), (2, Some(900)), (3, None), (4, Some(700))]
    );

    // The third song is unreadable: it is missing, its neighbours are not.
    let [first, second] = &liked.songs[..] else {
        panic!("{} songs", liked.songs.len());
    };
    assert_eq!(&*first.title, "First");
    assert_eq!(first.subtitle.as_deref(), Some("Erstes"));
    assert_eq!(first.duration, Duration::from_millis(61_000));
    assert_eq!(first.access.play, Playability::Playable);
    assert_eq!(first.access.tag, Some(Tag::Vip));
    assert_eq!(first.access.best, Some(Quality::HiRes));
    assert!(matches!(&first.album.artwork, Artwork::Remote(url) if url.ends_with("1.jpg")));
    assert_eq!(
        second.access.play,
        Playability::Blocked(Block::NoCopyright),
        "privileges belong to songs by number"
    );
    assert!(second.access.greyed);

    let foreign = block_on(api.playlist(PlaylistId(12))).expect("a playlist");
    assert_eq!(foreign.summary.kind, PlaylistKind::Subscribed);
    assert!(foreign.songs.is_empty() && foreign.entries.len() == 2);

    let songs = block_on(api.songs(vec![SongId(4)])).expect("songs");
    assert_eq!(&*songs[0].title, "uploaded");
    assert_eq!(&*songs[0].artists[0].name, "me");
    assert!(songs[0].in_cloud);

    let media = block_on(api.media(sound(1, Quality::Lossless, Scene::Liked))).expect("an address");
    assert_eq!(&*media.url, "https://m7.music.126.net/x/abc.mp3?vuutv=1");
    assert_eq!(media.quality, Quality::ExHigh);
    assert_eq!(media.container, Some(Container::Mp3));
    assert_eq!((media.size, media.bitrate), (1234, 320_000));
    assert_eq!((media.gain, media.peak), (Some(-9.5), Some(0.75)));
    assert_eq!(media.md5.as_deref(), Some("abcdef"));
    assert_eq!(media.valid_for, Duration::from_secs(1200));
    let trial = media.trial.expect("an excerpt");
    assert_eq!(trial.end - trial.start, Duration::from_secs(30));

    // What was sent for all that.
    let seen = service.seen();
    let paths: Vec<&str> = seen.iter().map(|request| request.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/api/register/anonimous",
            "/api/login/qrcode/unikey",
            "/api/login/qrcode/client/login",
            "/api/login/qrcode/client/login",
            "/api/login/qrcode/client/login",
            "/api/login/qrcode/client/login",
            "/api/w/nuser/account/get",
            "/api/music-vip-membership/client/vip/info",
            "/api/user/playlist",
            "/api/v6/playlist/detail",
            "/api/playlist/v4/detail",
            "/api/v3/song/detail",
            "/api/song/enhance/player/url/v1",
        ]
    );
    assert!(
        seen.iter()
            .all(|request| request.target.starts_with("/eapi/"))
    );
    assert_eq!(seen[1].params["type"], "3");
    assert_eq!(
        seen[8].business(),
        json!({"uid": "7", "offset": "0", "limit": "1000"})
    );
    assert_eq!(
        seen[9].business(),
        json!({"id": "10", "n": "500", "s": "0", "newStyle": "true", "trialMode": "43", "checkToken": ""})
    );
    let key = seen[10].params["cache_key"].as_str().expect("a key");
    let query: String = crate::params::escape(key).collect();
    assert_eq!(
        seen[10].target,
        format!("/eapi/playlist/v4/detail?cache_key={query}")
    );
    assert_eq!(
        seen[11].business(),
        json!({"c": r#"[{"id":"4","v":0}]"#, "trialMode": "-1"})
    );
    assert_eq!(
        seen[12].business(),
        json!({
            "ids": r#"["1"]"#, "level": "lossless", "immerseType": "c51",
            "encodeType": "mp3", "trialMode": "43",
        })
    );

    // Who asks changes with the sign-in, and only then.
    assert!(!seen[0].cookie().contains("MUSIC_"));
    for request in &seen[1..6] {
        assert!(request.cookie().contains("; MUSIC_A=") && !request.cookie().contains("MUSIC_U"));
    }
    assert!(seen[6].cookie().contains("; MUSIC_U="));
    for request in &seen[7..] {
        assert!(request.cookie().contains("; MUSIC_U=") && !request.cookie().contains("MUSIC_A"));
        assert!(!request.cookie().contains("MUSIC_R_U"));
    }

    // The next run goes on from there.
    let sent = seen.len();
    bench.reopen(SignerConfig::default(), Upkeep::default());
    assert_eq!(block_on(bench.api.account()), Ok(Some(account)));
    eventually("the sign-in is refreshed", || {
        bench.service.count("/api/login/token/refresh") == 1
    });
    let refresh = &bench.service.seen()[sent];
    assert_eq!(refresh.params["checkToken"], "");
    assert!(refresh.cookie().contains("; MUSIC_R_U="));
    eventually("the new token is used", || {
        block_on(bench.api.my_playlists()).expect("playlists");
        let seen = bench.service.seen();
        seen.last()
            .is_some_and(|last| last.cookie().contains("refreshed"))
    });

    let log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(log.contains("/api/user/playlist"));
    assert!(!log.contains(SECRET), "{log}");
}

#[test]
fn requests_look_like_the_original() {
    let bench = Bench::signed_in();
    block_on(bench.api.playlist(PlaylistId(10))).expect("a playlist");
    let seen = bench.service.seen();
    let request = seen.last().expect("a request");

    let names: Vec<&str> = request
        .headers
        .iter()
        .map(|(name, _)| name.as_str())
        .filter(|name| *name != "host")
        .collect();
    assert_eq!(
        names,
        [
            "user-agent",
            "accept",
            "cookie",
            "content-type",
            "mconfig-info",
            "x-client-enc-state",
            "x-degrade-reason",
            "x-demote-scene",
            "x-embedded-cached",
            "x-last-cached",
            "content-length",
        ]
    );
    let Version {
        user_agent, appver, ..
    } = Version::builtin();
    assert_eq!(request.header("user-agent"), user_agent);
    assert!(user_agent.ends_with("Chrome/91.0.4472.164 NeteaseMusicDesktop/3.1.43.205627"));
    assert_eq!(
        request.header("mconfig-info"),
        r#"{"IuRPVVmc3WWul9fT":{"version":0,"appver":"3.1.43.205627"}}"#
    );
    assert_eq!(request.header("x-client-enc-state"), "DEGRADE");
    assert_eq!(request.header("x-degrade-reason"), "EncryptFailed");
    assert_eq!(request.header("x-demote-scene"), "choicePage");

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
    assert_eq!(request.params["e_r"], true);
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
fn without_upkeep_nothing_is_sent_unasked() {
    let mut bench = Bench::signed_in();
    let bare = Upkeep {
        refresh: false,
        recover: false,
    };
    bench.reopen(SignerConfig::default(), bare);
    let sent = bench.service.seen().len();
    assert!(block_on(bench.api.account()).expect("an answer").is_some());
    bench
        .service
        .say("/api/user/playlist", Say::json(json!({"code": 301})));
    let error = block_on(bench.api.my_playlists()).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::SignedOut);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(bench.service.seen().len(), sent + 1);

    block_on(bench.api.sign_out()).expect("signed out");
    eventually("the service is told", || {
        bench.service.count("/api/logout") == 1
    });
    bench
        .service
        .say("/api/register/anonimous", Say::json(json!({"code": 400})));
    let error = block_on(bench.api.login_code()).expect_err("turned down");
    assert!(error.detail.contains("code 400"));
    assert_eq!(bench.service.count("/api/register/anonimous"), 2);
    assert_eq!(bench.service.seen().len(), sent + 3);
}

#[test]
fn a_refused_visitor_registers_again() {
    let bench = Bench::new();
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    bench
        .service
        .say("/api/v3/song/detail", Say::json(json!({"code": 301})));
    for _ in 0..6 {
        block_on(bench.api.songs(vec![SongId(1)])).expect_err("refused");
    }
    // Once to begin with, then until it has happened four times in a minute.
    assert_eq!(bench.service.count("/api/register/anonimous"), 4);
}

#[test]
fn a_silent_service_is_offline_after_three_attempts() {
    let mut bench = Bench::signed_in();
    bench.lose_patience();
    let path = "/api/song/enhance/player/url/v1";
    for silence in [Say::Nothing, Say::Goodbye] {
        let before = bench.service.count(path);
        bench.service.say(path, silence);
        let error = block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
        .expect_err("silence");
        assert_eq!(error.kind, ErrorKind::Offline);
        assert!(!error.detail.contains("127.0.0.1") && !error.detail.contains(SECRET));
        assert_eq!(bench.service.count(path) - before, 3);
    }
}

#[test]
fn nobody_there_is_offline() {
    // Bound and dropped: nothing listens there now.
    let base = {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        format!("http://{}", socket.local_addr().expect("an address"))
    };
    let bench = Bench::tuned(|tuning| {
        tuning.base = base;
        // The system takes its time to say that nobody is there.
        tuning.read_timeout = Duration::from_millis(300);
    });
    let error = block_on(bench.api.login_code()).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::Offline);
}

#[test]
fn useless_answers_say_what_kind_they_are() {
    let bench = Bench::signed_in();
    let cases = [
        (Say::Status(502), ErrorKind::Server),
        (
            Say::Bytes(br#"{"code":404,"msg":"m"}"#.to_vec()),
            ErrorKind::NotFound,
        ),
        (Say::Bytes(b"<html>".to_vec()), ErrorKind::Protocol),
        (Say::Bytes(Vec::new()), ErrorKind::Protocol),
        (Say::json(json!({"code": 200})), ErrorKind::Protocol),
        (Say::json(json!({"code": 404})), ErrorKind::NotFound),
        (
            Say::json(json!({"code": 500, "msg": "m"})),
            ErrorKind::Server,
        ),
        (Say::json(json!({"code": "311"})), ErrorKind::SignedOut),
    ];
    for (say, kind) in cases {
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
    let path = "/api/song/like";
    drop(bench.api.set_liked(SongId(1), true));
    eventually("the change arrives", || bench.service.count(path) == 1);

    // Also one that takes more than one request.
    let held = bench.service.hold("/api/user/playlist");
    let answer = bench.api.delete_playlist(PlaylistId(11));
    eventually("its lists are asked for", || {
        bench.service.count("/api/user/playlist") == 1
    });
    drop(answer);
    drop(held);
    let path = "/api/playlist/delete";
    eventually("the change arrives", || bench.service.count(path) == 1);
}
