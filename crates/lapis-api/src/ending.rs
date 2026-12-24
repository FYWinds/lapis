use std::sync::{Mutex, MutexGuard, PoisonError};

use lapis_model::SessionEnd;
use tokio::sync::Notify;

/// Reports that the service has ended the session.
///
/// The event is kept until it is received, so it is not lost if nothing is
/// listening when it occurs.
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

    /// Discards the end of the previous session after a new sign-in.
    pub fn forget(&self) {
        self.news().end = None;
    }

    pub fn close(&self) {
        self.news().closed = true;
        self.changed.notify_waiters();
    }

    /// Waits until the session ends. Await this where the event is used, not in
    /// a task that forwards it: the event is removed in the same poll that
    /// returns it, so canceling this future never loses it. Returns `None` once
    /// the client is closed.
    pub async fn next(&self) -> Option<SessionEnd> {
        loop {
            // Created before the check so that no later change is missed.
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
