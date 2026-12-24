//! Decides whether requests are signed, and with which key.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lapis_signer_api::{SealKey, Session};

use crate::signing::{SignerKind, SigningStatus, SigningTrouble};

const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const FAILURE_LIMIT: usize = 3;
const KEY_REQUEST_INTERVAL: Duration = Duration::from_secs(120);
const SPARE_KEY_LIFE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Normal,
    /// There is no key, or the signer has failed.
    Local,
    /// The server asked all clients to stop signing.
    Global,
    /// Too many signed requests were rejected.
    Auto,
}

impl Health {
    /// The reason that unsigned requests send to the server.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Normal => "SingleDegrade",
            Self::Local => "EncryptFailed",
            Self::Global => "GlobalDegrade",
            Self::Auto => "AutoDegrade",
        }
    }
}

/// The server's response to a signed request.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    pub accepted: bool,
    pub refresh_key: bool,
    /// Signing was just suspended. The caller has to probe until it works
    /// again.
    pub start_probing: bool,
}

pub struct Gate {
    health: Health,
    failures: VecDeque<Instant>,
    key: Option<Arc<str>>,
    session: Option<Session>,
    /// Used instead of a session until the server issues one.
    spare: Option<(String, Instant)>,
    key_requested: Option<Instant>,
    /// The signer failed. Signing cannot resume in this process.
    broken: bool,
    /// When the current health state began.
    since: SystemTime,
    /// When the first key request failed.
    keyless: Option<SystemTime>,
}

impl Gate {
    pub fn new(key: Option<Arc<str>>) -> Self {
        Self {
            health: if key.is_some() {
                Health::Normal
            } else {
                Health::Local
            },
            failures: VecDeque::new(),
            key,
            session: None,
            spare: None,
            key_requested: None,
            broken: false,
            since: SystemTime::now(),
            keyless: None,
        }
    }

    pub fn health(&self) -> Health {
        self.health
    }

    pub fn status(&self, by: SignerKind) -> SigningStatus {
        let degraded = |trouble, since| SigningStatus::Degraded {
            trouble,
            since,
            probing: trouble == SigningTrouble::TurnedDown,
        };
        match self.health {
            Health::Normal => SigningStatus::Working(by),
            Health::Local if self.broken => degraded(SigningTrouble::Failed, self.since),
            Health::Local => match self.keyless {
                Some(since) => degraded(SigningTrouble::NoKey, since),
                None => SigningStatus::Connecting,
            },
            Health::Global => degraded(SigningTrouble::Paused, self.since),
            Health::Auto => degraded(SigningTrouble::TurnedDown, self.since),
        }
    }

    /// Records that a key request has failed.
    pub fn no_key(&mut self) {
        if self.key.is_none() {
            self.keyless.get_or_insert_with(SystemTime::now);
        }
    }

    /// Returns the key material and the key to encrypt the next request with,
    /// or `None` if there is nothing to sign with. Does not check `health`.
    pub fn keys(&mut self, now: Instant) -> Option<(Arc<str>, SealKey)> {
        let blob = self.key.clone().filter(|_| !self.broken)?;
        let key = match &self.session {
            Some(session) => SealKey::Session(session.clone()),
            None => SealKey::Spare(self.spare(now)?),
        };
        Some((blob, key))
    }

