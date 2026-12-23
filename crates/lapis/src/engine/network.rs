//! Requests to the service, and whether it can be reached at all.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lapis_disk::{Signal, Watch};
use lapis_model::{Answer, Backend, Error, ErrorKind};

use super::{Engine, lock};

/// Whether the network is available, judging by the result of the last request.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Reach {
    pub is_offline: bool,
    /// How often the connection was lost. A brief loss may only be visible here.
    pub losses: u32,
}

/// A request pending for longer than this does not get enough bandwidth.
const SLOW: Duration = Duration::from_millis(1_200);
/// A request pending for longer than this is held up by something other than
/// bandwidth.
const STUCK: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct Line {
    reach: Mutex<Reach>,
    changed: Signal,
    pace: Mutex<Pace>,
}

/// How quickly requests are answered.
#[derive(Default)]
struct Pace {
    /// Start times of the pending requests.
    open: Vec<Instant>,
    /// Whether any request has succeeded yet.
    has_answered: bool,
}

/// A pending request.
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

    fn is_waiting(&self) -> bool {
        let pace = lock(&self.pace);
        let waits = |since: &Instant| (SLOW..STUCK).contains(&since.elapsed());
        !pace.has_answered || pace.open.iter().any(waits)
    }
}

impl Engine {
    /// Sends a request to the service. The interface uses this for all its
    /// requests, so that a lost network is always noticed.
    pub fn ask<T: 'static>(&self, ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<T>) -> Answer<T> {
        let (answer, line) = (ask(&self.backend), self.line.clone());
        Box::pin(async move {
            let _open = Open::new(line.clone());
            let answer = answer.await;
            lock(&line.pace).has_answered |= answer.is_ok();
            line.heard(answer.as_ref().err());
            answer
        })
    }

    /// Whether a request is taking long, so that anything that can wait should
    /// leave the bandwidth to it. Also true until the first request succeeds,
    /// because the speed is unknown until then.
    pub fn is_waiting(&self) -> bool {
        self.line.is_waiting()
    }

    /// Reports the error that stopped the player.
    pub fn heard(&self, error: &Error) {
        self.line.heard(Some(error));
    }

    pub fn reach(&self) -> Reach {
        *lock(&self.line.reach)
    }

    /// Call [`Self::follow_network`] on every change.
    pub fn watch_network(&self) -> Watch {
        self.line.changed.watch()
    }

    /// Pauses or resumes transfers and picture loading to match the network.
    pub fn follow_network(&self) {
        self.hold_transfers();
        if !self.reach().is_offline {
            self.pictures.reconnect();
        }
    }

    /// Pauses transfers while there is no network. Downloads also require an
    /// account.
    pub(super) fn hold_transfers(&self) {
        let offline = self.reach().is_offline;
        self.downloads
            .hold(offline || lock(&self.account).is_none());
        if let Some(uploads) = &*lock(&self.uploads) {
            uploads.hold(offline);
        }
    }
}
