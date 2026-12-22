//! The whole crate against a pretend service on this machine.

mod audio;
mod server;

use std::{
    path::Path,
    sync::{Arc, Mutex, Once, PoisonError},
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use lapis_device::Identity;
use lapis_model::{
    Artwork, Backend, Block, Container, ErrorKind, LoginStep, MediaRequest, Membership,
    Playability, PlaylistId, PlaylistKind, Quality, Scene, SessionEnd, SongId, Tag,
};
use lapis_signer_api::{KeyRequestIn, KeyRequestOut, KeyRequestType, Op};
use serde_json::{Value, json};
use server::{Listener, Say, Service};

use crate::{
    Api, Config, SignServer, SignerConfig, Upkeep, audio::HOST_GROUPS, client::Tuning,
    signer::Signer, version::Version,
};

/// Part of everything that must not show up in logs and errors.
const SECRET: &str = "5EC2E7";

fn block_on<T>(mut answer: impl Future<Output = T> + Unpin) -> T {
    // Not tokio's: answers have to work without it.
    struct Unpark(thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(value) = std::pin::Pin::new(&mut answer).poll(&mut cx) {
            return value;
        }
        thread::park();
    }
}

fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < limit, "never happened: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

static LOG: Mutex<String> = Mutex::new(String::new());

fn collect_logs() {
    struct Collector;
    impl log::Log for Collector {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, record: &log::Record) {
            let mut log = LOG.lock().unwrap_or_else(PoisonError::into_inner);
            log.push_str(&format!("{}: {}\n", record.target(), record.args()));
        }
        fn flush(&self) {}
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        log::set_logger(&Collector).expect("the only logger");
        log::set_max_level(log::LevelFilter::Trace);
    });
}

fn identity() -> Identity {
    Identity {
        device_id: format!("{SECRET}{}", "0".repeat(46)),
        client_sign: format!("{SECRET}@@@DISK@@@@@@uuid"),
        mode: "Model; X1".to_owned(),
    }
}

fn tuning(base: &str) -> Tuning {
    Tuning {
        base: base.to_owned(),
        proxy: false,
        connect_timeout: Duration::from_secs(5),
        read_timeout: Duration::from_millis(300),
        poll_interval: Duration::from_millis(20),
        refresh_delay: Duration::ZERO,
        silence: Duration::from_millis(200),
        host_pause: Duration::from_millis(1),
        files: None,
    }
}

/// Sends what is meant for the hosts of files to this machine.
pub fn divert(files: reqwest::ClientBuilder, tuning: &Tuning) -> reqwest::ClientBuilder {
    let here = ([127, 0, 0, 1], tuning.files.unwrap_or_default()).into();
    HOST_GROUPS
        .into_iter()
        .flatten()
        .fold(files, |files, host| {
            files.resolve(&format!("{host}.music.126.net"), here)
        })
}

fn open(dir: &Path, base: &str, signer: SignerConfig, upkeep: Upkeep) -> Api {
    open_as(identity(), dir, base, signer, upkeep)
}

fn open_as(
    identity: Identity,
    dir: &Path,
    base: &str,
    signer: SignerConfig,
    upkeep: Upkeep,
) -> Api {
    collect_logs();
    let config = Config {
        identity,
        upkeep,
        data_dir: dir.to_owned(),
        signer,
    };
    Api::with_tuning(config, tuning(base)).expect("an API")
}

fn sound(song: u64, quality: Quality, scene: Scene) -> MediaRequest {
    MediaRequest {
        song: SongId(song),
        quality,
        scene,
    }
}

/// Looks at an answer once, without waiting for it.
fn glance<T>(answer: &mut (impl Future<Output = T> + Unpin)) -> Option<T> {
    match std::pin::Pin::new(answer).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Some(value),
        Poll::Pending => None,
    }
}

/// Without the refresh, whose time of arrival nobody can tell.
const STILL: Upkeep = Upkeep {
    refresh: false,
    recover: true,
};

struct Bench {
    api: Api,
    service: Service,
    dir: tempfile::TempDir,
}

