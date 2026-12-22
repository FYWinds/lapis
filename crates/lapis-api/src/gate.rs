//! Whether requests are signed, and with what.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lapis_signer_api::Session;

use crate::signing::{SignerKind, SigningStatus, SigningTrouble};

const FAILURE_WINDOW: Duration = Duration::from_secs(60);
const FAILURE_LIMIT: usize = 3;
const KEY_REQUEST_INTERVAL: Duration = Duration::from_secs(120);
const SPARE_KEY_LIFE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Normal,
    /// Nothing to sign with on this side.
    Local,
    /// The server asked everybody to stop.
    Global,
    /// Too many signed requests were turned down.
    Auto,
}

impl Health {
    /// How an unsigned request explains itself.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Normal => "SingleDegrade",
            Self::Local => "EncryptFailed",
            Self::Global => "GlobalDegrade",
            Self::Auto => "AutoDegrade",
        }
    }
}

/// What the server made of a signed request.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Verdict {
    pub accepted: bool,
    pub refresh_key: bool,
    /// Signing was just given up; somebody has to find out when it works again.
    pub start_probing: bool,
}

/// What a request is signed with.
pub struct Keys {
    pub blob: Arc<str>,
    pub session: Option<Session>,
    /// Set exactly when there is no session.
    pub spare: Option<String>,
}

pub struct Gate {
    health: Health,
    failures: VecDeque<Instant>,
    key: Option<Arc<str>>,
    session: Option<Session>,
    /// Stands in for a session until the server hands one out.
    spare: Option<(String, Instant)>,
    key_requested: Option<Instant>,
    /// The signer failed: nothing brings signing back in this process.
    broken: bool,
    /// Since when it is as it is.
    since: SystemTime,
    /// When the first key was refused.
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

    /// Asking for a key has failed.
    pub fn no_key(&mut self) {
        if self.key.is_none() {
            self.keyless.get_or_insert_with(SystemTime::now);
        }
    }

    /// `None` when there is nothing to sign with, whatever the state of health.
    pub fn keys(&mut self, now: Instant) -> Option<Keys> {
        let blob = self.key.clone().filter(|_| !self.broken)?;
        let session = self.session.clone();
        let spare = match &session {
            Some(_) => None,
            None => Some(self.spare(now)?),
        };
        Some(Keys {
            blob,
            session,
            spare,
        })
    }

    /// One key serves every request without a session for a minute, however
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

    /// Whether fresh key material may be asked for now. Counts the attempt.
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
        // Without a key the state is `Local` only for want of one.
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

    /// Takes in the status header of an answer to a signed request.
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
        // The first two are forgotten by the time the next ones come.
        for seconds in [0, 1, 61, 62] {
            let verdict = gate.judge(Some(20_000), after(start, seconds));
            assert_eq!(verdict, Verdict::default());
            assert_eq!(gate.health(), Health::Normal);
        }
        let verdict = gate.judge(Some(20_002), after(start, 63));
        assert!(verdict.refresh_key && verdict.start_probing && !verdict.accepted);
        assert_eq!(gate.health(), Health::Auto);

        // Already stopped: no second probe.
        assert!(!gate.judge(Some(22_230), after(start, 64)).start_probing);

        gate.judge(Some(200), after(start, 65));
        assert_eq!(gate.health(), Health::Normal);
        // The count starts over.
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
        assert_eq!(gate.health(), Health::Auto);
        let verdict = gate.judge(Some(10_000), now);
        assert!(verdict.accepted && verdict.refresh_key);
        assert_eq!(gate.health(), Health::Normal);
    }

    #[test]
    fn unknown_and_missing_statuses_change_nothing() {
        let now = Instant::now();
        let mut gate = gate();
        assert!(gate.judge(None, now).accepted);
        assert_eq!(gate.judge(Some(12_345), now), Verdict::default());
        assert_eq!(gate.health(), Health::Normal);
    }

    #[test]
    fn a_broken_signer_stays_broken() {
        let now = Instant::now();
        let mut gate = gate();
        gate.give_up();
        // Answers to requests signed earlier still come in.
        gate.judge(Some(22_230), now);
        gate.judge(Some(200), now);
        gate.set_key("new".into());
        assert_eq!(gate.health(), Health::Local);
        assert!(gate.keys(now).is_none());
        assert!(!gate.may_request_key(now));
    }

    #[test]
    fn the_first_key_starts_signing() {
        let now = Instant::now();
        let mut gate = Gate::new(None);
        assert_eq!(gate.health().reason(), "EncryptFailed");
        assert!(gate.keys(now).is_none());
        gate.set_key("key".into());
        assert_eq!(gate.health(), Health::Normal);
        assert!(gate.keys(now).is_some());
    }

    #[test]
    fn a_new_key_does_not_end_a_degradation() {
        let mut gate = gate();
        gate.judge(Some(22_230), Instant::now());
        gate.set_key("new".into());
        assert_eq!(gate.health(), Health::Auto);
    }

    #[test]
    fn the_spare_key_lasts_a_minute_and_yields_to_a_session() {
        let start = Instant::now();
        let mut gate = gate();
        let mut spare = |seconds| {
            gate.keys(after(start, seconds))
                .and_then(|keys| keys.spare)
                .expect("no session yet")
        };
        let first = spare(0);
        assert_eq!(first, spare(59));
        // Using it does not make it last longer.
        let second = spare(60);
        assert_ne!(first, second);
        assert_eq!(second, spare(61));

        gate.set_session("", "id");
        assert!(gate.keys(start).expect("a key").session.is_none());
        gate.set_session("k", "id");
        let keys = gate.keys(start).expect("a key");
        assert!(keys.session.is_some() && keys.spare.is_none());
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
