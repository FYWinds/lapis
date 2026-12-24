use std::sync::{Arc, Mutex, PoisonError};

use lapis_disk::{Signal, Watch};

/// A published state that can be read at any time and watched for changes.
pub(crate) struct Shown<T> {
    now: Mutex<Arc<T>>,
    signal: Signal,
}

impl<T> Shown<T> {
    pub fn new(value: T) -> Self {
        Self {
            now: Mutex::new(Arc::new(value)),
            signal: Signal::new(),
        }
    }

    pub fn get(&self) -> Arc<T> {
        let now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        now.clone()
    }

    pub fn set(&self, value: T) {
        *self.now.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(value);
        self.signal.notify();
    }

    pub fn close(&self) {
        self.signal.close();
    }

    pub fn watch(&self) -> Watch {
        self.signal.watch()
    }
}
