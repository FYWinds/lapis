//! Request signing: finding a signing service, requesting keys for it, stopping
//! when it fails, and the status shown to the user.

use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use lapis_disk::{Signal, Watch};
use lapis_model::{Error, ErrorKind, Result};
use lapis_signer_api::{KeyRequestIn, KeyRequestType, OpenKeyResponseIn, SealRequestIn};
use reqwest::header::HeaderMap;
use serde::Deserialize;
use tokio::sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard};

use crate::{
    client::{Client, Engine},
    gate::{Gate, Health},
    params::{Extras, Params},
    signer::{Signer, SignerConfig},
    store::SavedKey,
    transport::{Request, Route},
    version::Version,
};

/// Label for key requests. The signing service determines the actual endpoint.
const KEY_REQUEST: &str = "key request";

const PROBE_FIRST: Duration = Duration::from_secs(300);
const PROBE_LAST: Duration = Duration::from_secs(1200);

/// Everything also works without signing: the service expects unsigned requests
/// from clients that have a problem with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SigningStatus {
    /// Neither a library nor a server is configured.
    NotSetUp,
    /// Searching for the signing service, or waiting for the first key.
    /// Requests are sent unsigned until then.
    Connecting,
    Working(SignerKind),
    /// Requests are sent unsigned.
    Degraded {
        trouble: SigningTrouble,
        since: SystemTime,
        /// Whether a signed request is tried every few minutes. Signing resumes
        /// automatically once one is accepted. If `false`, it only resumes
        /// after [`retry_signing`](crate::Api::retry_signing).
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
    /// The server does not respond.
    Unreachable,
    /// The server rejects the token.
    WrongToken,
    /// The configured service cannot be used: the file is not a signing
    /// library, the address is invalid or not encrypted, or the service is
    /// incompatible.
    Unsuitable,
    /// Signing worked at first and then failed.
    Failed,
    /// The music service has not issued a key to sign with.
    NoKey,
    /// The music service has asked all clients to stop signing.
    Paused,
    /// The music service has rejected several signed requests.
    TurnedDown,
}

/// Notifies watchers when the signing status changes.
#[derive(Default)]
pub struct Board {
    signal: Signal,
    told: Mutex<Option<SigningStatus>>,
    /// Held while searching for a signing service.
    turn: AsyncMutex<()>,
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

/// Settings and state of the search for a signing service.
pub struct Search {
    config: SignerConfig,
    /// Whether there is a library or server to connect to. Cached, because
    /// checking requires disk access and the UI asks for the status.
    is_set: bool,
    is_under_way: bool,
}

impl Search {
    pub fn new(config: SignerConfig, data_dir: &Path) -> Self {
        Self {
            is_set: config.is_set(data_dir),
            config,
            is_under_way: false,
        }
    }
}

/// Marks the search as in progress until dropped, which also covers a caller
/// that is canceled halfway.
struct Searching<'a> {
    client: &'a Client,
    _turn: AsyncMutexGuard<'a, ()>,
}

impl<'a> Searching<'a> {
    fn begin(client: &'a Client, turn: AsyncMutexGuard<'a, ()>) -> Self {
        client.state().search.is_under_way = true;
        client.tell_signing();
        Self {
            client,
            _turn: turn,
        }
    }
}

impl Drop for Searching<'_> {
    fn drop(&mut self) {
        self.client.state().search.is_under_way = false;
        self.client.tell_signing();
    }
}

/// A connected signing service.
pub struct Signing {
    signer: Signer,
    /// The settings it was found with.
    config: SignerConfig,
    gate: Mutex<Gate>,
}

impl Signing {
    pub fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Deserialize)]
struct KeyReply {
    data: serde_json::Value,
}

impl Client {
    pub fn signing_status(&self) -> SigningStatus {
        let engine = {
            let state = self.state();
            match &state.engine {
                Some(engine) if !state.search.is_under_way => engine.clone(),
                _ if state.search.is_set => return SigningStatus::Connecting,
                _ => return SigningStatus::NotSetUp,
            }
        };
        match &engine.signing {
            Ok(Some(signing)) => signing.gate().status(signing.signer.kind()),
            Ok(None) => SigningStatus::NotSetUp,
            Err((trouble, since)) => SigningStatus::Degraded {
                trouble: *trouble,
                since: *since,
                probing: false,
            },
        }
    }

    /// Must be called without holding any lock, after anything that may have
    /// changed the status.
    pub fn tell_signing(&self) {
        self.board.tell(self.signing_status());
    }

