//! The music service, as a [`Backend`].
//!
//! Requests go out unsigned, which the server takes as a client in a degraded
//! state, unless there is a sign service to have them signed by (see
//! [`SignerConfig`]).
//!
//! Logs and errors name endpoints, codes and sizes. They never hold cookies,
//! tokens or what identifies the device.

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

/// What requests have that those of the service's own client do not. By default
/// it is nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Ways {
    /// Has the service compress its answers. They are a tenth as large.
    pub compress: bool,
    /// Says that the user is in mainland China. From elsewhere the service does
    /// not give everything the account has a right to.
    pub from_mainland: bool,
}

pub struct Config {
    /// Shows the service a made-up device instead of this one. Changes while the
    /// client runs go through [`Connection::set_random_device`]; a session that was
    /// signed in on the other device ends at the start.
    pub random_device: bool,
    pub proxy: Proxy,
    pub ways: Ways,
    /// Holds the session and the devices, readable only by this Windows user.
    pub data_dir: PathBuf,
    pub signer: SignerConfig,
    pub upkeep: Upkeep,
}

/// What the client does by itself to stay signed in. An app wants all of it;
/// less is for watching single requests.
#[derive(Debug, Clone, Copy)]
pub struct Upkeep {
    /// Exchange a saved session for a new one after the start and every now and
    /// then.
    pub refresh: bool,
    /// Ask whether a refused session is really over, register a refused device
    /// again, and go on when it is not let in. Otherwise the first refusal is
    /// returned, and nothing is sent because of it.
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

/// What the service has beside its content.
pub trait Connection: Send + Sync {
    /// Another way out from the next request on. What is under way goes on as it
    /// began. Fails when the system has no TLS to give.
    fn set_proxy(&self, proxy: Proxy) -> io::Result<()>;

    /// From the next request on.
    fn set_ways(&self, ways: Ways);

    /// Whether the music service can be reached through a proxy, without using
    /// it for anything else. Says nothing about the user.
    fn try_proxy(&self, proxy: Proxy) -> Answer<()>;

    /// Goes on as a made-up device, or as this machine again. That signs out
    /// first; whoever wants to go on has to sign in as the other device. Both
    /// devices are kept, so that each stays the same one however often this
    /// changes.
    ///
    /// Everything happens in the right order here, and the setting is to be
    /// kept once this has answered. When it fails nothing has changed.
    fn set_random_device(&self, random: bool) -> Answer<()>;

    fn signing(&self) -> SigningStatus;

    /// Tells when [`signing`](Self::signing) says something else.
    fn watch_signing(&self) -> Watch;

    /// Looks for the sign service again, and starts over with it. Answers with
    /// what came of it, which can still be
    /// [`Connecting`](SigningStatus::Connecting).
    fn retry_signing(&self) -> Answer<SigningStatus>;

    /// Another sign service, from as soon as it is found.
    fn set_signer(&self, signer: SignerConfig) -> Answer<SigningStatus>;
}

/// Runs its requests on threads of its own, so its answers can be awaited
/// anywhere. Nothing is sent before something is asked for.
pub struct Api {
    client: Arc<Client>,
    /// Always there until the drop.
    runtime: Option<Runtime>,
}

impl Api {
    /// Fails when the saved session or device cannot be read, or the session
    /// cannot be removed although it belongs to another device, or when the
    /// system has no threads or TLS to give.
    ///
    /// The first time it asks drivers what this machine is, which takes a while:
    /// not something for the interface thread.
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

    /// How it goes with telling the service what was played.
    pub fn reports_status(&self) -> ReportsStatus {
        self.client.reports_status()
    }

    fn runtime(&self) -> &Runtime {
        self.runtime.as_ref().expect("taken only by the drop")
    }

    /// Has the runtime find something out. It stops when the answer is dropped.
    pub(crate) fn run<T, F>(&self, work: impl FnOnce(Arc<Client>) -> F) -> Answer<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        Box::pin(Question(self.runtime().spawn(work(self.client.clone()))))
    }

    /// Has the runtime change something. It goes on to its end even when nobody
    /// waits for the answer: a change is not to stop halfway, or before it
    /// began.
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
            // Waiting for the threads is not allowed in every place this may be
            // dropped in, and there is nothing to wait for.
            runtime.shutdown_background();
        }
    }
}

// Each part is implemented next to the requests it takes.
const _: () = {
    const fn is_backend<T: Backend>() {}
    is_backend::<Api>();
};

/// Work on the runtime that is given up together with its answer.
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
            // The rest of the program can do without this answer.
            log::error!("a request broke off: {end}");
            return Err(Error::new(ErrorKind::Protocol, end.to_string()));
        }
        Err(closed())
    })
}

fn closed() -> Error {
    Error::new(ErrorKind::Closed, "the client was closed")
}
