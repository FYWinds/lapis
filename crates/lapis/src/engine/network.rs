//! Asking the service, and whether it can be reached at all.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lapis_disk::{Signal, Watch};
use lapis_model::{Answer, Backend, Error, ErrorKind};

use super::{Engine, lock};

/// Whether there is a network, by how the last question was answered.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reach {
    pub is_offline: bool,
    /// How often it was lost. One that was back at once is only seen in this.
    pub losses: u32,
}

/// An answer that takes longer than this has not enough of the line for itself.
const SLOW: Duration = Duration::from_millis(1_200);
/// One that takes longer than this waits for something else than the line.
const STUCK: Duration = Duration::from_secs(30);

pub(super) struct Line {
    reach: Mutex<Reach>,
    changed: Signal,
    pace: Mutex<Pace>,
}

/// How quickly answers come.
struct Pace {
    /// When the questions were asked that have no answer yet.
    open: Vec<Instant>,
    was_slow: bool,
}

impl Default for Line {
    fn default() -> Self {
        Self {
            reach: Mutex::default(),
            changed: Signal::default(),
            pace: Mutex::new(Pace {
                open: Vec::new(),
                // Nobody knows before the first answer.
                was_slow: true,
            }),
        }
    }
}

/// A question without an answer.
struct Open(Arc<Line>, Instant);

impl Open {
    fn new(line: Arc<Line>) -> Self {
        let now = Instant::now();
        lock(&line.pace).open.push(now);
        Self(line, now)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let mut pace = lock(&self.0.pace);
        if let Some(at) = pace.open.iter().position(|since| *since == self.1) {
            pace.open.swap_remove(at);
        }
    }
}

impl Line {
    fn heard(&self, error: Option<&Error>) {
        let offline = error.is_some_and(|error| error.kind == ErrorKind::Offline);
        let mut reach = lock(&self.reach);
        if reach.is_offline != offline {
            reach.is_offline = offline;
            reach.losses += u32::from(offline);
            drop(reach);
            self.changed.notify();
        }
    }

    fn is_slow(&self) -> bool {
        let pace = lock(&self.pace);
        let waits = |since: &Instant| (SLOW..STUCK).contains(&since.elapsed());
        pace.was_slow || pace.open.iter().any(waits)
    }
}

impl Engine {
    /// Everything the interface wants from the service it asks for like this,
    /// so that nobody has to remember to tell when there is no network.
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        let (answer, line) = (ask(&self.backend), self.line.clone());
        Box::pin(async move {
            let open = Open::new(line.clone());
            let answer = answer.await;
            let took = open.1.elapsed();
            if answer.is_ok() && took < STUCK {
                lock(&line.pace).was_slow = took > SLOW;
            }
            line.heard(answer.as_ref().err());
            answer
        })
    }

    /// Whether answers take long, so that whatever can wait should leave the
    /// line to them.
    pub fn is_slow(&self) -> bool {
        self.line.is_slow()
    }

    /// The player could not go on, for this reason.
    pub fn heard(&self, error: &Error) {
        self.line.heard(Some(error));
    }

    pub fn reach(&self) -> Reach {
        *lock(&self.line.reach)
    }

    /// Whoever is told calls [`Self::follow_network`].
    pub fn watch_network(&self) -> Watch {
        self.line.changed.watch()
    }

    /// What is loaded or sent waits for the network.
    pub fn follow_network(&self) {
        self.hold_transfers();
        if !self.reach().is_offline {
            self.pictures.reconnect();
        }
    }

    /// Without a network there is nothing to load or send, and nobody else but
    /// an account may load.
    pub(super) fn hold_transfers(&self) {
        let offline = self.reach().is_offline;
        self.downloads
            .hold(offline || lock(&self.account).is_none());
        if let Some(uploads) = &*lock(&self.uploads) {
            uploads.hold(offline);
        }
    }
}
