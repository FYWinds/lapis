//! The connection to the made-up service: the proxy and the request signing.

use std::{
    future, io,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, SystemTime},
};

use lapis_api::{Connection, Proxy, SignerConfig, SignerKind, SigningStatus, SigningTrouble, Ways};
use lapis_disk::{Signal, Watch};
use lapis_model::{Answer, Error, ErrorKind};

use super::backend::{FakeBackend, Scene, take};

/// Duration of an attempt to connect to the signing server.
const TAKES: Duration = Duration::from_millis(900);

/// How the signing server answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Signer {
    #[default]
    Answers,
    Silent,
    /// It rejects the token.
    Refuses,
}

impl Signer {
    /// Each value with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 3] = [
        (Self::Answers, "answers", "连接成功"),
        (Self::Silent, "silent", "无法连接"),
        (Self::Refuses, "refuses", "令牌错误"),
    ];
}

/// The simulated signing service and the result of the last attempt.
#[derive(Default)]
pub struct Signing {
    state: Mutex<State>,
    changed: Signal,
}

#[derive(Default)]
struct State {
    signer: Signer,
    config: Option<SignerConfig>,
    status: Option<SigningStatus>,
    /// Counts the attempts, because only the result of the last one is valid.
    attempt: usize,
}

impl Signing {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn signer(&self) -> Signer {
        self.state().signer
    }

    /// Takes effect with the next attempt.
    pub fn set_signer(&self, signer: Signer) {
        self.state().signer = signer;
    }

    fn found(&self) -> SigningStatus {
        let state = self.state();
        let Some(config) = &state.config else {
            return SigningStatus::NotSetUp;
        };
        let trouble = match (&config.library, &config.server, state.signer) {
            (Some(_), ..) => return SigningStatus::Working(SignerKind::Library),
            (None, None, _) => return SigningStatus::NotSetUp,
            (None, Some(_), Signer::Answers) => {
                return SigningStatus::Working(SignerKind::Server);
            }
            (None, Some(_), Signer::Refuses) => SigningTrouble::WrongToken,
            (None, Some(_), Signer::Silent) => SigningTrouble::Unreachable,
        };
        SigningStatus::Degraded {
            trouble,
            since: SystemTime::now(),
            probing: false,
        }
    }

    fn connect(self: Arc<Self>) -> Answer<SigningStatus> {
        let attempt = {
            let mut state = self.state();
            state.attempt += 1;
            state.status = Some(SigningStatus::Connecting);
            state.attempt
        };
        self.changed.notify();
        let (tell, told) = async_channel::bounded(1);
        // The attempt continues even if the caller drops the answer.
        thread::spawn(move || {
            let found = self.found();
            if found != SigningStatus::NotSetUp {
                take(TAKES);
            }
            let mut state = self.state();
            if state.attempt == attempt {
                state.status = Some(found);
            }
            drop(state);
            self.changed.notify();
            let _ = tell.try_send(found);
        });
        Box::pin(async move {
            let lost = |_| Error::new(ErrorKind::Protocol, "the attempt was aborted");
            told.recv().await.map_err(lost)
        })
    }
}

impl Connection for FakeBackend {
    fn set_proxy(&self, _: Proxy) -> io::Result<()> {
        Ok(())
    }

    fn set_ways(&self, _: Ways) {}

    fn try_proxy(&self, _: Proxy) -> Answer<()> {
        self.trials().try_proxy()
    }

    fn set_random_device(&self, _: bool) -> Answer<()> {
        let taken = self.trials().take_device();
        if taken.is_ok() && self.me().is_some() {
            self.set_scene(Scene::SignedOut);
        }
        Box::pin(future::ready(taken))
    }

    fn signing(&self) -> SigningStatus {
        let status = self.signer().state().status;
        status.unwrap_or(SigningStatus::NotSetUp)
    }

    fn watch_signing(&self) -> Watch {
        self.signer().changed.watch()
    }

    fn retry_signing(&self) -> Answer<SigningStatus> {
        self.signer().connect()
    }

    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus> {
        let signing = self.signer();
        signing.state().config = Some(signer);
        signing.connect()
    }
}
