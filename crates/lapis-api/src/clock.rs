//! The client's clock. It is injected so that tests do not have to wait for
//! time to pass.

use std::{
    pin::{Pin, pin},
    time::{Duration, Instant},
};

use futures_util::future::{Either, poll_immediate, select};

pub type Sleep = Pin<Box<dyn Future<Output = ()> + Send>>;

pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;

    fn sleep(&self, time: Duration) -> Sleep;
}

pub struct RealTime;

impl Clock for RealTime {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&self, time: Duration) -> Sleep {
        Box::pin(tokio::time::sleep(time))
    }
}

/// Returns `None` if `work` takes longer than `limit`.
pub async fn timeout<T>(
    clock: &dyn Clock,
    limit: Duration,
    work: impl Future<Output = T>,
) -> Option<T> {
    let mut work = pin!(work);
    // Transfers call this for every chunk, and usually the data is already
    // there.
    if let Some(done) = poll_immediate(work.as_mut()).await {
        return Some(done);
    }
    match select(work, clock.sleep(limit)).await {
        Either::Left((done, _)) => Some(done),
        Either::Right(_) => None,
    }
}
