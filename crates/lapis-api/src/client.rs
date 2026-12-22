//! What all requests share: who is signed in, how requests are signed, and what
//! happens when the service no longer accepts either.

use std::{
    io,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use lapis_device::Identity;
use lapis_model::{Account, Error, ErrorKind, Membership, Result, SessionEnd, SessionEndCause};
use lapis_signer_api::{KeyRequestIn, KeyRequestOut, KeyRequestType, Op, OpenKeyResponseIn};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    sync::{Mutex as AsyncMutex, OnceCell},
    task::{AbortHandle, block_in_place},
    time::sleep,
};

use crate::{
    Config, Upkeep,
    accounts::Attempt,
    cloud::Unfinished,
    cookies::{self, Jar, USER, VISITOR},
    crypto,
    discovery::Waiting,
    ending::Ending,
    gate::Gate,
    known::Known,
    params::Params,
    playback::Reports,
    refusal,
    signer::{Signer, SignerConfig},
    store::{Saved, SavedKey, Store},
    transport::{Reply, Request, Route, Transport},
    version::Version,
};

pub const REFRESH_INTERVAL: Duration = Duration::from_secs(20 * 60 * 60);
/// The sign service names the endpoint itself.
const KEY_REQUEST: &str = "key request";

const REFRESH_RETRY: Duration = Duration::from_secs(60 * 60);

/// Failed checks in a row that end a sign-in.
const CHECK_LIMIT: u32 = 3;
/// How long a sign-in counts as valid after the service said so.
const CHECK_VALID: Duration = Duration::from_secs(5);

/// Visitor sign-ins the service turned down shortly after each other, before
/// this process stops asking for new ones.
const VISITOR_LIMIT: u32 = 4;
const VISITOR_WINDOW: Duration = Duration::from_secs(60);

/// Times and places that only tests change.
pub struct Tuning {
    pub base: String,
    pub proxy: bool,
    pub connect_timeout: Duration,
    /// Without a single byte; an answer may take longer as a whole.
    pub read_timeout: Duration,
    /// Between two questions about a login code.
    pub poll_interval: Duration,
    /// Between coming to the time of a token refresh and asking for it.
    pub refresh_delay: Duration,
    /// How long a transfer may bring nothing before it is given up.
    pub silence: Duration,
    /// The shortest pause before asking another host for the same file.
    pub host_pause: Duration,
    /// The host that collects what was played.
    pub logs: String,
    /// Between two rounds of sending that, until the host says otherwise.
    pub report_pause: Duration,
    /// Port on this machine that stands in for the hosts of the files,
    /// unencrypted.
    #[cfg(test)]
    pub files: Option<u16>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            base: "https://interfacepc.music.163.com".to_owned(),
            proxy: true,
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(15),
            poll_interval: Duration::from_secs(1),
            refresh_delay: Duration::from_secs(3),
            silence: Duration::from_secs(10),
            host_pause: Duration::from_millis(500),
            logs: "https://clientlog3.music.163.com".to_owned(),
            report_pause: Duration::from_secs(10),
            #[cfg(test)]
            files: None,
        }
    }
}

pub struct Client {
    pub identity: Identity,
    pub transport: Transport,
    pub tuning: Tuning,
    pub ending: Ending,
    pub reports: Reports,
    pub home: Waiting,
    pub uploads: Unfinished,
    signer: SignerConfig,
    data_dir: PathBuf,
    upkeep: Upkeep,
    store: Store,
    state: Mutex<State>,
    engine: OnceCell<Engine>,
    /// Held while a device registers; says whether that was turned down.
    visitor: AsyncMutex<bool>,
    /// Held while the sign-in is checked or refreshed: the answer to one would
    /// be about a token the other has just replaced.
    watch: AsyncMutex<Watch>,
    /// Held while the service is asked about a login code.
    pub login: Arc<AsyncMutex<()>>,
}

