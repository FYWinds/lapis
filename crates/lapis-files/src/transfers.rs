//! Types shared by downloads and uploads.

use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};

use lapis_model::Error;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

/// Delay before a retry after the service could not be reached.
pub(crate) const OUTAGE: Duration = Duration::from_secs(30);
/// Time window over which the speed is measured.
const SPEED_OVER: Duration = Duration::from_secs(4);

/// Progress of a transfer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Bytes transferred.
    pub done: u64,
    /// Total bytes. Zero while it is unknown.
    pub size: u64,
    /// Bytes per second over the last few seconds. Zero if nothing arrives.
    pub speed: u64,
}

/// Why a transfer failed. `Kind` is a
/// [`FailureKind`](crate::FailureKind) or an
/// [`UploadFailureKind`](crate::UploadFailureKind).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure<Kind = crate::FailureKind> {
    pub kind: Kind,
    /// For logs, not to be shown to the user.
    pub detail: Arc<str>,
    /// A message from the service for the user.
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

/// State of a download or an upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferState<Kind> {
    /// Waiting for earlier transfers, or for a problem that stops all of them.
    Waiting,
    Running,
    /// All data was sent and the service is processing it. This can only be
    /// canceled. Downloads are never in this state.
    Processing,
    /// Paused by the user, or because the program was closed.
    Paused,
    Failed(Failure<Kind>),
}

impl<Kind> TransferState<Kind> {
    /// Whether the transfer will continue without user action.
    pub fn goes_on(&self) -> bool {
        matches!(self, Self::Waiting | Self::Running)
    }

    pub(crate) fn is_busy(&self) -> bool {
        matches!(self, Self::Running | Self::Processing)
    }
}

/// How a failure affects the queue.
pub(crate) trait Reason: Copy + PartialEq + Serialize + DeserializeOwned {
    /// The service could not be reached.
    const NETWORK: Self;

    /// Whether a retry can succeed.
    fn can_retry(self) -> bool;

    /// Whether all other transfers would fail the same way.
    fn stops_all(self) -> bool;

    /// Whether the transfer that hit the failure goes back to waiting instead of
    /// being marked as failed.
    fn keeps_waiting(self) -> bool;

    /// Whether to retry automatically after a while.
    fn passes(self) -> bool;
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
        // Avoids an extreme value from the first few bytes.
        let time = first.elapsed().max(SPEED_OVER / 8);
        (sum as f64 / time.as_secs_f64()) as u64
    }
}
