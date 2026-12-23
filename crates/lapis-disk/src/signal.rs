use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

use event_listener::Event;

/// Notifies all watchers that something has changed, but not what. They have to
/// check the state themselves. Dropping the signal closes it.
#[derive(Debug, Default)]
pub struct Signal(Arc<Inner>);

/// Shared with the watchers, so it can outlive the signal.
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

    /// Call this after the new state is visible.
    pub fn notify(&self) {
        self.0.version.fetch_add(1, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// Tells the watchers that there will be no more changes. Use this if the
    /// signal cannot be dropped yet.
    pub fn close(&self) {
        self.0.closed.store(true, Ordering::Release);
        self.0.event.notify(usize::MAX);
    }

    /// Watches for changes from now on. Read the state after this call, not before.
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

/// Waits for changes to a [`Signal`].
#[derive(Debug)]
pub struct Watch {
    signal: Arc<Inner>,
    seen: u64,
}

impl Watch {
    /// Waits for a change since the last call. Several changes may be reported as
    /// one. Returns false once the signal is closed. Works on any executor.
    pub async fn changed(&mut self) -> bool {
        loop {
            let event = self.signal.event.listen();
            // Loaded before the version, so that the last change is not missed.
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
    use std::pin::pin;

    use futures_lite::future::{block_on, poll_once};

    use super::*;

    #[test]
    fn changes_are_told_until_the_end() {
        let signal = Signal::new();
        signal.notify();
        let mut watch = signal.watch();
        {
            let mut changed = pin!(watch.changed());
            let early = block_on(poll_once(changed.as_mut()));
            assert_eq!(early, None, "a change before the call was reported");
            signal.notify();
            assert_eq!(block_on(poll_once(changed)), Some(true));
        }
        // The last change is reported before the end.
        signal.notify();
        drop(signal);
        assert_eq!(block_on(poll_once(watch.changed())), Some(true));
        assert_eq!(block_on(poll_once(watch.changed())), Some(false));
    }
}
