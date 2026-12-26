//! The music service, as a [`Backend`].
//!
//! Requests are sent unsigned unless a signing service is configured (see
//! [`SignerConfig`]). The server accepts unsigned requests as coming from a
//! client in a degraded state.
//!
//! Logs and errors contain endpoints, codes and sizes, but never cookies,
//! tokens or anything that identifies the device.

mod accounts;
mod batches;
mod catalog;
mod client;
mod clock;
mod cloud;
mod cookies;
mod crypto;
mod discovery;
mod ending;
mod endpoints;
mod gate;
mod known;
mod library;
mod messages;
mod params;
mod playback;
mod podcasts;
#[cfg(feature = "probe")]
pub mod probe;
mod proxy;
mod records;
mod refusal;
mod search;
mod signer;
mod signing;
mod social;
mod store;
#[cfg(test)]
mod tests;
mod transport;
mod turns;

mod version;

use std::{
    io,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use lapis_disk::Watch;
use lapis_model::{Answer, Backend, Error, ErrorKind, Result};
use tokio::{
    runtime::{Builder, Runtime},
    task::{JoinError, JoinHandle, block_in_place},
};

use crate::client::{Client, Tuning};

pub use playback::ReportsStatus;
pub use proxy::{Proxy, ProxyProtocol, ProxyServer};
pub use signer::{SignServer, SignerConfig};
pub use signing::{SignerKind, SigningStatus, SigningTrouble};

/// Optional request headers that the official client does not send. None are
/// enabled by default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ways {
    /// Asks the service to compress its answers, which makes them a tenth as
    /// large.
    pub compress: bool,
    /// Tells the service that the user is in mainland China. Elsewhere it
    /// withholds some content that the account has access to.
    pub from_mainland: bool,
}

pub struct Config {
    /// Presents a random device to the service instead of this machine. To
    /// change this while the client is running, use
    /// [`Connection::set_random_device`]. If the saved session belongs to the
    /// other device, it is ended at startup.
    pub random_device: bool,
    pub proxy: Proxy,
    pub ways: Ways,
    /// Stores the session and the devices, readable only by this Windows user.
    pub data_dir: PathBuf,
    pub signer: SignerConfig,
    pub upkeep: Upkeep,
}

/// Requests the client sends on its own to stay signed in. Apps should enable
/// all of them. Disabling them helps when observing individual requests.
#[derive(Debug, Clone, Copy)]
pub struct Upkeep {
    /// Exchange a saved session for a new one after startup and periodically
    /// after that.
    pub refresh: bool,
    /// Check whether a refused session has really ended, register a refused
    /// device again, and continue if the registration is refused. When
    /// disabled, the first refusal is returned and causes no further requests.
    pub recover: bool,
}

impl Default for Upkeep {
    fn default() -> Self {
        Self {
            refresh: true,
            recover: true,
        }
    }
}

/// Connection settings and status.
pub trait Connection: Send + Sync {
    /// Changes the proxy for new requests. Requests in progress are not
    /// affected. Fails if the system's TLS cannot be initialized.
    fn set_proxy(&self, proxy: Proxy) -> io::Result<()>;

    /// Applies to new requests.
    fn set_ways(&self, ways: Ways);

    /// Checks whether the music service can be reached through a proxy, without
    /// using the proxy for other requests. Sends no user data.
    fn try_proxy(&self, proxy: Proxy) -> Answer<()>;

    /// Switches to the random device, or back to this machine. This signs the
    /// user out, and they have to sign in again on the other device. Both
    /// devices are saved, so each one stays the same no matter how often this
    /// changes.
    ///
    /// Save the setting only after this has succeeded. If it fails, nothing has
    /// changed.
    fn set_random_device(&self, random: bool) -> Answer<()>;

    fn signing(&self) -> SigningStatus;

    /// Notifies when [`signing`](Self::signing) changes.
    fn watch_signing(&self) -> Watch;

    /// Searches for the signing service again and reconnects to it. Returns the
    /// resulting status, which can still be
    /// [`Connecting`](SigningStatus::Connecting).
    fn retry_signing(&self) -> Answer<SigningStatus>;

