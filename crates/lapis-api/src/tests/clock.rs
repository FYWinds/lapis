//! Waiting for events in other threads without polling, and a clock that only
//! moves when a test advances it.

use std::{
    pin::Pin,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    task::{Context, Poll, Wake},
    thread,
    time::{Duration, Instant},
};

use tokio::sync::oneshot;

use super::PATIENCE;
use crate::clock::{Clock, Sleep};

/// Counts the events that a test could be waiting for.
static NEWS: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Makes waiting tests check their condition again.
pub fn tell() {
    *lock(&NEWS.0) += 1;
    NEWS.1.notify_all();
}

struct News;

impl Wake for News {
    fn wake(self: Arc<Self>) {
        tell();
    }
}

/// Waits for a condition. Whatever makes it true must call [`tell`] afterwards.
pub fn eventually(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + PATIENCE;
    loop {
        let known = *lock(&NEWS.0);
        if done() {
            return;
        }
        let left = limit.saturating_duration_since(Instant::now());
        let news = lock(&NEWS.0);
        let (_news, waited) = NEWS
            .1
            .wait_timeout_while(news, left, |news| *news == known)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!waited.timed_out(), "never happened: {what}");
    }
}

/// Like `block_on`, but fails if the future never completes.
pub fn wait_for<T>(what: &str, future: impl Future<Output = T>) -> T {
    let mut future = Box::pin(future);
    let waker = Arc::new(News).into();
    let mut value = None;
    eventually(what, || {
        if let Poll::Ready(ready) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            value = Some(ready);
        }
        value.is_some()
    });
    value.expect("the future is ready")
}

/// Only for conditions that nothing reports with [`tell`].
pub fn poll_until(what: &str, mut done: impl FnMut() -> bool) {
    let limit = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < limit, "never happened: {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

/// Stands still until it is advanced.
pub struct TestClock {
    start: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    passed: Duration,
    /// Sleeps of this length end immediately.
    skipped: Option<Duration>,
    /// When each sleep ends.
    sleepers: Vec<(Duration, oneshot::Sender<()>)>,
}

impl Default for TestClock {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            state: Mutex::default(),
        }
    }
}

impl TestClock {
    pub fn advance(&self, time: Duration) {
        let mut state = lock(&self.state);
        state.passed += time;
        let now = state.passed;
        for (_, sleeper) in state.sleepers.extract_if(.., |(end, _)| *end <= now) {
            // The sleep may have been canceled.
            let _ = sleeper.send(());
        }
    }

    /// Whether there is a sleep of exactly this length.
    pub fn is_asleep(&self, time: Duration) -> bool {
        let state = lock(&self.state);
        let end = state.passed + time;
        let mut sleepers = state.sleepers.iter();
        sleepers.any(|(known, sleeper)| *known == end && !sleeper.is_closed())
    }

    /// Waits for a sleep of this length, then advances the clock by it.
    pub fn pass(&self, time: Duration) {
        eventually("a sleep begins", || self.is_asleep(time));
        self.advance(time);
    }

    /// Makes all sleeps of this length end immediately.
    pub fn skip(&self, time: Duration) {
        lock(&self.state).skipped = Some(time);
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.start + lock(&self.state).passed
    }

    fn sleep(&self, time: Duration) -> Sleep {
        let mut state = lock(&self.state);
        if time.is_zero() || state.skipped == Some(time) {
            return Box::pin(std::future::ready(()));
        }
        let (sender, end) = oneshot::channel();
        let end_at = state.passed + time;
        state.sleepers.retain(|(_, sleeper)| !sleeper.is_closed());
        state.sleepers.push((end_at, sender));
        drop(state);
        tell();
        Box::pin(Asleep(Some(end)))
    }
}

struct Asleep(Option<oneshot::Receiver<()>>);

impl Future for Asleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let end = self.0.as_mut().expect("not polled after completion");
        Pin::new(end).poll(cx).map(drop)
    }
}

impl Drop for Asleep {
    fn drop(&mut self) {
        self.0 = None;
        tell();
    }
}
