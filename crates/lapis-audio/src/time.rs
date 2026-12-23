//! All that goes by the time asks this, so that it can also be a made-up one.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use crate::engine::Message;

pub(crate) trait Time: Send + Sync {
    /// Also asked on the output thread, so it must not wait.
    fn now(&self) -> Instant;

    /// Parks the thread, but not for longer than until then.
    fn park(&self, until: Instant);

    /// The next message for the engine, or `Timeout` when none has come for so
    /// long.
    fn receive(
        &self,
        inbox: &Receiver<Message>,
        longest: Option<Duration>,
    ) -> Result<Message, RecvTimeoutError>;
}

pub(crate) struct RealTime;

impl Time for RealTime {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn park(&self, until: Instant) {
        thread::park_timeout(until.saturating_duration_since(Instant::now()));
    }

    fn receive(
        &self,
        inbox: &Receiver<Message>,
        longest: Option<Duration>,
    ) -> Result<Message, RecvTimeoutError> {
        match longest {
            Some(time) => inbox.recv_timeout(time),
            None => inbox.recv().map_err(|_| RecvTimeoutError::Disconnected),
        }
    }
}
