//! The music service, as a [`Backend`].
//!
//! Requests go out unsigned, which the server takes as a client in a degraded
//! state, unless there is a sign service to have them signed by (see
//! [`SignerConfig`]).
//!
//! Logs and errors name endpoints, codes and sizes. They never hold cookies,
//! tokens or what identifies the device.

mod accounts;
mod catalog;
mod client;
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
mod records;
mod refusal;
mod search;
mod signer;
mod social;
mod store;
#[cfg(test)]
mod tests;
mod transport;

mod version;

use std::{
    io,
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
};

use lapis_device::Identity;
use lapis_model::{Answer, Backend, Error, ErrorKind, Result};
use tokio::{
    runtime::{Builder, Runtime},
    task::JoinHandle,
};

use crate::client::{Client, Tuning};
pub use library::changes::PLAYLIST_CHANGED;
pub use signer::{SignServer, SignerConfig};
pub use store::saved_identity;

pub struct Config {
    /// Has to be the same every time: a session belongs to a device.
    pub identity: Identity,
    /// Holds the session, readable only by this Windows user.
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

/// Runs its requests on threads of its own, so its answers can be awaited
/// anywhere. Nothing is sent before something is asked for.
pub struct Api {
    client: Arc<Client>,
    /// Always there until the drop.
    runtime: Option<Runtime>,
}

impl Api {
    /// Fails when the saved session cannot be read, or cannot be removed
    /// although it belongs to another device, or when the system has no threads
    /// or TLS to give.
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

    /// Has the runtime do the work. Its answer is how every method answers.
    pub(crate) fn run<T, F>(&self, work: impl FnOnce(Arc<Client>) -> F) -> Answer<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let runtime = self.runtime.as_ref().expect("taken only by the drop");
        Box::pin(Task(runtime.spawn(work(self.client.clone()))))
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        self.client.ending.close();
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
struct Task<T>(JoinHandle<Result<T>>);

impl<T> Future for Task<T> {
    type Output = Result<T>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0).poll(cx).map(|result| {
            result.unwrap_or_else(|_| {
                Err(Error::new(
                    ErrorKind::Server,
                    "the request was given up before its answer",
                ))
            })
        })
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
