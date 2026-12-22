use std::sync::{Mutex, MutexGuard, PoisonError};

use lapis_model::SessionEnd;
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
    /// this at any point loses nothing. `None` once the client is closed.
    pub async fn next(&self) -> Option<SessionEnd> {
        loop {
            // Made before looking: it notices changes from here on.
            let changed = self.changed.notified();
            {
                let mut news = self.news();
                if news.end.is_some() || news.closed {
                    return news.end.take();
                }
            }
            changed.await;
        }
    }

    fn news(&self) -> MutexGuard<'_, News> {
        self.news.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
