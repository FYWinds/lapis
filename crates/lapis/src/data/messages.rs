//! How many messages are unread. The messages themselves belong to the
//! [panel](crate::messages) that shows them.

use std::time::Duration;

use gpui::{Context, EventEmitter, Task};
use lapis_model::{Unread, UserId};

use crate::services::services;

/// Interval of the requests, and the one while the panel is open.
const USUAL: Duration = Duration::from_secs(240);
const WATCHED: Duration = Duration::from_secs(30);

/// The unread counts of the account. Notifies only when they change.
pub struct Inbox {
    /// `None` while signed out.
    user: Option<UserId>,
    unread: Unread,
    is_watched: bool,
    asking: Task<()>,
}

/// The service has been asked for the counts, whether or not it answered.
pub struct Looked;

impl EventEmitter<Looked> for Inbox {}

impl Inbox {
    pub fn new() -> Self {
        Self {
            user: None,
            unread: Unread::default(),
            is_watched: false,
            asking: Task::ready(()),
        }
    }

    pub fn unread(&self) -> Unread {
        self.unread
    }

    /// Starts for this account, or stops if there is none.
    pub fn follow(&mut self, user: Option<UserId>, cx: &mut Context<Self>) {
        if self.user != user {
            self.user = user;
            self.change(|unread| *unread = Unread::default(), cx);
            self.ask(cx);
        }
    }

    /// Whether the panel is on screen, which needs newer counts.
    pub fn watch(&mut self, is_watched: bool, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_watched, is_watched) != is_watched {
            self.keep_asking(is_watched, cx);
        }
    }

    /// Asks now, and then at the usual interval.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        self.keep_asking(true, cx);
    }

    /// Updates the counts after the user has read something. This discards the
    /// running request, whose answer may still include it.
    pub fn change(&mut self, change: impl FnOnce(&mut Unread), cx: &mut Context<Self>) {
        let before = self.unread;
        change(&mut self.unread);
        if self.unread != before {
            self.keep_asking(false, cx);
            cx.notify();
        }
    }

    fn keep_asking(&mut self, mut at_once: bool, cx: &mut Context<Self>) {
        if self.user.is_none() {
            self.asking = Task::ready(());
            return;
        }
        let pause = if self.is_watched { WATCHED } else { USUAL };
        self.asking = cx.spawn(async move |this, cx| {
            loop {
                if !std::mem::replace(&mut at_once, false) {
                    cx.background_executor().timer(pause).await;
                }
                let answer = this.update(cx, |_, cx| {
                    let services = services(cx);
                    let is_offline = services.network.read(cx).is_offline();
                    (!is_offline).then(|| services.ask(|it| it.unread()))
                });
                let answer = match answer {
                    Ok(Some(answer)) => answer.await,
                    Ok(None) => continue,
                    Err(_) => return,
                };
                let _ = this.update(cx, |this, cx| {
                    match answer {
                        Ok(unread) if unread != this.unread => {
                            this.unread = unread;
                            cx.notify();
                        }
                        Ok(_) => {}
                        Err(error) => log::debug!("no unread counts: {error}"),
                    }
                    cx.emit(Looked);
                });
            }
        });
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::TestAppContext;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn a_late_answer_does_not_bring_back_what_was_read(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let inbox = cx.read(|cx| services(cx).inbox.clone());
        until(cx, "the counts", |cx| inbox.read(cx).unread().messages > 2);
        let before = cx.read(|cx| inbox.read(cx).unread().messages);
        cx.update(|cx| inbox.update(cx, Inbox::ask));
        cx.run_until_parked();
        cx.update(|cx| inbox.update(cx, |it, cx| it.change(|all| all.messages -= 2, cx)));

        // Requests are answered in order, so the one before is through as well.
        let is_done = Rc::new(Cell::new(false));
        let done = is_done.clone();
        let answer = cx.update(|cx| services(cx).ask(|it| it.unread()));
        cx.foreground_executor()
            .spawn(async move { done.set(answer.await.is_ok()) })
            .detach();
        until(cx, "another request", |_| is_done.get());
        assert_eq!(cx.read(|cx| inbox.read(cx).unread().messages), before - 2);
    }
}