    /// Drops the saved key if the settings change, because it belongs to the
    /// old service.
    pub fn set_signer(&self, config: SignerConfig) {
        let search = Search::new(config, &self.data_dir);
        let mut state = self.state();
        if state.search.config != search.config {
            state.search.config = search.config;
            state.saved.key = None;
        }
        state.search.is_set = search.is_set;
    }

    /// Returns the engine for requests. The first caller connects to the
    /// signing service and the others wait, so that all of them see the same
    /// version.
    pub async fn start(self: &Arc<Self>) -> Arc<Engine> {
        if let Some(engine) = &self.state().engine {
            return engine.clone();
        }
        let turn = self.board.turn.lock().await;
        if let Some(engine) = &self.state().engine {
            return engine.clone();
        }
        let engine = self.connect(turn).await;
        if self.state().account().is_some() {
            self.keep_signed_in(Duration::ZERO);
        }
        engine
    }

    /// Searches for the signing service again. Requests keep using the current
    /// engine until the search is finished.
    pub async fn reconnect(self: Arc<Self>) {
        let turn = self.board.turn.lock().await;
        self.connect(turn).await;
    }

    async fn connect(self: &Arc<Self>, turn: AsyncMutexGuard<'_, ()>) -> Arc<Engine> {
        let _searching = Searching::begin(self, turn);
        loop {
            let (config, device) = {
                let state = self.state();
                (state.search.config.clone(), state.device.clone())
            };
            let connected = Signer::connect(&config, &self.data_dir, self.tuning.signer).await;

            let (engine, news) = {
                let mut state = self.state();
                if state.search.config != config || !Arc::ptr_eq(&state.device, &device) {
                    // The settings or the device changed in the meantime.
                    // Retry.
                    continue;
                }
                let before = state.saved.version.clone();
                let kept = || before.clone().unwrap_or_else(Version::builtin);
                let (version, signing) = match connected {
                    Ok(Some((signer, describe))) => {
                        let version = Version::from(describe);
                        let saved = &mut state.saved;
                        saved.key.take_if(|key| key.appver != version.appver);
                        saved.version = Some(version.clone());
                        let key = saved.key.as_ref().map(|key| key.blob.as_str().into());
                        let signing = Signing {
                            signer,
                            config,
                            gate: Mutex::new(Gate::new(key)),
                        };
                        (version, Ok(Some(signing)))
                    }
                    Ok(None) => (kept(), Ok(None)),
                    Err(trouble) => (kept(), Err((trouble, SystemTime::now()))),
                };
                let engine = Arc::new(Engine {
                    device,
                    version,
                    signing,
                });
                state.engine = Some(engine.clone());
                (engine, state.saved.version != before)
            };
            if news {
                // This only speeds up the next start; `save` logs failures.
                let _ = self.save();
            }
            if engine.signing().is_some() {
                self.renew_key(&engine, KeyRequestType::Active);
            }
            return engine;
        }
    }

    /// Requests key material in the background. If that fails, an existing key
    /// stays in use; without one, requests stay unsigned.
    fn renew_key(self: &Arc<Self>, engine: &Arc<Engine>, kind: KeyRequestType) {
        let (client, engine) = (self.clone(), engine.clone());
        tokio::spawn(async move {
            if let Err(error) = client.request_key(&engine, kind).await {
                log::warn!("could not get new key material: {error}");
                if let Some(signing) = engine.signing() {
                    signing.gate().no_key();
                }
            }
            client.tell_signing();
        });
    }

