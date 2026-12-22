//! What becomes of signing, for the interface, and how it is set up while the
//! client runs.

use std::{
    sync::{Mutex, PoisonError},
    time::SystemTime,
};

use lapis_disk::{Signal, Watch};

use crate::{client::Client, signer::SignerConfig};

/// Everything works without signing, too: unsigned requests are what the
/// service expects of a client that has a problem with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningStatus {
    /// There is neither a library nor a server to do it.
    NotSetUp,
    /// Looking for who signs, or waiting for the first key. Requests go out
    /// unsigned until then.
    Connecting,
    Working(SignerKind),
    /// Requests go out unsigned.
    Degraded {
        trouble: SigningTrouble,
        since: SystemTime,
        /// A signed request is tried every few minutes, and signing goes on by
        /// itself once one is accepted. Otherwise it takes
        /// [`retry_signing`](crate::Api::retry_signing).
        probing: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignerKind {
    Library,
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningTrouble {
    /// The server does not answer.
    Unreachable,
    /// The server does not accept the token.
    WrongToken,
    /// What was set up cannot be used: a file that is no such library, an
    /// address that is none or not encrypted, a service of another kind.
    Unsuitable,
    /// It worked and then failed.
    Failed,
    /// The music service has given out no key to sign with.
    NoKey,
    /// The music service has asked every client to stop.
    Paused,
    /// The music service has turned down several signed requests.
    TurnedDown,
}

/// Tells who watches when the status is another one.
#[derive(Default)]
pub struct Board {
    signal: Signal,
    told: Mutex<Option<SigningStatus>>,
}

impl Board {
    pub fn watch(&self) -> Watch {
        self.signal.watch()
    }

    pub fn close(&self) {
        self.signal.close();
    }

    fn tell(&self, status: SigningStatus) {
        let old = {
            let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
            told.replace(status)
        };
        if old != Some(status) {
            self.signal.notify();
        }
    }
}

impl Client {
    pub fn signing_status(&self) -> SigningStatus {
        let is_connecting = self.connecting.try_lock().is_err();
        let engine = {
            let state = self.state();
            match &state.engine {
                Some(engine) if !is_connecting => engine.clone(),
                _ if state.signer.is_set(&self.data_dir) => return SigningStatus::Connecting,
                _ => return SigningStatus::NotSetUp,
            }
        };
        match &engine.signing {
            Ok(signing) => signing.gate().status(signing.signer.kind()),
            Err(None) => SigningStatus::NotSetUp,
            Err(Some((trouble, since))) => SigningStatus::Degraded {
                trouble: *trouble,
                since: *since,
                probing: false,
            },
        }
    }

    /// To be called without holding any lock, after everything that can have
    /// changed the status.
    pub fn tell_signing(&self) {
        self.board.tell(self.signing_status());
    }

    /// The key goes with the service it is for.
    pub fn set_signer(&self, config: SignerConfig) {
        let mut state = self.state();
        if state.signer != config {
            state.signer = config;
            state.saved.key = None;
        }
    }
}