#[derive(Default)]
pub struct State {
    pub saved: Saved,
    /// Goes up whenever somebody signs in or out: answers to questions asked
    /// before that must not leave anything behind.
    pub epoch: u64,
    pub attempt: Option<Attempt>,
    pub known: Known,
    refresher: Option<AbortHandle>,
}

impl State {
    pub fn account(&self) -> Option<&Account> {
        self.saved
            .account
            .as_ref()
            .filter(|_| self.saved.cookies.has(USER, cookies::now()))
    }

    /// The account, for what cannot be had without one.
    pub fn signed_in(&self) -> Result<&Account> {
        self.account()
            .ok_or_else(|| Error::new(ErrorKind::SignedOut, "nobody is signed in"))
    }

    /// Forgets the account and everything that has to do with it.
    pub fn end_sign_in(&mut self) {
        self.saved.account = None;
        self.saved.cookies.end_sign_in();
        self.attempt = None;
        self.known = Known::default();
        self.epoch += 1;
        if let Some(refresher) = self.refresher.take() {
            refresher.abort();
        }
    }

    fn token(&self) -> Option<&str> {
        self.saved.cookies.value(USER, cookies::now())
    }

    pub fn is_member(&self) -> bool {
        self.account()
            .is_some_and(|account| account.membership != Membership::None)
    }
}

/// Settled once per process, before the first request.
pub struct Engine {
    pub version: Version,
    pub signing: Option<Signing>,
}

pub struct Signing {
    pub signer: Signer,
    gate: Mutex<Gate>,
}

