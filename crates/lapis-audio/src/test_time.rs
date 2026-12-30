//! A clock for the tests of the crates that use this one.

use std::{
    future::poll_fn,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{Receiver, RecvTimeoutError},
    },
    task::{Poll, Waker},
    thread::{self, Thread},
    time::{Duration, Instant},
};

use crate::{engine::Message, time::Time};

/// How often the engine checks its timers and the output. Nothing tells it when
/// the time passes.
const LOOK: Duration = Duration::from_millis(1);

/// A clock that only advances when it is told to, see [`Engine::with_test_time`].
///
/// [`Engine::with_test_time`]: crate::Engine::with_test_time
pub struct TestTime {
    start: Instant,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    passed: Duration,
    parked: Vec<(Duration, Thread)>,
    asleep: Vec<(Duration, Waker)>,
}

impl TestTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn now(&self) -> Instant {
        self.start + self.state().passed
    }

    pub fn pass(&self, time: Duration) {
        let mut state = self.state();
        state.passed += time;
        let passed = state.passed;
        for (_, thread) in state.parked.extract_if(.., |(until, _)| *until <= passed) {
            thread.unpark();
        }
        for (_, waker) in state.asleep.extract_if(.., |(until, _)| *until <= passed) {
            waker.wake();
        }
    }

    /// Completes after this much time has passed.
    pub fn sleep(self: Arc<Self>, time: Duration) -> impl Future<Output = ()> + Send {
        let until = self.state().passed + time;
        poll_fn(move |cx| {
            let mut state = self.state();
            if state.passed >= until {
                return Poll::Ready(());
            }
            state.asleep.push((until, cx.waker().clone()));
            Poll::Pending
        })
    }
}

impl Time for TestTime {
    fn now(&self) -> Instant {
        self.now()
    }

    fn park(&self, until: Instant) {
        let me = thread::current();
        let until = until.saturating_duration_since(self.start);
        let mut state = self.state();
        if until <= state.passed {
            return;
        }
        state.parked.push((until, me.clone()));
        drop(state);
        thread::park();
        let mut state = self.state();
        state.parked.retain(|(_, thread)| thread.id() != me.id());
    }

    fn receive(
        &self,
        inbox: &Receiver<Message>,
        _: Option<Duration>,
    ) -> Result<Message, RecvTimeoutError> {
        inbox.recv_timeout(LOOK)
    }
}
