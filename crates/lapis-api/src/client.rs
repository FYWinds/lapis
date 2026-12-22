//! What all requests share: who is signed in, what requests are made up with, and
//! what happens when the service no longer accepts who is signed in.

use std::{
    io,
    path::PathBuf,
    ptr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use lapis_device::Identity;
use lapis_model::{Account, Error, ErrorKind, Membership, Result, SessionEnd, SessionEndCause};
use serde::{Deserialize, de::DeserializeOwned};
use tokio::{
    sync::Mutex as AsyncMutex,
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
    known::{Catalogue, Known},
    params::Params,
    playback::Reports,
    refusal,
    signer::Patience,
    signing::{Board, Search, Signing, SigningTrouble},
    store::{self, Saved, Store},
    transport::{Device, Reply, Request, Transport},
    version::Version,
};

pub const REFRESH_INTERVAL: Duration = Duration::from_secs(20 * 60 * 60);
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
    /// Takes a while.
    pub machine: fn() -> Identity,
    pub connect_timeout: Duration,
    /// Without a single byte; an answer may take longer as a whole.
    pub read_timeout: Duration,
    pub signer: Patience,
    /// For finding out which kind of member the account is. Nobody should wait
    /// for long to be signed in because of this.
    pub membership_limit: Duration,
    /// How long the first section of the home page asked for waits for others. A
    /// page asks for all of its sections at once.
    pub gathering: Duration,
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
    /// For one attempt to connect to it, until a request can go out.
    pub logs_connect: Duration,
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
            machine: Identity::from_machine,
            connect_timeout: Duration::from_secs(10),
            read_timeout: Duration::from_secs(15),
            signer: Patience {
                describe: Duration::from_secs(3),
                call: Duration::from_millis(1500),
            },
            membership_limit: Duration::from_secs(5),
            gathering: Duration::from_millis(20),
            poll_interval: Duration::from_secs(1),
            refresh_delay: Duration::from_secs(3),
            silence: Duration::from_secs(10),
            host_pause: Duration::from_millis(500),
            logs: "https://clientlog3.music.163.com".to_owned(),
            logs_connect: Duration::from_secs(5),
            report_pause: Duration::from_secs(10),
            #[cfg(test)]
            files: None,
        }
    }
}

pub struct Client {
    pub transport: Transport,
    pub tuning: Tuning,
    pub ending: Ending,
    pub reports: Reports,
    pub home: Waiting,
    pub uploads: Unfinished,
    pub board: Board,
    pub data_dir: PathBuf,
    upkeep: Upkeep,
    pub store: Store,
    state: Mutex<State>,
    /// Held while the sign-in is checked or refreshed: the answer to one would
    /// be about a token the other has just replaced.
    watch: AsyncMutex<Watch>,
    /// Held while the account's playlists are asked for: many things want to know
    /// them first.
    pub listing: AsyncMutex<()>,
    /// Held while the service is asked about a login code.
    pub login: Arc<AsyncMutex<()>>,
}

/// The time from one sign-in or sign-out to the next. Answers to questions asked
/// in another one must not leave anything behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Epoch(u64);

pub struct State {
    /// Everything here is for this one.
    pub device: Arc<Device>,
    pub search: Search,
    /// Missing until the first request.
    pub engine: Option<Arc<Engine>>,
    pub saved: Saved,
    epoch: Epoch,
    pub attempt: Option<Attempt>,
    known: Known,
    pub catalogue: Catalogue,
    refresher: Option<AbortHandle>,
}

impl State {
    pub fn account(&self) -> Option<&Account> {
        self.saved
            .account
            .as_ref()
            .filter(|_| self.saved.cookies.has(USER, cookies::now()))
    }

    pub fn epoch(&self) -> Epoch {
        self.epoch
    }

    pub fn known(&self) -> &Known {
        &self.known
    }

    /// For what an answer to a question asked in `epoch` teaches. `None` when
    /// that is over.
    pub fn known_in(&mut self, epoch: Epoch) -> Option<&mut Known> {
        (self.epoch == epoch).then_some(&mut self.known)
    }

    /// What the service knows the sign-in by, for when it is over here.
    pub fn session(&self) -> Option<(Arc<Engine>, Jar)> {
        self.token()?;
        Some((self.engine.clone()?, self.saved.cookies.clone()))
    }

    /// Forgets the account and everything that has to do with it.
    pub fn end_sign_in(&mut self) {
        self.saved.account = None;
        self.saved.cookies.end_sign_in();
        self.attempt = None;
        self.known = Known::default();
        self.epoch.0 += 1;
        if let Some(refresher) = self.refresher.take() {
            refresher.abort();
        }
    }

    pub fn is_current(&self, engine: &Engine) -> bool {
        let current = self.engine.as_deref();
        current.is_some_and(|current| ptr::eq(current, engine))
    }

    fn token(&self) -> Option<&str> {
        self.saved.cookies.value(USER, cookies::now())
    }

    pub fn is_member(&self) -> bool {
        self.account()
            .is_some_and(|account| account.membership != Membership::None)
    }
}

/// How requests are made up. Settled before the first one, and again when the
/// user wants another sign service or device.
pub struct Engine {
    pub device: Arc<Device>,
    pub version: Version,
    /// `None` when no sign service was set up; else why and when none was found.
    pub signing: Result<Option<Signing>, (SigningTrouble, SystemTime)>,
}