impl Signing {
    pub fn gate(&self) -> MutexGuard<'_, Gate> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Deserialize)]
struct SignInCheck {
    data: Option<SignInVerdict>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignInVerdict {
    action: Option<i64>,
    title: Option<Arc<str>>,
    message: Option<Arc<str>>,
    /// One: the queue is to be emptied as well.
    follow_action: Option<i64>,
}

#[derive(Deserialize)]
struct KeyReply {
    data: serde_json::Value,
}

/// For what an answer is worth having without.
pub fn aside<T>(answer: Result<T>) -> Option<T> {
    answer
        .inspect_err(|error| log::warn!("going on without: {error}"))
        .ok()
}

/// How often the service said that a sign-in is over.
#[derive(Default)]
struct Watch {
    failures: u32,
    valid_until: Option<Instant>,
    visitor_refused: Option<Instant>,
    visitor_streak: u32,
}

impl Client {
    pub fn new(config: Config, tuning: Tuning) -> io::Result<Self> {
        let store = Store::new(&config.data_dir);
        let mut state = State {
            saved: store.load()?,
            ..State::default()
        };
        let ending = Ending::default();
        if state.saved.device_id != config.identity.device_id {
            // Everything was handed out to another device.
            let signed_in = state.account().is_some();
            state.saved = Saved {
                device_id: config.identity.device_id.clone(),
                version: state.saved.version.take(),
                ..Saved::default()
            };
            store.save(|| state.saved.clone())?;
            if signed_in {
                log::warn!("signed out: the session belongs to another device");
                ending.announce(SessionEnd {
                    cause: SessionEndCause::OtherDevice,
                    ..SessionEnd::default()
                });
            }
        }
        Ok(Self {
            transport: Transport::new(&config.identity, &tuning)?,
            reports: Reports::new(&config.data_dir, &tuning)?,
            home: Waiting::default(),
            uploads: Unfinished::default(),
            identity: config.identity,
            tuning,
            ending,
            signer: config.signer,
            data_dir: config.data_dir,
            upkeep: config.upkeep,
            store,
            state: Mutex::new(state),
            engine: OnceCell::new(),
            visitor: AsyncMutex::new(false),
            watch: AsyncMutex::default(),
            login: Arc::default(),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn save(&self) -> io::Result<()> {
        let result = block_in_place(|| self.store.save(|| self.state().saved.clone()));
        if let Err(error) = &result {
            log::error!("the session cannot be saved: {error}");
        }
        result
    }

    /// The first caller finds the sign service; the others wait for it, so that
    /// one process never shows two versions.
    pub async fn start(self: &Arc<Self>) -> &Engine {
        self.engine.get_or_init(|| self.build_engine()).await
    }

    async fn build_engine(self: &Arc<Self>) -> Engine {
        let connected = Signer::connect(&self.signer, &self.data_dir).await;
        let engine = match connected {
            Some((signer, describe)) => {
                let version = Version::from(describe);
                let (key, news) = {
                    let saved = &mut self.state().saved;
                    saved.key.take_if(|key| key.appver != version.appver);
                    let news = saved.version.as_ref() != Some(&version);
                    saved.version = Some(version.clone());
                    (saved.key.as_ref().map(|key| key.blob.as_str().into()), news)
                };
                if news {
                    // Only a head start for the next run; `save` logs failures.
                    let _ = self.save();
                }
                Engine {
                    version,
                    signing: Some(Signing {
                        signer,
                        gate: Mutex::new(Gate::new(key)),
                    }),
                }
            }
            None => Engine {
                version: self
                    .state()
                    .saved
                    .version
                    .clone()
                    .unwrap_or_else(Version::builtin),
                signing: None,
            },
        };

        if engine.signing.is_some() {
            self.renew_key(KeyRequestType::Active);
        }
        if self.state().account().is_some() {
            self.keep_signed_in(Duration::ZERO);
        }
        engine
    }

    /// Asks for something, as whoever is signed in, and reads the answer. This
    /// is what nearly every method wants.
    pub async fn ask<T: DeserializeOwned>(self: &Arc<Self>, request: &Request) -> Result<T> {
        self.call(request).await?.accept()?.read()
    }

    /// Asks for a change. `known` are the codes that mean something particular
    /// at this endpoint; the others are sorted the way the model wants it.
    ///
    /// Sent once only, unless it surely never arrived: some changes must not
    /// happen twice.
    pub async fn change(
        self: &Arc<Self>,
        request: Request,
        known: &[(i64, ErrorKind)],
    ) -> Result<Reply> {
        let epoch = {
            let state = self.state();
            state.signed_in()?;
            request.epoch().unwrap_or(state.epoch)
        };
        let request = request.once().during(epoch);
        self.call(&request).await?.accept_change(known)
    }

    /// Sends something as whoever is signed in. The answer can be a refusal.
    pub async fn call(self: &Arc<Self>, request: &Request) -> Result<Reply> {
        let engine = self.prepare().await?;
        let (epoch, token) = {
            let state = self.state();
            (state.epoch, state.token().map(str::to_owned))
        };
        let reply = self.send(engine, request).await?;
        if reply.code == refusal::SIGN_IN_OVER && self.upkeep.recover {
            // A task of its own: giving up on the answer must not stop it
            // halfway. The caller learns of the failure once it is settled
            // whether the sign-in is over.
            let _ = tokio::spawn(self.clone().refused(epoch, token)).await;
        }
        Ok(reply)
    }

    /// Everything that has to be in place before a request.
    pub async fn prepare(self: &Arc<Self>) -> Result<&Engine> {
        let engine = self.start().await;
        if !self.is_known() {
            let mut turned_down = self.visitor.lock().await;
            if !*turned_down && !self.is_known() {
                let request = self.registration();
                let reply = self.send(engine, &request).await?;
                *turned_down = !self.is_registered(reply)?;
            }
        }
        Ok(engine)
    }

    fn is_known(&self) -> bool {
        let state = self.state();
        let now = cookies::now();
        let cookies = &state.saved.cookies;
        cookies.has(USER, now) || cookies.has(VISITOR, now)
    }

    /// Signs the device in without an account.
    fn registration(&self) -> Request {
        let name = crypto::visitor_name(&self.identity.device_id);
        Request::new(
            "/api/register/anonimous",
            Params::default().with("username", name),
        )
    }

    /// `false` when the device is turned down; much of the service answers all
    /// the same.
    fn is_registered(&self, reply: Reply) -> Result<bool> {
        match reply.accept() {
            Ok(_) => Ok(true),
            Err(error) if self.upkeep.recover => {
                log::warn!("going on without registering the device: {error}");
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// What a visitor on this device would send, while somebody is signed in.
    pub async fn visitor_jar(self: &Arc<Self>, engine: &Engine) -> Result<Jar> {
        let mut jar = self.state().saved.cookies.clone();
        jar.end_sign_in();
        let request = self.registration();
        let reply = self.exchange(engine, &request, Some(&jar)).await?;
        jar.absorb(reply.set_cookies.iter().map(String::as_str), cookies::now());
        self.is_registered(reply)?;
        Ok(jar)
    }

    /// Sends with the cookies kept here, and keeps those that come back.
    pub async fn send(self: &Arc<Self>, engine: &Engine, request: &Request) -> Result<Reply> {
        let epoch = self.state().epoch;
        let reply = self.exchange(engine, request, None).await?;
        let changed = {
            let mut state = self.state();
            state.epoch == epoch
                && state
                    .saved
                    .cookies
                    .absorb(reply.set_cookies.iter().map(String::as_str), cookies::now())
        };
        if changed {
            // The request itself worked; `save` logs failures.
            let _ = self.save();
        }
        Ok(reply)
    }

    /// The service said that the sign-in of a request is over. `token` is what
    /// proved it.
    async fn refused(self: Arc<Self>, epoch: u64, token: Option<String>) {
        let Ok(mut watch) = self.watch.try_lock() else {
            // Somebody is finding out already; their finding holds for this one.
            drop(self.watch.lock().await);
            return;
        };
        let (current, signed_in) = {
            let state = self.state();
            let current = state.epoch == epoch && state.token() == token.as_deref();
            (current, state.account().is_some())
        };
        if !current {
            return;
        }
        if signed_in {
            self.check_sign_in(&mut watch, epoch).await;
        } else {
            self.replace_visitor(&mut watch).await;
        }
    }

    async fn check_sign_in(self: &Arc<Self>, watch: &mut Watch, epoch: u64) {
        if watch
            .valid_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        let request = Request::new("/api/middle/account/token/refresh", Params::default());
        let Ok(reply) = self.send(self.start().await, &request).await else {
            return;
        };
        if self.state().epoch != epoch {
            // Somebody else is signed in by now.
            return;
        }
        let verdict = reply
            .read::<SignInCheck>()
            .ok()
            .and_then(|check| check.data)
            .unwrap_or_default();
        match verdict.action.filter(|_| reply.code == refusal::OK) {
            Some(action) => {
                watch.failures = 0;
                match action {
                    1 => watch.valid_until = Some(Instant::now() + CHECK_VALID),
                    2 => self.end_sign_in(SessionEndCause::Removed, verdict),
                    _ => {}
                }
            }
            None => {
                watch.failures += 1;
                if watch.failures == CHECK_LIMIT {
                    watch.failures = 0;
                    self.end_sign_in(SessionEndCause::Unknown, verdict);
                }
            }
        }
    }

    fn end_sign_in(&self, cause: SessionEndCause, verdict: SignInVerdict) {
        log::warn!("the service ended the session");
        // `forget` logs failures; the service has forgotten the session anyway.
        let _ = self.forget();
        self.ending.announce(SessionEnd {
            cause,
            title: verdict.title,
            message: verdict.message,
            clear_queue: verdict.follow_action == Some(1),
        });
    }

    async fn replace_visitor(self: &Arc<Self>, watch: &mut Watch) {
        if watch.visitor_streak >= VISITOR_LIMIT {
            return;
        }
        let soon = watch
            .visitor_refused
            .replace(Instant::now())
            .is_some_and(|last| last.elapsed() < VISITOR_WINDOW);
        watch.visitor_streak = if soon { watch.visitor_streak + 1 } else { 1 };
        if watch.visitor_streak >= VISITOR_LIMIT {
            return;
        }
        {
            let mut state = self.state();
            state.saved.cookies.remove(VISITOR);
            state.epoch += 1;
        }
        if let Err(error) = self.prepare().await {
            log::warn!("the device was not registered again: {error}");
        }
    }

    /// Ends the sign-in on this side.
    pub fn forget(&self) -> io::Result<()> {
        {
            let mut state = self.state();
            if state.saved.account.is_none() && state.token().is_none() {
                state.attempt = None;
                return Ok(());
            }
            state.end_sign_in();
        }
        self.save()
    }

    /// Exchanges the sign-in for a new one every now and then.
    pub fn keep_signed_in(self: &Arc<Self>, first: Duration) {
        if !self.upkeep.refresh {
            return;
        }
        let client = self.clone();
        let task = tokio::spawn(async move {
            let mut wait = first;
            loop {
                sleep(wait + client.tuning.refresh_delay).await;
                if client.state().account().is_none() {
                    return;
                }
                wait = match client.refresh_sign_in().await {
                    Ok(()) => REFRESH_INTERVAL,
                    Err(error) => {
                        log::error!("the sign-in was not refreshed: {error}");
                        REFRESH_RETRY
                    }
                };
            }
        });
        let old = self.state().refresher.replace(task.abort_handle());
        if let Some(old) = old {
            old.abort();
        }
    }

    async fn refresh_sign_in(self: &Arc<Self>) -> Result<()> {
        let _watch = self.watch.lock().await;
        // Once only: whether the old token is still good after an answer that
        // was lost, nobody knows.
        let request = Request::new("/api/login/token/refresh", Params::default()).once();
        let reply = self.send(self.start().await, &request).await?;
        reply.accept().map(drop)
    }

    /// Gets key material in the background. A failure leaves things as they
    /// are: with an old key it goes on being used, without one requests stay
    /// unsigned.
    pub fn renew_key(self: &Arc<Self>, kind: KeyRequestType) {
        let client = self.clone();
        tokio::spawn(async move {
            if let Err(error) = client.request_key(kind).await {
                log::warn!("no new key material: {error}");
            }
        });
    }

    async fn request_key(self: &Arc<Self>, kind: KeyRequestType) -> Result<()> {
        let refused = |error| Error::new(ErrorKind::Server, format!("sign service: {error}"));
        let engine = self.start().await;
        let Some(signing) = &engine.signing else {
            return Ok(());
        };
        let key_blob = {
            let mut gate = signing.gate();
            if !gate.may_request_key(Instant::now()) {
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
            key_blob,
            request_type: kind,
            device_id: self.identity.device_id.clone(),
            uid,
        };
        let wanted: KeyRequestOut = signing
            .signer
            .request(Op::KeyRequest, &input)
            .await
            .map_err(refused)?;

        let params = wanted
            .params
            .into_iter()
            .fold(Params::default(), |params, (name, value)| {
                params.with(name, value)
            });
        let mut request = Request::to(wanted.path.into(), KEY_REQUEST, params)
            .with_check_token(wanted.check_token);
        if kind == KeyRequestType::Active {
            // It belongs to the start, before anything is signed.
            request = request.routed(Route::Unsigned);
        }
        let reply = self.send(engine, &request).await?.accept()?;
        let data = reply.read::<KeyReply>()?.data;
        if data.get("code").and_then(serde_json::Value::as_i64) != Some(refusal::OK) {
            return Err(Error::new(ErrorKind::Server, "no key in the answer"));
        }
        let opened = signing
            .signer
            .open_key_response(&OpenKeyResponseIn {
                ctx: wanted.ctx,
                data,
            })
            .await
            .map_err(refused)?;

        let key = opened.key_blob.as_str().into();
        self.state().saved.key = Some(SavedKey {
            appver: engine.version.appver.clone(),
            blob: opened.key_blob,
        });
        // Only a head start for the next run; `save` logs failures.
        let _ = self.save();
        signing.gate().set_key(key);
        Ok(())
    }

    /// The sign service failed for good. Its key goes too: if that was the
    /// cause, the next run would fail the same way.
    pub fn stop_signing(&self, signing: &Signing) {
        signing.gate().give_up();
        self.state().saved.key = None;
        // `save` logs failures.
        let _ = self.save();
    }
}
