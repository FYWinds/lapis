//! Signed requests, and the fallback when signing is not possible.

use std::sync::{Arc, Condvar, Mutex};

use lapis_model::{Catalog, Library, SongId};
use lapis_signer_api::{API_VERSION, KeyRequestIn, KeyRequestOut, SealKey, SealRequestIn};
use serde_json::{Value, json};

use super::{
    Bench, STILL, block_on, eventually, poll_until,
    server::{Listener, Say, Service},
    wait_for,
};
use crate::{Connection, SignServer, SignerConfig, SignerKind, SigningStatus, SigningTrouble};

pub fn serve(service: &Service) {
    service.on("/api/key", |_| {
        Say::json(json!({"code": 200, "data": {"code": 200, "sealed": "material"}, "message": ""}))
    });
}

/// A mock signing server. It does not sign, but returns requests in a form that
/// the mock service recognizes.
struct PretendSigner {
    listener: Listener,
    alive: Arc<Mutex<bool>>,
    /// The operation whose answers are currently held back.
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
            if !*lives.lock().expect("no panic") {
                return Say::Status(500);
            }
            let (operation, released) = &*holds;
            let is_held =
                |held: &mut Option<_>| held.is_some_and(|it| request.target.ends_with(it));
            let turn = operation.lock().expect("no panic");
            drop(released.wait_while(turn, is_held).expect("no panic"));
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
        *self.alive.lock().expect("no panic") = false;
    }

    fn revive(&self) {
        *self.alive.lock().expect("no panic") = true;
    }

    fn hold(&self, operation: Option<&'static str>) {
        *self.held.0.lock().expect("no panic") = operation;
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

const SONG: &str = "/api/v3/song/detail";

impl Bench {
    /// Requests a song and returns whether the last request for it was signed.
    fn is_signed(&self) -> bool {
        block_on(self.api.songs(vec![SongId(1)])).expect("songs");
        self.service.last(SONG).target.starts_with("/xeapi/")
    }

    /// Requests are signed once there is a key, which the first one triggers.
    fn wait_for_key(&self) {
        let mut watch = self.api.watch_signing();
        self.is_signed();
        while !matches!(self.api.signing(), SigningStatus::Working(_)) {
            assert!(wait_for("a key", watch.changed()));
        }
        assert!(self.is_signed());
    }
}

/// The trouble, and whether it can end on its own.
fn trouble(status: SigningStatus) -> Option<(SigningTrouble, bool)> {
    match status {
        SigningStatus::Degraded {
            trouble, probing, ..
        } => Some((trouble, probing)),
        _ => None,
    }
}

#[test]
fn signing_starts_with_a_key_and_ends_with_the_signer() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    bench.wait_for_key();
    let key = bench.service.last("/api/key");
    assert!(key.target.starts_with("/eapi/"));
    assert_eq!(key.header("x-degrade-reason"), "EncryptFailed");
    assert_eq!(
        key.business(),
        json!({"known": "false", "uid": "7", "checkToken": ""})
    );

    assert!(bench.is_signed());
    let signed = bench.service.last(SONG);
    assert_eq!(signed.header("x-client-enc-state"), "ENCRYPTED");
    let session = signed.session.as_deref();
    assert_eq!(session, Some("session-1"), "issued once");
    assert!(signed.params.get("header").is_none());
    assert!(signed.cookie().contains("; MUSIC_U="));

    // The signer disappears while it is in use.
    let mut watch = bench.api.watch_signing();
    let working = SigningStatus::Working(SignerKind::Server);
    assert_eq!(bench.api.signing(), working);
    signer.die();
    let before = signer.calls("seal-request");
    assert!(!bench.is_signed() && !bench.is_signed());
    // Tried twice, then signing stops for good.
    assert_eq!(signer.calls("seal-request") - before, 2);
    let trouble = || trouble(bench.api.signing());
    assert!(block_on(Box::pin(watch.changed())));
    assert_eq!(trouble(), Some((SigningTrouble::Failed, false)));

    // The user retries.
    block_on(bench.api.retry_signing()).expect("a status");
    assert_eq!(trouble(), Some((SigningTrouble::Unreachable, false)));
    signer.revive();
    block_on(bench.api.retry_signing()).expect("a status");
    bench.wait_for_key();
    assert_eq!(bench.api.signing(), working);
}

