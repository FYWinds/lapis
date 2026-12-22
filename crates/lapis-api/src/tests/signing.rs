//! Signed requests, and what happens when they cannot be.

use std::sync::{Arc, Condvar, Mutex};

use lapis_model::{Catalog, Library, SongId};
use lapis_signer_api::{
    API_VERSION, KeyRequestIn, KeyRequestOut, KeyRequestType, SealKey, SealRequestIn, Session,
};
use serde_json::{Value, json};

use super::{
    Bench, STILL, block_on, eventually, identity, open,
    server::{Listener, Say, Service},
    tuning,
};
use crate::{
    Connection, SignServer, SignerConfig, SignerKind, SigningStatus, SigningTrouble, signer::Signer,
};

pub fn serve(service: &Service) {
    service.on("/api/key", |_| {
        Say::json(json!({"code": 200, "data": {"code": 200, "sealed": "material"}, "message": ""}))
    });
}

/// A sign server that does not sign, but says so in a form the pretend service
/// understands.
struct PretendSigner {
    listener: Listener,
    alive: Arc<Mutex<bool>>,
    /// The operation whose answers are kept back for now.
    held: Arc<(Mutex<Option<&'static str>>, Condvar)>,
}

impl PretendSigner {
    fn start() -> Self {
        let alive = Arc::new(Mutex::new(true));
        let lives = alive.clone();
        let held = Arc::new((Mutex::new(None), Condvar::new()));
        let holds = held.clone();
        let listener = Listener::start(move |request| {
            assert_eq!(request.header("authorization"), "Bearer token");
            if !*lives.lock().expect("a switch") {
                return Say::Status(500);
            }
            let (operation, released) = &*holds;
            let is_held =
                |held: &mut Option<_>| held.is_some_and(|it| request.target.ends_with(it));
            let turn = operation.lock().expect("a switch");
            drop(released.wait_while(turn, is_held).expect("a switch"));
            let input: Value = serde_json::from_slice(&request.body).unwrap_or_default();
            let output = match request.target.as_str() {
                "/below/v1/describe" => json!({
                    "api": API_VERSION, "algo_rev": 1, "platform": "pc", "appver": "3.1.44.1",
                    "user_agent": "agent/3.1.44.1", "mconfig_key": "config",
                }),
                "/below/v1/key-request" => {
                    let input: KeyRequestIn = serde_json::from_value(input).expect("the contract");
                    assert_eq!(input.appver, "3.1.44.1");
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
                    let input: SealRequestIn = serde_json::from_value(input).expect("the contract");
                    assert_eq!(input.key_blob, "blob");
                    let who = match input.key {
                        SealKey::Session(session) => session.id,
                        SealKey::Spare(key) => {
                            assert_eq!(key.len(), 24);
                            "none".to_owned()
                        }
                    };
                    return Say::Bytes(format!("{who}|{}", input.query).into_bytes());
                }
                other => panic!("{other}"),
            };
            Say::Bytes(output.to_string().into_bytes())
        });
        Self {
            listener,
            alive,
            held,
        }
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

    fn revive(&self) {
        *self.alive.lock().expect("a switch") = true;
    }

    fn hold(&self, operation: Option<&'static str>) {
        *self.held.0.lock().expect("a switch") = operation;
        self.held.1.notify_all();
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
    let mut watch = bench.api.watch_signing();
    assert_eq!(
        bench.api.signing(),
        SigningStatus::Working(SignerKind::Server)
    );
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
    let trouble = || match bench.api.signing() {
        SigningStatus::Degraded { trouble, .. } => Some(trouble),
        _ => None,
    };
    assert!(block_on(Box::pin(watch.changed())));
    assert_eq!(trouble(), Some(SigningTrouble::Failed));

    // The user has another look.
    block_on(bench.api.retry_signing()).expect("a status");
    assert_eq!(trouble(), Some(SigningTrouble::Unreachable));
    songs();
    assert!(last().target.starts_with("/eapi/"));
    signer.revive();
    block_on(bench.api.retry_signing()).expect("a status");
    eventually("requests are signed again", || {
        songs();
        last().target.starts_with("/xeapi/")
    });
    assert_eq!(
        bench.api.signing(),
        SigningStatus::Working(SignerKind::Server)
    );
}

#[test]
fn another_signer_takes_over_at_once() {
    let bench = Bench::signed_in();
    assert_eq!(bench.api.signing(), SigningStatus::NotSetUp);
    let mut watch = bench.api.watch_signing();
    let signer = PretendSigner::start();
    let set = |config| block_on(bench.api.set_signer(config)).expect("a status");
    let mut pasted = signer.config();
    pasted.server.as_mut().expect("a server").token = "token\n".to_owned();
    set(pasted);
    assert!(block_on(Box::pin(watch.changed())));
    let songs = || block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    let is_signed = || {
        songs();
        let last = bench.service.last("/api/v3/song/detail");
        last.target.starts_with("/xeapi/")
    };
    eventually("it works", || {
        bench.api.signing() == SigningStatus::Working(SignerKind::Server)
    });
    assert!(is_signed());

    // A device of its own gets a key of its own.
    let keys = bench.service.count("/api/key");
    block_on(bench.api.set_random_device(true)).expect("another device");
    eventually("it works for the other device", is_signed);
    let seen = bench.service.seen();
    let mut asked = seen.iter().filter(|request| request.path == "/api/key");
    let key = asked.nth(keys).expect("another key");
    assert_eq!(key.params["known"], "false");

    let trouble = |status| match status {
        SigningStatus::Degraded {
            trouble, probing, ..
        } => Some((trouble, probing)),
        _ => None,
    };
    let unsuitable = Some((SigningTrouble::Unsuitable, false));
    let mut wrong = signer.config();
    wrong.server.as_mut().expect("a server").url = "http://sign.example".to_owned();
    assert_eq!(trouble(set(wrong)), unsuitable);
    let wrong_token = Some((SigningTrouble::WrongToken, false));
    let mut wrong = signer.config();
    wrong.server.as_mut().expect("a server").token = "two\nlines".to_owned();
    assert_eq!(trouble(set(wrong)), wrong_token);
    // Not the service itself, but what stands in front of it.
    let doorman = Listener::start(|_| Say::Status(401));
    let mut stopped = signer.config();
    stopped.server.as_mut().expect("a server").url = doorman.base.clone();
    assert_eq!(trouble(set(stopped)), wrong_token);
    let missing = SignerConfig {
        library: Some(r"C:\nowhere\sign.dll".into()),
        server: None,
    };
    assert_eq!(trouble(set(missing)), unsuitable);
    assert!(!is_signed());
    assert_eq!(set(SignerConfig::default()), SigningStatus::NotSetUp);
}

#[test]
fn the_next_signer_starts_without_the_key_of_the_last() {
    let mut bench = Bench::signed_in();
    let (last, next) = (PretendSigner::start(), PretendSigner::start());
    last.hold(Some("open-key-response"));
    bench.reopen(last.config(), STILL);
    let songs = || block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
    songs();
    eventually("a key is asked for", || {
        last.calls("open-key-response") == 1
    });

    // It arrives while the next one is being looked for.
    next.hold(Some("describe"));
    let answer = bench.api.set_signer(next.config());
    eventually("the next one is found", || next.calls("describe") == 1);
    assert_eq!(bench.api.signing(), SigningStatus::Connecting);
    last.hold(None);
    eventually("the last one still signs", || {
        songs();
        let song = bench.service.last("/api/v3/song/detail");
        song.target.starts_with("/xeapi/")
    });

    next.hold(None);
    block_on(answer).expect("a status");
    eventually("it asks for a key of its own", || {
        bench.service.count("/api/key") == 2
    });
    assert_eq!(bench.service.last("/api/key").params["known"], "false");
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

    bench.service.turn_down_signatures(20_000, Vec::new());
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
    let status = bench.api.signing();
    let SigningStatus::Degraded {
        trouble, probing, ..
    } = status
    else {
        panic!("{status:?}");
    };
    assert_eq!((trouble, probing), (SigningTrouble::TurnedDown, true));
}

#[test]
fn a_change_somebody_answered_is_not_sent_again() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    let path = "/api/song/like";
    bench.service.say(path, Say::json(json!({"code": 200})));
    let like = || block_on(bench.api.set_liked(SongId(1), true));
    let last = || bench.service.last(path).target.starts_with("/xeapi/");
    eventually("requests are signed", || {
        like().expect("done");
        last()
    });

    // Nobody took it in.
    let sent = bench.service.count(path);
    bench.service.turn_down_signatures(20_000, Vec::new());
    like().expect("done");
    assert!(bench.service.count(path) == sent + 2 && !last());

    let answer = json!({"code": 200}).to_string().into_bytes();
    bench.service.turn_down_signatures(20_000, answer);
    like().expect("done");
    assert!(bench.service.count(path) == sent + 3 && last());
}

/// `LAPIS_SIGN_LIBRARY` names a sign library, `LAPIS_SIGN_URL` and
/// `LAPIS_SIGN_TOKEN` a running sign server. `LAPIS_SIGN_KEY` is key material for
/// the version they act as; nobody here can make any.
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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("a runtime");
    for (config, is_library) in [(library, true), (server, false)] {
        let dir = tempfile::tempdir().expect("a directory");
        let path = runtime.block_on(async {
            let connected = Signer::connect(&config, dir.path(), tuning("").signer).await;
            let (signer, describe) = connected.ok().flatten().expect("a backend");
            assert_eq!(matches!(signer, Signer::Library(_)), is_library);
            assert!(describe.user_agent.ends_with(&describe.appver));

            let input = KeyRequestIn {
                appver: describe.appver,
                key_blob: None,
                request_type: KeyRequestType::Active,
                device_id: identity().device_id,
                uid: String::new(),
            };
            let wanted = signer.key_request(&input).await.expect("a key request");
            assert!(wanted.path.starts_with("/api/"));
            let names_device = |(_, value): &(String, String)| *value == input.device_id;
            assert!(wanted.params.iter().any(names_device));

            let forged = lapis_signer_api::OpenKeyResponseIn {
                ctx: wanted.ctx,
                data: json!({"made": "up"}),
            };
            assert!(signer.open_key_response(&forged).await.is_err());

            let session = Session {
                key: "k".repeat(32),
                id: "session".to_owned(),
            };
            for key in [
                SealKey::Session(session),
                SealKey::Spare("AAAAAAAAAAAAAAAAAAAAAA==".to_owned()),
            ] {
                let input = SealRequestIn {
                    query: "ids=1".to_owned(),
                    key_blob: var("LAPIS_SIGN_KEY"),
                    key,
                };
                let body = signer.seal(&input).await.expect("a signed body");
                assert!(!body.contains(&input.query));
            }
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
