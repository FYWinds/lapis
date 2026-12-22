use std::sync::{
    Arc, Mutex, PoisonError,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use event_listener::Event;

/// How something is, for whoever wants to look or to be told of changes.
pub(crate) struct Shown<T> {
    now: Mutex<Arc<T>>,
    signal: Arc<Signal>,
}

/// Outlives what it tells about in the hands of those who watch.
#[derive(Default)]
struct Signal {
    version: AtomicU64,
    closed: AtomicBool,
    event: Event,
}

impl<T> Shown<T> {
    pub fn new(value: T) -> Self {
        Self {
            now: Mutex::new(Arc::new(value)),
            signal: Arc::default(),
        }
    }

    pub fn get(&self) -> Arc<T> {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.clone()
    }

    pub fn set(&self, value: T) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(value);
        self.signal.version.fetch_add(1, Ordering::Release);
        self.signal.event.notify(usize::MAX);
    }

    pub fn close(&self) {
        self.signal.closed.store(true, Ordering::Release);
        self.signal.event.notify(usize::MAX);
    }

    pub fn watch(&self) -> Watch {
        Watch {
            seen: self.signal.version.load(Ordering::Acquire),
            signal: self.signal.clone(),
        }
    }
}

/// Tells when the state of a library or of the downloads is another one.
pub struct Watch {
    signal: Arc<Signal>,
    seen: u64,
}

impl Watch {
    /// Waits for a change since the last call. Several changes may be told as
    /// one. False when there will be none any more. Can be awaited on any
    /// executor.
    pub async fn changed(&mut self) -> bool {
        loop {
            let event = self.signal.event.listen();
            if self.signal.closed.load(Ordering::Acquire) {
                return false;
            }
            let version = self.signal.version.load(Ordering::Acquire);
            if version != self.seen {
                self.seen = version;
                return true;
            }
            event.await;
        }
    }
}