impl Bench {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let service = Service::start();
        let api = open(dir.path(), &service.base, SignerConfig::default(), STILL);
        Self { api, service, dir }
    }

    fn signed_in() -> Self {
        let bench = Self::new();
        bench.sign_in();
        bench
    }

    fn sign_in(&self) {
        self.service.login([803]);
        let code = block_on(self.api.login_code()).expect("a code");
        let step = block_on(self.api.login_step(&code)).expect("a step");
        assert!(matches!(step, LoginStep::Done(_)));
    }

    fn reopen(&mut self, signer: SignerConfig, upkeep: Upkeep) {
        self.api = open(self.dir.path(), &self.service.base, signer, upkeep);
    }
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
    assert_eq!(lists[0].song_count, 4, "songs from the cloud drive count");
    assert!(lists[1].private && !lists[0].private);

    let liked = block_on(api.playlist(PlaylistId(10))).expect("a playlist");
    assert_eq!(liked.summary.kind, PlaylistKind::Liked);
    assert_eq!(liked.summary.song_count, 4);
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
        seen[7].business(),
        json!({"uid": "7", "offset": "0", "limit": "1000"})
    );
    assert_eq!(
        seen[8].business(),
        json!({"id": "10", "n": "500", "s": "0", "newStyle": "true", "trialMode": "43", "checkToken": ""})
    );
    let key = seen[9].params["cache_key"].as_str().expect("a key");
    let query: String = crate::params::escape(key).collect();
    assert_eq!(
        seen[9].target,
        format!("/eapi/playlist/v4/detail?cache_key={query}")
    );
    assert_eq!(
        seen[10].business(),
        json!({"c": r#"[{"id":"4","v":0}]"#, "trialMode": "-1"})
    );
    assert_eq!(
        seen[11].business(),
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
    let other = Identity {
        device_id: "F".repeat(52),
        ..identity()
    };
    let signer = SignerConfig::default();
    let api = open_as(other, dir.path(), &service.base, signer.clone(), STILL);
    assert_eq!(block_on(api.account()), Ok(None));
    let end = block_on(api.session_ended()).expect("the news");
    assert!(end.message.is_some());
    block_on(api.songs(vec![SongId(1)])).expect("songs");
    let seen = service.seen();
    assert!(!seen.last().expect("a request").cookie().contains("MUSIC_U"));

    // It does not come back with the first device either.
    drop(api);
    let api = open(dir.path(), &service.base, signer, STILL);
    assert_eq!(block_on(api.account()), Ok(None));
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
    bench
        .service
        .say("/api/register/anonimous", Say::json(json!({"code": 400})));
    let error = block_on(bench.api.login_code()).expect_err("turned down");
    assert!(error.detail.contains("code 400"));
    assert_eq!(bench.service.count("/api/register/anonimous"), 2);
    assert_eq!(bench.service.seen().len(), sent + 2);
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
    let mut early = bench.api.session_ended();
    assert!(glance(&mut early).is_none());
    block_on(bench.api.my_playlists()).expect_err("refused");
    assert_eq!(block_on(bench.api.account()), Ok(None));
    // Whoever listened when it happened gave up; the next one still hears it.
    drop(early);
    assert_eq!(
        block_on(bench.api.session_ended()),
        Ok(SessionEnd {
            title: Some("t".into()),
            message: Some("m".into()),
            clear_queue: true,
        })
    );
    assert!(
        glance(&mut bench.api.session_ended()).is_none(),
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
    let end = bench.api.session_ended();
    let waiting = thread::spawn(move || block_on(end));
    block_on(bench.api.my_playlists()).expect_err("refused");
    let end = waiting.join().expect("no panic");
    assert_eq!(end, Ok(SessionEnd::default()));

    // Nobody hears of the second end before somebody signs in again.
    bench.sign_in();
    block_on(bench.api.my_playlists()).expect_err("refused");
    bench.sign_in();
    let mut end = bench.api.session_ended();
    assert!(glance(&mut end).is_none(), "old news");
    // One's own signing out is none either.
    block_on(bench.api.sign_out()).expect("signed out");
    assert!(glance(&mut end).is_none());

    drop(bench);
    assert!(block_on(end).is_err(), "not left waiting forever");
}

#[test]
fn a_visitor_plays_from_nowhere_in_particular() {
    let bench = Bench::new();
    block_on(bench.api.media(sound(1, Quality::Standard, Scene::Daily))).expect("an address");
    let seen = bench.service.seen();
    assert_eq!(seen.last().expect("a request").params["trialMode"], "-1");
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
fn signing_out_works_without_the_service() {
    let mut bench = Bench::signed_in();
    let sent = bench.service.seen().len();
    assert_eq!(block_on(bench.api.sign_out()), Ok(()));
    assert_eq!(block_on(bench.api.account()), Ok(None));
    assert_eq!(bench.service.seen().len(), sent);
    bench.reopen(SignerConfig::default(), STILL);
    assert_eq!(block_on(bench.api.account()), Ok(None));
}

#[test]
fn a_silent_service_is_offline_after_three_attempts() {
    let bench = Bench::signed_in();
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
    let dir = tempfile::tempdir().expect("a directory");
    // Bound and dropped: nothing listens there now.
    let base = {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        format!("http://{}", socket.local_addr().expect("an address"))
    };
    let api = open(dir.path(), &base, SignerConfig::default(), STILL);
    let error = block_on(api.login_code()).expect_err("nobody");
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
fn a_song_can_fail_by_itself() {
    let bench = Bench::signed_in();
    let path = "/api/song/enhance/player/url/v1";
    for (item, kind) in [
        (
            json!({"id": 1, "code": 404, "url": null}),
            ErrorKind::Denied,
        ),
        (
            json!({"id": 1, "code": 200, "url": null, "md5": null}),
            ErrorKind::Denied,
        ),
        (
            json!({"id": 1, "code": -460, "message": "m"}),
            ErrorKind::Server,
        ),
    ] {
        bench
            .service
            .say(path, Say::json(json!({"code": 200, "data": [item]})));
        let error = block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
        .expect_err("no media");
        assert_eq!(error.kind, kind);
    }
}

#[test]
fn a_loudness_nobody_measured_is_missing() {
    let bench = Bench::signed_in();
    for (gain, peak) in [(json!(0), json!(null)), (json!(-0.00005), json!(0))] {
        let item = json!({
            "code": 200, "url": "http://m7.music.126.net/x", "md5": "a", "gain": gain, "peak": peak,
        });
        bench.service.say(
            "/api/song/enhance/player/url/v1",
            Say::json(json!({"code": 200, "data": [item]})),
        );
        let media = block_on(
            bench
                .api
                .media(sound(1, Quality::Standard, Scene::Elsewhere)),
        )
        .expect("an address");
        assert_eq!((media.gain, media.peak), (None, None));
    }
}

#[test]
fn special_qualities_are_asked_for_only_where_they_exist() {
    let bench = Bench::signed_in();
    let level = |song| {
        block_on(
            bench
                .api
                .media(sound(song, Quality::JyMaster, Scene::Elsewhere)),
        )
        .expect("an address");
        bench.service.seen().last().expect("a request").params["level"].clone()
    };
    // Unknown so far, so the service is asked; the second time it is known.
    assert_eq!(level(1), "hires");
    assert_eq!(level(1), "hires");
    assert_eq!(level(6), "jyeffect");
    assert_eq!(bench.service.count("/api/song/enhance/privilege"), 2);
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

#[test]
fn a_dropped_answer_is_a_cancelled_request() {
    let bench = Bench::signed_in();
    let path = "/api/v3/song/detail";
    bench.service.say(path, Say::Nothing);
    let answer = bench.api.songs(vec![SongId(1)]);
    eventually("the request arrives", || bench.service.count(path) == 1);
    drop(answer);
    eventually("the connection is closed", || bench.service.hung_up() == 1);
    // Without the cancellation it would be sent twice more.
    thread::sleep(Duration::from_millis(500));
    assert_eq!(bench.service.count(path), 1);
}

/// A sign server that does not sign, but says so in a form the pretend service
/// understands.
struct PretendSigner {
    listener: Listener,
    alive: Arc<Mutex<bool>>,
}

impl PretendSigner {
    fn start() -> Self {
        let alive = Arc::new(Mutex::new(true));
        let lives = alive.clone();
        let listener = Listener::start(move |request| {
            assert_eq!(request.header("authorization"), "Bearer token");
            if !*lives.lock().expect("a switch") {
                return Say::Status(500);
            }
            let input: Value = serde_json::from_str(&request.body).unwrap_or_default();
            let output = match request.target.as_str() {
                "/below/v1/describe" => json!({
                    "api": 1, "algo_rev": 1, "platform": "pc", "appver": "3.1.44.1",
                    "user_agent": "agent/3.1.44.1", "mconfig_key": "config",
                }),
                "/below/v1/key-request" => {
                    let input: KeyRequestIn = serde_json::from_value(input).expect("the contract");
                    let known = input.key_blob.is_some();
                    serde_json::to_value(KeyRequestOut {
                        path: "/api/key".to_owned(),
                        params: vec![
                            ("known".to_owned(), known.to_string()),
                            ("uid".to_owned(), input.uid),
                        ],
                        check_token: String::new(),
                        ctx: "context".to_owned(),
                    })
                    .expect("JSON")
                }
                "/below/v1/open-key-response" => {
                    assert_eq!(input["ctx"], "context");
                    assert_eq!(input["data"]["sealed"], "material");
                    json!({"key_blob": "blob"})
                }
                "/below/v1/seal-request" => {
                    assert_eq!(input["key_blob"], "blob");
                    let who = match input["session"]["id"].as_str() {
                        Some(id) => id.to_owned(),
                        None => {
                            assert_eq!(input["nosession_key"].as_str().map(str::len), Some(24));
                            "none".to_owned()
                        }
                    };
                    let query = input["query"].as_str().expect("a query");
                    return Say::Bytes(format!("{who}|{query}").into_bytes());
                }
                other => panic!("{other}"),
            };
            Say::Bytes(output.to_string().into_bytes())
        });
        Self { listener, alive }
    }

    fn config(&self) -> SignerConfig {
        SignerConfig {
            library: None,
            server: Some(SignServer {
                url: format!("{}/below/", self.listener.base),
                token: "token".to_owned(),
            }),
        }
    }

    fn die(&self) {
        *self.alive.lock().expect("a switch") = false;
    }

    fn calls(&self, operation: &str) -> usize {
        self.listener
            .seen()
            .iter()
            .filter(|request| request.target.ends_with(operation))
            .count()
    }
}

#[test]
fn signing_starts_with_a_key_and_ends_with_the_signer() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    let songs = || block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    let last = || {
        let seen = bench.service.seen();
        seen.into_iter()
            .rfind(|request| request.path == "/api/v3/song/detail")
            .expect("a request")
    };

    eventually("requests are signed", || {
        songs();
        last().target.starts_with("/xeapi/")
    });
    let seen = bench.service.seen();
    let key = seen
        .iter()
        .find(|request| request.path == "/api/key")
        .expect("a key request");
    assert!(key.target.starts_with("/eapi/"));
    assert_eq!(key.header("x-degrade-reason"), "EncryptFailed");
    assert_eq!(
        key.business(),
        json!({"known": "false", "uid": "7", "checkToken": ""})
    );
    assert!(key.header("user-agent").ends_with("3.1.44.1"));

    songs();
    let signed = last();
    assert_eq!(signed.header("x-client-enc-state"), "ENCRYPTED");
    assert!(
        signed
            .headers
            .iter()
            .all(|(name, _)| name != "x-degrade-reason")
    );
    assert_eq!(
        signed.session.as_deref(),
        Some("session-1"),
        "handed out once"
    );
    assert!(signed.params.get("header").is_none());
    assert_eq!(signed.params["e_r"], "true");
    assert!(signed.cookie().contains("; MUSIC_U="));

    // Halfway through, the signer is gone.
    signer.die();
    let before = signer.calls("seal-request");
    songs();
    let unsigned = last();
    assert!(unsigned.target.starts_with("/eapi/"));
    assert_eq!(unsigned.header("x-degrade-reason"), "EncryptFailed");
    assert_eq!(signer.calls("seal-request") - before, 2);
    songs();
    assert_eq!(
        signer.calls("seal-request") - before,
        2,
        "given up for good"
    );
}

#[test]
fn a_kept_key_signs_from_the_first_request() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    eventually("a key is there", || {
        signer.calls("open-key-response") == 1 && {
            block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
            let seen = bench.service.seen();
            seen.last()
                .expect("a request")
                .target
                .starts_with("/xeapi/")
        }
    });

    let sent = bench.service.seen().len();
    bench.reopen(signer.config(), STILL);
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    eventually("the key is renewed", || {
        bench.service.count("/api/key") == 2
    });
    let seen = bench.service.seen();
    let of = |path| {
        seen[sent..]
            .iter()
            .find(|request| request.path == path)
            .expect("a request")
    };
    assert!(of("/api/v3/song/detail").target.starts_with("/xeapi/"));
    let key = of("/api/key");
    assert!(key.target.starts_with("/eapi/"));
    assert_eq!(key.header("x-degrade-reason"), "SingleDegrade");
    assert_eq!(key.params["known"], "true");

    // Without the signer its version is still the one to show.
    bench.reopen(SignerConfig::default(), STILL);
    block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    let seen = bench.service.seen();
    let last = seen.last().expect("a request");
    assert!(last.header("user-agent").ends_with("3.1.44.1"));
    assert!(last.cookie().contains("; appver=3.1.44.1;"));
}

#[test]
fn turned_down_signatures_cost_no_answer() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    let songs = || block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    eventually("requests are signed", || {
        songs();
        let seen = bench.service.seen();
        seen.last()
            .expect("a request")
            .target
            .starts_with("/xeapi/")
    });

    bench.service.turn_down_signatures(20_000);
    let sent = bench.service.seen().len();
    for _ in 0..4 {
        songs();
    }
    let seen = bench.service.seen();
    let story: Vec<(bool, &str)> = seen[sent..]
        .iter()
        .map(|request| {
            let signed = request.target.starts_with("/xeapi/");
            let reason = if signed {
                ""
            } else {
                request.header("x-degrade-reason")
            };
            (signed, reason)
        })
        .collect();
    assert_eq!(
        story,
        [
            (true, ""),
            (false, "SingleDegrade"),
            (true, ""),
            (false, "SingleDegrade"),
            (true, ""),
            (false, "AutoDegrade"),
            (false, "AutoDegrade"),
        ]
    );
}

/// `LAPIS_SIGN_LIBRARY` names a sign library, `LAPIS_SIGN_URL` and
/// `LAPIS_SIGN_TOKEN` a running sign server.
#[test]
#[ignore = "needs real sign backends"]
fn real_backends_speak_the_contract() {
    let var = |name| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let library = SignerConfig {
        library: Some(var("LAPIS_SIGN_LIBRARY").into()),
        server: None,
    };
    let server = SignerConfig {
        library: None,
        server: Some(SignServer {
            url: var("LAPIS_SIGN_URL"),
            token: var("LAPIS_SIGN_TOKEN"),
        }),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    for (config, is_library) in [(library, true), (server, false)] {
        let dir = tempfile::tempdir().expect("a directory");
        let path = runtime.block_on(async {
            let (signer, describe) = Signer::connect(&config, dir.path())
                .await
                .expect("a backend");
            assert_eq!(matches!(signer, Signer::Library(_)), is_library);
            assert!(describe.user_agent.ends_with(&describe.appver));

            let input = KeyRequestIn {
                key_blob: None,
                request_type: KeyRequestType::Active,
                device_id: identity().device_id,
                uid: String::new(),
            };
            let wanted: KeyRequestOut = signer
                .request(Op::KeyRequest, &input)
                .await
                .expect("a key request");
            assert!(wanted.path.starts_with("/api/"));
            let names_device = |(_, value): &(String, String)| *value == input.device_id;
            assert!(wanted.params.iter().any(names_device));

            let forged = lapis_signer_api::OpenKeyResponseIn {
                ctx: wanted.ctx,
                data: json!({"made": "up"}),
            };
            signer.open_key_response(&forged).await.expect_err("forged");
            wanted.path
        });

        // With a key it cannot get, the whole crate goes on unsigned.
        let bench_dir = tempfile::tempdir().expect("a directory");
        let service = Service::start();
        let material = json!({"code": 200, "data": {"code": 200, "made": "up"}});
        service.say(&path, Say::json(material));
        let api = open(bench_dir.path(), &service.base, config, STILL);
        block_on(api.songs(vec![SongId(1)])).expect("songs");
        eventually("a key is asked for", || service.count(&path) == 1);
        block_on(api.songs(vec![SongId(1)])).expect("songs");
        assert!(
            service
                .seen()
                .iter()
                .all(|request| request.target.starts_with("/eapi/"))
        );
    }
}
