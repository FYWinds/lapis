use std::{
    pin::Pin,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// The player's time source. Tests replace it to control time.
pub(crate) trait Clock: Send + Sync + 'static {
    fn now(&self) -> Instant;

    /// Milliseconds since the epoch.
    fn wall(&self) -> i64;

    fn sleep(&self, time: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>>;
}

#[cfg(feature = "testing")]
pub(crate) struct TestClock(pub std::sync::Arc<lapis_audio::TestTime>);

#[cfg(feature = "testing")]
impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.0.now()
    }

    fn wall(&self) -> i64 {
        SystemClock.wall()
    }

    fn sleep(&self, time: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(self.0.clone().sleep(time))
    }
}

pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wall(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |time| time.as_millis() as i64)
    }

    fn sleep(&self, time: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            async_io::Timer::after(time).await;
        })
    }
}
