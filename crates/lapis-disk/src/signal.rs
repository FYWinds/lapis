use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use event_listener::Event;

/// Tells everybody who watches that something has changed, but not what: they
/// look for themselves. Dropping it says that nothing will change any more.
#[derive(Debug, Default)]
pub struct Signal(Arc<Inner>);

/// Outlives the signal in the hands of those who watch.
#[derive(Debug, Default)]
struct Inner {
    version: AtomicU64,
    closed: AtomicBool,
    event: Event,
}

impl Signal {
    pub fn new() -> Self {
        Self::default()
    }

    /// To be called once the new state can be seen.
    pub fn notify(&self) {
        self.0.version.fetch_add(1, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// Nothing will change any more. For when that is known before the signal
    /// can be dropped.
    pub fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// For the changes from now on: look at the state after this, not before.
    pub fn watch(&self) -> Watch {
        Watch {
            seen: self.0.version.load(Ordering::Acquire),
            signal: self.0.clone(),
        }
    }
}

impl Drop for Signal {
    fn drop(&mut self) {
        self.close();
    }
}

/// Tells when something has changed.
#[derive(Debug)]
pub struct Watch {
    signal: Arc<Inner>,
    seen: u64,
}

impl Watch {
    /// Waits for a change since the last call. Several changes may be told as
    /// one. False when there will be none any more. Can be awaited on any
    /// executor.
    pub async fn changed(&mut self) -> bool {
        loop {
            let event = self.signal.event.listen();
            // Asked before the version, so that the last change is not missed.
            let closed = self.signal.closed.load(Ordering::Acquire);
            let version = self.signal.version.load(Ordering::Acquire);
            if version != self.seen {
                self.seen = version;
                return true;
            }
            if closed {
                return false;
            }
            event.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{thread, time::Duration};

    use futures_lite::future::{block_on, poll_once};

    use super::*;

    #[test]
    fn changes_are_told_until_the_end() {
        let signal = Signal::new();
        signal.notify();
        let mut watch = signal.watch();
        assert_eq!(
            block_on(poll_once(watch.changed())),
            None,
            "that was before"
        );
        signal.notify();
        signal.notify();
        assert!(block_on(watch.changed()));
        assert_eq!(block_on(poll_once(watch.changed())), None);

        let other = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            signal.notify();
        });
        // The last change, and then the end.
        assert!(block_on(watch.changed()));
        assert!(!block_on(watch.changed()));
        other.join().unwrap();
    }
}
