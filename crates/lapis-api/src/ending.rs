use std::sync::{Mutex, MutexGuard, PoisonError};

use lapis_model::{Error, ErrorKind, Result, SessionEnd};
use tokio::sync::Notify;

/// Tells whoever listens that the service ended the session.
///
/// The news stays here until it is handed over, so it does not matter whether
/// anybody listens when it comes.
#[derive(Default)]
pub struct Ending {
    news: Mutex<News>,
    changed: Notify,
}

#[derive(Default)]
struct News {
    end: Option<SessionEnd>,
    closed: bool,
}

impl Ending {
    pub fn announce(&self, end: SessionEnd) {
        self.news().end = Some(end);
        self.changed.notify_waiters();
    }

    /// Somebody signed in: how the session before that ended is no news.
    pub fn forget(&self) {
        self.news().end = None;
    }

    pub fn close(&self) {
        self.news().closed = true;
        self.changed.notify_waiters();
    }

    /// Has to be awaited where the news is wanted, not in a task that passes it
    /// on: it is taken out in the very step that returns it, so giving up on
    /// this at any point loses nothing.
    pub async fn next(&self) -> Result<SessionEnd> {
        loop {
            // Made before looking: it notices changes from here on.
            let changed = self.changed.notified();
            {
                let mut news = self.news();
                if let Some(end) = news.end.take() {
                    return Ok(end);
                }
                if news.closed {
                    return Err(Error::new(ErrorKind::Server, "the client was closed"));
                }
            }
            changed.await;
        }
    }

    fn news(&self) -> MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
