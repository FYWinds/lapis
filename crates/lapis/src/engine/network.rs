//! Asking the service, and whether it can be reached at all.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use lapis_disk::{Signal, Watch};
use lapis_model::{Answer, Backend, Error, ErrorKind};

use super::{Engine, lock};

/// Whether there is a network, by how the last question was answered.
#[derive(Default)]
pub(super) struct Line {
    offline: AtomicBool,
    changed: Signal,
}

impl Line {
    fn heard(&self, error: Option<&Error>) {
        let offline = error.is_some_and(|error| error.kind == ErrorKind::Offline);
        if self.offline.swap(offline, Ordering::Relaxed) != offline {
            self.changed.notify();
        }
    }
}

impl Engine {
    /// Everything the interface wants from the service it asks for like this,
    /// so that nobody has to remember to tell when there is no network.
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        let (answer, line) = (ask(&self.backend), self.line.clone());
        Box::pin(async move {
            let answer = answer.await;
            line.heard(answer.as_ref().err());
            answer
        })
    }

    /// The player could not go on, for this reason.
    pub fn heard(&self, error: &Error) {
        self.line.heard(Some(error));
    }

    pub fn is_offline(&self) -> bool {
        self.line.offline.load(Ordering::Relaxed)
    }

    /// Whoever is told calls [`Self::follow_network`].
    pub fn watch_network(&self) -> Watch {
        self.line.changed.watch()
    }

    /// What is loaded or sent waits for the network.
    pub fn follow_network(&self) {
        self.hold_transfers();
        if !self.is_offline() {
            self.pictures.reconnect();
        }
    }

    /// Without a network there is nothing to load or send, and nobody else but
    /// an account may load.
    pub(super) fn hold_transfers(&self) {
        let offline = self.is_offline();
        self.downloads
            .hold(offline || lock(&self.account).is_none());
        if let Some(uploads) = &*lock(&self.uploads) {
            uploads.hold(offline);
        }
    }
}
