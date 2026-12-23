//! What downloads and uploads have in common.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use lapis_model::Error;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::walk::SETTLE;

/// Speed is that of these last seconds.
const SPEED_OVER: Duration = Duration::from_secs(4);

/// How far a transfer has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Bytes that have arrived.
    pub done: u64,
    /// Zero until it is known.
    pub size: u64,
    /// Bytes per second, over the last few seconds. Zero when nothing comes.
    pub speed: u64,
}

/// Why something did not work. `Kind` is a
/// [`FailureKind`](crate::FailureKind) or an
/// [`UploadFailureKind`](crate::UploadFailureKind).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure<Kind = crate::FailureKind> {
    pub kind: Kind,
    /// For logs, not for reading.
    pub detail: Arc<str>,
    /// What the service wants the user to be told.
    pub notice: Option<Arc<str>>,
}

impl<Kind> Failure<Kind> {
    pub(crate) fn new(kind: Kind, detail: impl Into<Arc<str>>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            notice: None,
        }
    }

    pub(crate) fn of(kind: Kind, error: Error) -> Self {
        Self {
            kind,
            detail: error.to_string().into(),
            notice: error.notice,
        }
    }
}

/// Where a download or an upload is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState<Kind> {
    /// For others that come first, or for what holds up all of them.
    Waiting,
    Running,
    /// All of it has arrived and the service is busy with it. Only cancelling
    /// ends this. Downloads are never here.
    Processing,
    /// By the user, or because the program was closed.
    Paused,
    Failed(Failure<Kind>),
}

impl<Kind> TransferState<Kind> {
    /// Nothing has to be done for it to be done some time.
    pub fn goes_on(&self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Running | Self::Processing)
    }
}

/// What a failure means for the others.
pub(crate) trait Reason: Copy + PartialEq + Serialize + DeserializeOwned {
    /// It could not be reached.
    const NETWORK: Self;

    /// Whether the same can end well another time.
    fn can_retry(self) -> bool;

    /// Whether every other one would fail the same way.
    fn stops_all(self) -> bool;

    /// Whether the one that found out waits like the others, and has not
    /// failed.
    fn keeps_waiting(self) -> bool;

    /// Whether to go on after a while without being told to.
    fn passes(self) -> bool;
}

/// Waiting times, shorter in tests.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    /// Before a broken transfer is taken up again, and longer every time.
    pub retry: Duration,
    /// Before the service is tried again after it could not be reached.
    pub outage: Duration,
    /// Before what came of a cancelled transfer is thrown away.
    pub regret: Duration,
    /// How long nothing has to change in a folder before it is looked through.
    pub settle: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            retry: Duration::from_millis(500),
            outage: Duration::from_secs(30),
            regret: Duration::from_secs(30),
            settle: SETTLE,
        }
    }
}

#[derive(Default)]
pub(crate) struct Meter(VecDeque<(Instant, u64)>);

impl Meter {
    pub fn add(&mut self, bytes: u64) {
        let now = Instant::now();
        match self.0.back_mut() {
            Some((at, sum)) if now.duration_since(*at) < SPEED_OVER / 16 => *sum += bytes,
            _ => self.0.push_back((now, bytes)),
        }
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_OVER)
        {
            self.0.pop_front();
        }
    }

    pub fn speed(&self) -> u64 {
        let Some((first, _)) = self.0.front() else {
            return 0;
        };
        let sum: u64 = self.0.iter().map(|(_, bytes)| bytes).sum();
        // Not a wild guess from the first few bytes.
        let time = first.elapsed().max(SPEED_OVER / 8);
        (sum as f64 / time.as_secs_f64()) as u64
    }
}