    /// Switches to another signing service as soon as it is found.
    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus>;
}

/// Client for the music service. It runs requests on its own threads, so the
/// answers can be awaited anywhere. Nothing is sent before the first call.
pub struct Api {
    client: Arc<Client>,
    /// `None` only during drop.
    runtime: Option<Runtime>,
}

impl Api {
    /// Fails if the saved session or device cannot be read, if a session that
    /// belongs to another device cannot be removed, or if the system cannot
    /// provide threads or TLS.
    ///
    /// The first run queries drivers to identify the machine, which takes a
    /// while. Do not call this on the UI thread.
    pub fn new(config: Config) -> io::Result<Self> {
        Self::with_tuning(config, Tuning::default())
    }

    fn with_tuning(config: Config, tuning: Tuning) -> io::Result<Self> {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("lapis-api")
            .enable_all()
            .build()?;
        Ok(Self {
            client: Arc::new(Client::new(config, tuning)?),
            runtime: Some(runtime),
        })
    }

    /// Status of the playback reports sent to the service.
    pub fn reports_status(&self) -> ReportsStatus {
        self.client.reports_status()
    }

    fn runtime(&self) -> &Runtime {
        self.runtime.as_ref().expect("only taken on drop")
    }

    /// Runs a query on the runtime. Dropping the answer cancels it.
    pub(crate) fn run<T, F>(&self, work: impl FnOnce(Arc<Client>) -> F) -> Answer<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        Box::pin(Question(self.runtime().spawn(work(self.client.clone()))))
    }

    /// Runs a change on the runtime. It always runs to completion, even if the
    /// answer is dropped, so that no change is skipped or stopped halfway.
    pub(crate) fn carry_out<T, F>(&self, work: impl FnOnce(Arc<Client>) -> F) -> Answer<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let work = self.runtime().spawn(work(self.client.clone()));
        Box::pin(async { settled(work.await) })
    }
}

impl Connection for Api {
    fn set_proxy(&self, proxy: Proxy) -> io::Result<()> {
        let _runtime = self.runtime().enter();
        self.client.set_proxy(proxy)
    }

    fn set_ways(&self, ways: Ways) {
        self.client.set_ways(ways);
    }

    fn try_proxy(&self, proxy: Proxy) -> Answer<()> {
        self.run(async move |client: Arc<Client>| client.try_proxy(proxy).await)
    }

    fn set_random_device(&self, random: bool) -> Answer<()> {
        self.carry_out(async move |client: Arc<Client>| {
            block_in_place(|| client.set_random_device(random))
                .map_err(|error| Error::new(ErrorKind::Storage, format!("the device: {error}")))
        })
    }

    fn signing(&self) -> SigningStatus {
        self.client.signing_status()
    }

    fn watch_signing(&self) -> Watch {
        self.client.board.watch()
    }

    fn retry_signing(&self) -> Answer<SigningStatus> {
        self.carry_out(async |client: Arc<Client>| {
            client.clone().reconnect().await;
            Ok(client.signing_status())
        })
    }

    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus> {
        self.client.set_signer(signer);
        self.retry_signing()
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        self.client.ending.close();
        self.client.board.close();
        if let Some(runtime) = self.runtime.take() {
            // Blocking is not allowed everywhere this may be dropped, and there
            // is nothing to wait for.
            runtime.shutdown_background();
        }
    }
}

// Each part of `Backend` is implemented next to the requests it uses.
const _: () = {
    const fn is_backend<T: Backend>() {}
    is_backend::<Api>();
};

/// A task on the runtime that is canceled when its answer is dropped.
struct Question<T>(JoinHandle<Result<T>>);

impl<T> Future for Question<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(settled)
    }
}

impl<T> Drop for Question<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn settled<T>(end: Result<Result<T>, JoinError>) -> Result<T> {
    end.unwrap_or_else(|end| {
        if end.is_panic() {
            // The rest of the program can continue without this answer.
            log::error!("a request panicked: {end}");
            return Err(Error::new(ErrorKind::Protocol, end.to_string()));
        }
        Err(closed())
    })
}

fn closed() -> Error {
    Error::new(ErrorKind::Closed, "the client was closed")
}