impl Engine {
    pub fn signing(&self) -> Option<&Signing> {
        self.signing.as_ref().ok()?.as_ref()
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

/// Signs the device in without an account.
fn registration(device: &Device) -> Request {
    let name = crypto::visitor_name(&device.identity.device_id);
    Request::new(
        "/api/register/anonimous",
        Params::default().with("username", name),
    )
}

impl Client {
    pub fn new(config: Config, tuning: Tuning) -> io::Result<Self> {
        let store = Store::new(&config.data_dir);
        let transport = Transport::new(config.proxy, &tuning)?;
        let identity = store::identity(&config.data_dir, config.random_device, tuning.machine)?;
        let mut state = State {
            device: Arc::new(Device::new(identity, &transport)),
            search: Search::new(config.signer, &config.data_dir),
            engine: None,
            saved: store.load()?,
            epoch: Epoch(0),
            attempt: None,
            known: Known::default(),
            catalogue: Catalogue::default(),
            refresher: None,
        };
        let ending = Ending::default();
        let device_id = &state.device.identity.device_id;
        if state.saved.device_id != *device_id {
            // Everything was handed out to another device.
            let signed_in = state.account().is_some();
            state.saved = Saved::of_device(device_id.clone(), state.saved.version.take());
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
            transport,
            reports: Reports::new(&config.data_dir),
            home: Waiting::default(),
            uploads: Unfinished::default(),
            tuning,
            ending,
            board: Board::default(),
            data_dir: config.data_dir,
            upkeep: config.upkeep,
            store,
            state: Mutex::new(state),
            watch: AsyncMutex::default(),
            listing: AsyncMutex::default(),
            login: Arc::default(),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The account, for what cannot be had without one, and since when.
    pub fn signed_in(&self) -> Result<(Account, Epoch)> {
        let state = self.state();
        let account = state.account().cloned();
        account
            .map(|account| (account, state.epoch))
            .ok_or_else(|| Error::new(ErrorKind::SignedOut, "nobody is signed in"))
    }

    pub fn save(&self) -> io::Result<()> {
        let result = block_in_place(|| self.store.save(|| self.state().saved.clone()));
        if let Err(error) = &result {
            log::error!("the session cannot be saved: {error}");
        }
        result
    }

    /// Whether new requests are made up with it.
    pub fn is_current(&self, engine: &Engine) -> bool {
        self.state().is_current(engine)
    }

    /// Goes on as another device, with nobody signed in. Fails when that cannot
    /// be written down; then nothing has changed.
    /// Makes the caller wait for the disk.
    pub fn set_random_device(self: &Arc<Self>, random: bool) -> io::Result<()> {
        let identity = store::identity(&self.data_dir, random, self.tuning.machine)?;
        let id = identity.device_id.clone();
        let version = {
            let state = self.state();
            if state.device.identity == identity {
                return Ok(());
            }
            state.saved.version.clone()
        };
        // Before anything else: a session on the disk that belongs to the
        // other device would come back with it.
        self.store
            .save(|| Saved::of_device(id.clone(), version.clone()))?;
        let session = {
            let mut state = self.state();
            let session = state.session();
            state.end_sign_in();
            state.saved = Saved::of_device(id, version);
            state.device = Arc::new(Device::new(identity, &self.transport));
            state.engine = None;
            session
        };
        self.say_goodbye(session);
        // Something under way may have written the old state in between;
        // `save` logs failures.
        let _ = self.save();
        self.tell_signing();
        Ok(())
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
        let (_, now) = self.signed_in()?;
        let epoch = request.epoch().unwrap_or(now);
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
        let reply = self.send(&engine, request).await?;
        if reply.code == refusal::SIGN_IN_OVER && self.upkeep.recover {
            // A task of its own: giving up on the answer must not stop it
            // halfway. The caller learns of the failure once it is settled
            // whether the sign-in is over.
            let _ = tokio::spawn(self.clone().refused(epoch, token)).await;
        }
        Ok(reply)
    }

    /// Everything that has to be in place before a request.
    pub async fn prepare(self: &Arc<Self>) -> Result<Arc<Engine>> {
        let engine = self.start().await;
        if !self.is_known() {
            let mut turned_down = engine.device.visitor.lock().await;
            if !*turned_down && !self.is_known() {
                let request = registration(&engine.device);
                let reply = self.send(&engine, &request).await?;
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
    pub async fn visitor_jar(self: &Arc<Self>, engine: &Arc<Engine>) -> Result<Jar> {
        let mut jar = self.state().saved.cookies.clone();
        jar.end_sign_in();
        let request = registration(&engine.device);
        let reply = self.exchange(engine, &request, Some(&jar)).await?;
        jar.absorb(reply.set_cookies.iter().map(String::as_str), cookies::now());
        self.is_registered(reply)?;
        Ok(jar)
    }

    /// Sends with the cookies kept here, and keeps those that come back.
    pub async fn send(self: &Arc<Self>, engine: &Arc<Engine>, request: &Request) -> Result<Reply> {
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
    async fn refused(self: Arc<Self>, epoch: Epoch, token: Option<String>) {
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

    async fn check_sign_in(self: &Arc<Self>, watch: &mut Watch, epoch: Epoch) {
        if watch
            .valid_until
            .is_some_and(|until| Instant::now() < until)
        {
            return;
        }
        let request = Request::new("/api/middle/account/token/refresh", Params::default());
        let Ok(reply) = self.send(&self.start().await, &request).await else {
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
            state.epoch.0 += 1;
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
        let reply = self.send(&self.start().await, &request).await?;
        reply.accept().map(drop)
    }
}
