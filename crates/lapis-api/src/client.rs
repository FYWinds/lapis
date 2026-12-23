//! State shared by all requests: the session, the device and signing.

use std::{
    io,
    path::PathBuf,
    ptr,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};

use lapis_device::Identity;
use lapis_model::{Account, Error, ErrorKind, Membership, Result, SessionEnd, SessionEndCause};
use serde::de::DeserializeOwned;
use tokio::{
    sync::Mutex as AsyncMutex,
    task::{AbortHandle, block_in_place},
};

use crate::{
    Config, Upkeep,
    accounts::{Attempt, SignInWatch},
    clock::{Clock, RealTime},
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

/// Timing and addresses that only tests override.
pub struct Tuning {
    pub clock: Arc<dyn Clock>,
    pub base: String,
    /// Queries drivers, which takes a while.
    pub machine: fn() -> Identity,
    pub connect_timeout: Duration,
    /// Limit for receiving no data at all. A whole answer may take longer.
    pub read_timeout: Duration,
    pub signer: Patience,
    /// Limit for looking up the account's membership, so that it does not delay
    /// signing in for long.
    pub membership_limit: Duration,
    /// How long the first request for a home page section waits for others. A
    /// page requests all of its sections at once.
    pub gathering: Duration,
    /// Between two status checks of a login code.
    pub poll_interval: Duration,
    /// Between a token refresh becoming due and requesting it.
    pub refresh_delay: Duration,
    /// How long a transfer may stall before it is aborted.
    pub silence: Duration,
    /// The shortest pause before requesting the same file from another host.
    pub host_pause: Duration,
    /// The host that receives playback reports.
    pub logs: String,
    /// Limit for one connection attempt to it, until a request can be sent.
    pub logs_connect: Duration,
    /// Between two rounds of reports, until the host specifies another
    /// interval.
    pub report_pause: Duration,
    /// Local port that replaces the file hosts, without encryption.
    #[cfg(test)]
    pub files: Option<u16>,
}

impl Default for Tuning {
    fn default() -> Self {
        Self {
            clock: Arc::new(RealTime),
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
    pub upkeep: Upkeep,
    store: Store,
    state: Mutex<State>,
    /// Held while the session is checked or refreshed. Otherwise the answer to
    /// a check could refer to a token that a refresh has just replaced.
    pub watch: AsyncMutex<SignInWatch>,
    /// Held while the account's playlists are requested, because many
    /// operations need them first.
    pub listing: AsyncMutex<()>,
    /// Held while the status of a login code is requested.
    pub login: Arc<AsyncMutex<()>>,
}

/// The period from one sign-in or sign-out to the next. Answers to requests
/// from an earlier epoch must not change any state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Epoch(u64);

pub struct State {
    /// The device that the other fields belong to.
    pub device: Arc<Device>,
    pub search: Search,
    /// `None` until the first request.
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

    /// Returns the cache for storing what an answer to a request from `epoch`
    /// contained, or `None` if that epoch is over.
    pub fn known_in(&mut self, epoch: Epoch) -> Option<&mut Known> {
        (self.epoch == epoch).then_some(&mut self.known)
    }

    /// What is needed to end the session on the service after signing out here.
    pub fn session(&self) -> Option<(Arc<Engine>, Jar)> {
        self.token()?;
        Some((self.engine.clone()?, self.saved.cookies.clone()))
    }

    /// Clears the account and everything that belongs to it.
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

    /// Discards the device's registration so that it can register again.
    pub fn end_visit(&mut self) {
        self.saved.cookies.remove(VISITOR);
        self.epoch.0 += 1;
    }

    /// Sets the task that refreshes the session and aborts the previous one.
    pub fn refresh_with(&mut self, refresher: AbortHandle) {
        if let Some(old) = self.refresher.replace(refresher) {
            old.abort();
        }
    }

    pub fn is_current(&self, engine: &Engine) -> bool {
        let current = self.engine.as_deref();
        current.is_some_and(|current| ptr::eq(current, engine))
    }

    pub fn token(&self) -> Option<&str> {
        self.saved.cookies.value(USER, cookies::now())
    }

    pub fn is_member(&self) -> bool {
        self.account()
            .is_some_and(|account| account.membership != Membership::None)
    }
}

/// The device, client version and signing used for requests. Created before the
/// first request, and again when the user switches the signing service or
/// device.
pub struct Engine {
    pub device: Arc<Device>,
    pub version: Version,
    /// `None` if no signing service is configured. The error says why and when
    /// connecting to it failed.
    pub signing: Result<Option<Signing>, (SigningTrouble, SystemTime)>,
}

impl Engine {
    pub fn signing(&self) -> Option<&Signing> {
        self.signing.as_ref().ok()?.as_ref()
    }
}

/// Logs the error and returns `None`, for data that is optional.
pub fn aside<T>(answer: Result<T>) -> Option<T> {
    answer
        .inspect_err(|error| log::warn!("continuing without optional data: {error}"))
        .ok()
}

/// Registers the device without an account.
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
        let transport = Transport::new(config.proxy, config.ways, &tuning)?;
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
            // All of the saved data was issued to another device.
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

    /// Returns the account and its epoch, for requests that need an account.
    pub fn signed_in(&self) -> Result<(Account, Epoch)> {
        let state = self.state();
        let account = state.account().cloned();
        account
            .map(|account| (account, state.epoch))
            .ok_or_else(|| Error::new(ErrorKind::SignedOut, "not signed in"))
    }

    pub fn save(&self) -> io::Result<()> {
        let result = block_in_place(|| self.store.save(|| self.state().saved.clone()));
        if let Err(error) = &result {
            log::error!("the session cannot be saved: {error}");
        }
        result
    }

    /// Whether new requests use this engine.
    pub fn is_current(&self, engine: &Engine) -> bool {
        self.state().is_current(engine)
    }

    /// Switches to another device and signs out. If the new state cannot be
    /// saved, this fails and nothing has changed. Blocks on disk access.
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
        // Saved first: otherwise the old session would stay on disk and come
        // back together with its device.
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
        // A request in progress may have saved the old state in between;
        // `save` logs failures.
        let _ = self.save();
        self.tell_signing();
        Ok(())
    }

    /// Sends a request with the current session and reads the answer.
    pub async fn ask<T: DeserializeOwned>(self: &Arc<Self>, request: &Request) -> Result<T> {
        self.call(request).await?.accept()?.read()
    }

    /// Sends a change. `known` lists the codes with a special meaning at this
    /// endpoint; see [`refusal::of_change`] for the others.
    ///
    /// Sent only once unless it certainly never arrived, because some changes
    /// must not be applied twice.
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

    /// Sends a request with the current session. The reply can be a refusal.
    pub async fn call(self: &Arc<Self>, request: &Request) -> Result<Reply> {
        let engine = self.prepare().await?;
        let (epoch, token) = {
            let state = self.state();
            (state.epoch, state.token().map(str::to_owned))
        };
        let reply = self.send(&engine, request).await?;
        if reply.code == refusal::SIGN_IN_OVER && self.upkeep.recover {
            // Runs in its own task so that dropping the answer does not stop it
            // halfway. The caller gets the failure once it is known whether the
            // session has ended.
            let _ = tokio::spawn(self.clone().refused(epoch, token)).await;
        }
        Ok(reply)
    }

    /// Creates the engine and registers the device if necessary.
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

    /// Returns `false` if the device was refused. Much of the service still
    /// works in that case.
    fn is_registered(&self, reply: Reply) -> Result<bool> {
        match reply.accept() {
            Ok(_) => Ok(true),
            Err(error) if self.upkeep.recover => {
                log::warn!("continuing without registering the device: {error}");
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Cookies of a visitor on this device, for use while a user is signed in.
    pub async fn visitor_jar(self: &Arc<Self>, engine: &Arc<Engine>) -> Result<Jar> {
        let mut jar = self.state().saved.cookies.clone();
        jar.end_sign_in();
        let request = registration(&engine.device);
        let reply = self.exchange(engine, &request, Some(&jar)).await?;
        jar.absorb(reply.set_cookies.iter().map(String::as_str), cookies::now());
        self.is_registered(reply)?;
        Ok(jar)
    }

    /// Sends a request with the stored cookies and stores the ones it returns.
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
            // The request itself succeeded; `save` logs failures.
            let _ = self.save();
        }
        Ok(reply)
    }
}