    async fn request_key(
        self: &Arc<Self>,
        engine: &Arc<Engine>,
        kind: KeyRequestType,
    ) -> Result<()> {
        let refused = |error| Error::new(ErrorKind::Server, format!("signing service: {error}"));
        let Some(signing) = engine.signing() else {
            return Ok(());
        };
        let key_blob = {
            let mut gate = signing.gate();
            if !gate.may_request_key(self.tuning.clock.now()) {
                return Ok(());
            }
            gate.key().map(str::to_owned)
        };
        let uid = self
            .state()
            .account()
            .map(|account| account.user.id.to_string())
            .unwrap_or_default();
        let input = KeyRequestIn {
            appver: engine.version.appver.clone(),
            key_blob,
            request_type: kind,
            device_id: engine.device.identity.device_id.clone(),
            uid,
        };
        let wanted = signing.signer.key_request(&input).await.map_err(refused)?;

        let params = wanted
            .params
            .into_iter()
            .fold(Params::default(), |params, (name, value)| {
                params.with(name, value)
            });
        let mut request = Request::to(wanted.path.into(), KEY_REQUEST, params)
            .with_check_token(wanted.check_token);
        if kind == KeyRequestType::Active {
            // Part of the startup, before anything is signed.
            request = request.routed(Route::Unsigned);
        }
        let reply = self.send(engine, &request).await?.accept()?;
        let data = reply.read::<KeyReply>()?.data;
        let opened = signing
            .signer
            .open_key_response(&OpenKeyResponseIn {
                ctx: wanted.ctx,
                data,
            })
            .await
            .map_err(refused)?;

        let key = opened.key_blob.as_str().into();
        let is_kept = {
            let mut state = self.state();
            // The search for another signing service may have started already,
            // and that service must start without this key.
            let is_kept = state.is_current(engine) && state.search.config == signing.config;
            if is_kept {
                state.saved.key = Some(SavedKey {
                    appver: engine.version.appver.clone(),
                    blob: opened.key_blob,
                });
            }
            is_kept
        };
        if is_kept {
            // This only speeds up the next start; `save` logs failures.
            let _ = self.save();
        }
        signing.gate().set_key(key);
        Ok(())
    }

    /// Returns the body of a signed request, or `None` if the request has to be
    /// sent unsigned.
    pub async fn seal(
        &self,
        engine: &Engine,
        params: &Params,
        extras: Extras<'_>,
        route: Route,
    ) -> Option<String> {
        let signing = engine.signing()?;
        let (blob, key) = {
            let mut gate = signing.gate();
            let wanted = match route {
                Route::ByHealth => gate.health() == Health::Normal,
                Route::Unsigned => false,
                Route::Signed => true,
            };
            wanted
                .then(|| gate.keys(self.tuning.clock.now()))
                .flatten()?
        };
        let input = SealRequestIn {
            query: params.query(extras),
            key_blob: blob.to_string(),
            key,
        };
        match signing.signer.seal(&input).await {
            Ok(body) => Some(body),
            Err(error) => {
                log::warn!("the signing service failed, continuing without it: {error}");
                self.stop_signing(engine, signing);
                None
            }
        }
    }

    /// Stops signing after the signing service has failed for good. Also drops
    /// its key: if the key was the cause, the next run would fail the same way.
    fn stop_signing(&self, engine: &Engine, signing: &Signing) {
        signing.gate().give_up();
        let had_key = {
            let mut state = self.state();
            state.is_current(engine) && state.saved.key.take().is_some()
        };
        if had_key {
            // `save` logs failures.
            let _ = self.save();
        }
        self.tell_signing();
    }

    /// Processes the signing headers in the answer to a signed request. Returns
    /// whether the request was accepted.
    pub fn judge(self: &Arc<Self>, engine: &Arc<Engine>, headers: &HeaderMap) -> bool {
        let Some(signing) = engine.signing() else {
            return true;
        };
        let text = |name| headers.get(name).and_then(|value| value.to_str().ok());
        let status = text("x-ud-sts").and_then(|status| status.trim().parse().ok());
        let verdict = {
            let mut gate = signing.gate();
            if let (Some(key), Some(id)) = (text("x-encr-sskey"), text("x-encr-ssid")) {
                gate.set_session(key, id);
            }
            gate.judge(status, self.tuning.clock.now())
        };
        if !verdict.accepted {
            log::warn!("a signed request was rejected: status {status:?}");
        }
        if verdict.refresh_key {
            self.renew_key(engine, KeyRequestType::Passive);
        }
        if verdict.start_probing {
            self.probe(engine);
        }
        self.tell_signing();
        verdict.accepted
    }

    /// Tries a signed request periodically until signing works again.
    fn probe(self: &Arc<Self>, engine: &Arc<Engine>) {
        let (client, engine) = (self.clone(), engine.clone());
        tokio::spawn(async move {
            let degraded = || {
                let signing = engine.signing();
                client.is_current(&engine)
                    && signing.is_some_and(|signing| signing.gate().health() == Health::Auto)
            };
            let mut interval = PROBE_FIRST;
            loop {
                client.tuning.clock.sleep(interval).await;
                if !degraded() {
                    return;
                }
                let params = Params::default().with("deviceId", &*engine.device.identity.device_id);
                let request = Request::new("/api/sniff/health", params).routed(Route::Signed);
                // The response headers restore the state; the body is
                // irrelevant.
                if client.round_trip(&engine, &request, None).await.is_err() {
                    interval = (interval * 2).min(PROBE_LAST);
                }
                if !degraded() {
                    return;
                }
            }
        });
    }
}