#[test]
fn another_signer_takes_over_at_once() {
    let bench = Bench::signed_in();
    assert_eq!(bench.api.signing(), SigningStatus::NotSetUp);
    let signer = PretendSigner::start();
    let set = |url: Option<&str>, token: &str| {
        let mut config = signer.config();
        let server = config.server.as_mut().expect("a server");
        server.token = token.to_owned();
        if let Some(url) = url {
            server.url = url.to_owned();
        }
        block_on(bench.api.set_signer(config)).expect("a status")
    };
    // Pasted with a line break at the end.
    set(None, "token\n");
    bench.wait_for_key();

    // Another device gets its own key.
    let keys = bench.service.count("/api/key");
    block_on(bench.api.set_random_device(true)).expect("another device");
    bench.wait_for_key();
    let seen = bench.service.seen();
    let mut asked = seen.iter().filter(|request| request.path == "/api/key");
    let key = asked.nth(keys).expect("another key");
    assert_eq!(key.params["known"], "false");

    // The answer is from a server in front of the signing service.
    let doorman = Listener::start(|_| Say::Status(401));
    let wrong_token = Some((SigningTrouble::WrongToken, false));
    assert_eq!(trouble(set(Some(&doorman.base), "token")), wrong_token);
    let unsuitable = Some((SigningTrouble::Unsuitable, false));
    let status = set(Some("http://sign.example"), "token");
    assert_eq!(trouble(status), unsuitable);
    assert!(!bench.is_signed());
}

#[test]
fn the_next_signer_starts_without_the_key_of_the_last() {
    let mut bench = Bench::signed_in();
    let (last, next) = (PretendSigner::start(), PretendSigner::start());
    last.hold(Some("open-key-response"));
    bench.reopen(last.config(), STILL);
    assert!(!bench.is_signed());
    eventually("a key is requested", || {
        last.calls("open-key-response") == 1
    });

    // The key arrives during the search for the next signer.
    next.hold(Some("describe"));
    let answer = bench.api.set_signer(next.config());
    eventually("the next one is found", || next.calls("describe") == 1);
    assert_eq!(bench.api.signing(), SigningStatus::Connecting);
    last.hold(None);
    poll_until("the last one still signs", || bench.is_signed());

    next.hold(None);
    block_on(answer).expect("a status");
    eventually("it requests its own key", || {
        bench.service.count("/api/key") == 2
    });
    assert_eq!(bench.service.last("/api/key").params["known"], "false");

    // Its own key is not passed on to another signer either.
    bench.wait_for_key();
    assert_eq!(next.calls("open-key-response"), 1);
    block_on(bench.api.set_signer(last.config())).expect("a status");
    eventually("a third key is requested", || {
        bench.service.count("/api/key") == 3
    });
    assert_eq!(bench.service.last("/api/key").params["known"], "false");
}

#[test]
fn a_kept_key_signs_from_the_first_request() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    bench.wait_for_key();

    bench.reopen(signer.config(), STILL);
    assert!(bench.is_signed());
    eventually("the key is renewed", || {
        bench.service.count("/api/key") == 2
    });
    let key = bench.service.last("/api/key");
    assert!(key.target.starts_with("/eapi/"));
    assert_eq!(key.params["known"], "true");

    // Without the signer, its version is still used.
    bench.reopen(SignerConfig::default(), STILL);
    assert!(!bench.is_signed());
    let last = bench.service.last(SONG);
    assert!(last.header("user-agent").ends_with("3.1.44.1"));
    assert!(last.cookie().contains("; appver=3.1.44.1;"));
}

#[test]
fn turned_down_signatures_cost_no_answer() {
    let mut bench = Bench::signed_in();
    let signer = PretendSigner::start();
    bench.reopen(signer.config(), STILL);
    bench.wait_for_key();

    bench.service.turn_down_signatures(20_000, Vec::new());
    let sent = bench.service.seen().len();
    for _ in 0..4 {
        assert!(!bench.is_signed());
    }
    let seen = bench.service.seen();
    let story: Vec<&str> = seen[sent..]
        .iter()
        .map(|request| match request.header("x-degrade-reason") {
            "" => "signed",
            reason => reason,
        })
        .collect();
    assert_eq!(
        story.join(" "),
        "signed SingleDegrade signed SingleDegrade signed AutoDegrade AutoDegrade"
    );
    let turned_down = Some((SigningTrouble::TurnedDown, true));
    assert_eq!(trouble(bench.api.signing()), turned_down);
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
    bench.wait_for_key();
    like().expect("done");
    assert!(last());

    // The rejected request was not processed.
    let sent = bench.service.count(path);
    bench.service.turn_down_signatures(20_000, Vec::new());
    like().expect("done");
    assert!(bench.service.count(path) == sent + 2 && !last());

    let answer = json!({"code": 200}).to_string().into_bytes();
    bench.service.turn_down_signatures(20_000, answer);
    like().expect("done");
    assert!(bench.service.count(path) == sent + 3 && last());
}