    /// Requests without a session share one key for a minute, no matter how
    /// often it is used.
    fn spare(&mut self, now: Instant) -> Option<String> {
        if let Some((key, made)) = &self.spare
            && now.duration_since(*made) < SPARE_KEY_LIFE
        {
            return Some(key.clone());
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).ok()?;
        let key = STANDARD.encode(bytes);
        self.spare = Some((key.clone(), now));
        Some(key)
    }

    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }

    /// Whether new key material may be requested now. Records the attempt.
    pub fn may_request_key(&mut self, now: Instant) -> bool {
        let soon = self
            .key_requested
            .is_some_and(|last| now.duration_since(last) < KEY_REQUEST_INTERVAL);
        if soon || self.broken {
            return false;
        }
        self.key_requested = Some(now);
        true
    }

    pub fn set_key(&mut self, key: Arc<str>) {
        // Without a key, a missing key is the only reason for `Local`.
        if self.key.is_none() && self.health == Health::Local && !self.broken {
            self.recover();
        }
        self.key = Some(key);
    }

    pub fn set_session(&mut self, key: &str, id: &str) {
        if !key.is_empty() && !id.is_empty() {
            self.session = Some(Session {
                key: key.to_owned(),
                id: id.to_owned(),
            });
        }
    }

    pub fn give_up(&mut self) {
        self.broken = true;
        self.enter(Health::Local);
    }

    /// Processes the status header of the answer to a signed request.
    pub fn judge(&mut self, status: Option<i64>, now: Instant) -> Verdict {
        let mut verdict = Verdict::default();
        let before = self.health;
        match status {
            None => verdict.accepted = true,
            Some(200) => {
                verdict.accepted = true;
                self.recover_from(Health::Auto);
            }
            Some(10_000) => {
                verdict.accepted = true;
                verdict.refresh_key = true;
                self.recover_from(Health::Auto);
            }
            Some(9_999) => {
                verdict.accepted = true;
                self.recover_from(Health::Global);
            }
            Some(8_888) => self.degrade(Health::Global),
            Some(20_000) => self.record_failure(now),
            Some(20_002) => {
                verdict.refresh_key = true;
                self.record_failure(now);
            }
            Some(22_230 | 22_231) => self.degrade(Health::Auto),
            Some(_) => {}
        }
        verdict.start_probing = self.health == Health::Auto && before != Health::Auto;
        verdict
    }

    fn record_failure(&mut self, now: Instant) {
        if self.health != Health::Normal {
            return;
        }
        self.failures
            .retain(|at| now.duration_since(*at) < FAILURE_WINDOW);
        self.failures.push_back(now);
        if self.failures.len() >= FAILURE_LIMIT {
            self.degrade(Health::Auto);
        }
    }

    fn degrade(&mut self, to: Health) {
        if !self.broken {
            self.enter(to);
        }
    }

    fn recover_from(&mut self, from: Health) {
        if self.health == from {
            self.recover();
        }
    }

    fn recover(&mut self) {
        self.enter(Health::Normal);
        self.failures.clear();
    }

    fn enter(&mut self, health: Health) {
        if self.health != health {
            self.health = health;
            self.since = SystemTime::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> Gate {
        Gate::new(Some("key".into()))
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn three_failures_in_a_minute_stop_signing() {
        let start = Instant::now();
        let mut gate = gate();
        // The first two have expired by the time the next ones arrive.
        for seconds in [0, 1, 61, 62] {
            let verdict = gate.judge(Some(20_000), after(start, seconds));
            assert_eq!(verdict, Verdict::default());
            assert_eq!(gate.health(), Health::Normal);
        }
        let verdict = gate.judge(Some(20_002), after(start, 63));
        assert!(verdict.refresh_key && verdict.start_probing && !verdict.accepted);
        assert_eq!(gate.health(), Health::Auto);

        // Already suspended: no second probe.
        assert!(!gate.judge(Some(22_230), after(start, 64)).start_probing);

        gate.judge(Some(200), after(start, 65));
        assert_eq!(gate.health(), Health::Normal);
        // The failure count was reset.
        gate.judge(Some(20_000), after(start, 66));
        assert_eq!(gate.health(), Health::Normal);
    }

    #[test]
    fn each_state_has_its_own_way_back() {
        let now = Instant::now();
        let mut gate = gate();
        assert!(!gate.judge(Some(8_888), now).accepted);
        assert_eq!(gate.health(), Health::Global);
        gate.judge(Some(200), now);
        assert_eq!(gate.health(), Health::Global);
        assert!(gate.judge(Some(9_999), now).accepted);
        assert_eq!(gate.health(), Health::Normal);

        assert!(gate.judge(Some(22_231), now).start_probing);
        gate.judge(Some(9_999), now);
        gate.set_key("new".into());
        assert_eq!(gate.health(), Health::Auto);
        let verdict = gate.judge(Some(10_000), now);
        assert!(verdict.accepted && verdict.refresh_key);
        assert_eq!(gate.health(), Health::Normal);
    }

    #[test]
    fn a_broken_signer_stays_broken() {
        let now = Instant::now();
        let mut gate = gate();
        gate.give_up();
        // Answers to requests signed earlier can still arrive.
        gate.judge(Some(22_230), now);
        gate.judge(Some(200), now);
        gate.set_key("new".into());
        assert_eq!(gate.health(), Health::Local);
        assert!(gate.keys(now).is_none());
        assert!(!gate.may_request_key(now));
    }

    #[test]
    fn the_spare_key_lasts_a_minute_and_yields_to_a_session() {
        let start = Instant::now();
        let mut gate = gate();
        let mut spare = |seconds| match gate.keys(after(start, seconds)) {
            Some((_, SealKey::Spare(key))) => key,
            _ => panic!("no session yet"),
        };
        let first = spare(0);
        assert_eq!(first, spare(59));
        // Using the key does not extend its lifetime.
        let second = spare(60);
        assert_ne!(first, second);
        assert_eq!(second, spare(61));

        gate.set_session("", "id");
        assert!(matches!(gate.keys(start), Some((_, SealKey::Spare(_)))));
        gate.set_session("k", "id");
        assert!(matches!(gate.keys(start), Some((_, SealKey::Session(_)))));
    }

    #[test]
    fn keys_are_requested_at_most_every_two_minutes() {
        let start = Instant::now();
        let mut gate = gate();
        assert!(gate.may_request_key(start));
        assert!(!gate.may_request_key(after(start, 119)));
        assert!(gate.may_request_key(after(start, 120)));
    }
}
