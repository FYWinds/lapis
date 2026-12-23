//! Access to the clock. Tests replace it to control the time.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use crate::engine::Message;

pub(crate) trait Time: Send + Sync {
    /// Also called on the output thread, so it must not block.
    fn now(&self) -> Instant;

    /// Parks the thread, but no longer than until `until`.
    fn park(&self, until: Instant);

    /// Returns the next message for the engine, or `Timeout` if none arrives
    /// within `longest`.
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
