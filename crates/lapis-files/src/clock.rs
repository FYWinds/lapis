//! Waiting, for what lives on an executor.

use std::{pin::Pin, time::Duration};

use async_io::Timer;

pub(crate) type Wait = Pin<Box<dyn Future<Output = ()> + Send>>;

/// What tells that some time has passed. Tests say so themselves.
pub(crate) trait Clock: Send + Sync {
    fn after(&self, time: Duration) -> Wait;
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn after(&self, time: Duration) -> Wait {
        Box::pin(async move {
            Timer::after(time).await;
        })
    }
}
