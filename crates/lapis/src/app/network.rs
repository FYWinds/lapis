//! Tracks whether the service can be reached.

use std::time::Duration;

use gpui::{Context, EventEmitter, Task};

use crate::engine::Reach;
use crate::services::services;

/// Retry interval while offline.
const AGAIN: Duration = Duration::from_secs(15);

/// Emitted when the network is back, so that failed requests can be repeated.
/// On an unreliable connection the state may change with every response, so this
/// is emitted at most once per `AGAIN`.
pub struct Back;

/// The network state. While offline, automatic requests wait.
pub struct Network {
    reach: Reach,
    /// Whether the connection was lost since the last `Back` event.
    was_lost: bool,
    /// Set for a while after a `Back` event, to delay the next one.
    resting: Option<Task<()>>,
    trying: Task<()>,
}

impl EventEmitter<Back> for Network {}

impl Network {
    pub fn new() -> Self {
        Self {
            reach: Reach::default(),
            was_lost: false,
            resting: None,
            trying: Task::ready(()),
        }
    }

    pub fn is_offline(&self) -> bool {
        self.reach.is_offline
    }

    /// Call this when the engine reports a change.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let engine = &services(cx).engine;
        let reach = engine.reach();
        let before = std::mem::replace(&mut self.reach, reach);
        if reach == before {
            return;
        }
        engine.follow_network();
        self.was_lost |= reach.losses != before.losses;
        self.trying = if reach.is_offline {
            Self::keep_trying(cx)
        } else {
            Task::ready(())
        };
        self.tell(cx);
        cx.notify();
    }

    fn tell(&mut self, cx: &mut Context<Self>) {
        if self.reach.is_offline || !self.was_lost || self.resting.is_some() {
            return;
        }
        self.was_lost = false;
        self.resting = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AGAIN).await;
            let _ = this.update(cx, |this, cx| {
                // `resting` holds the task that is running this code. Detach it,
                // because dropping it would cancel it.
                this.resting.take().into_iter().for_each(Task::detach);
                this.tell(cx);
            });
        }));
        cx.emit(Back);
    }

    fn keep_trying(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(AGAIN).await;
                // Any response, even an error from the service, ends offline mode.
                let answer = cx.update(|cx| services(cx).ask(|it| it.refresh_account()));
                if let Err(error) = answer.await {
                    log::info!("still offline: {error}");
                }
            }
        })
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::Cell;
    use std::future::ready;
    use std::rc::Rc;

    use gpui::TestAppContext;
    use lapis_model::{Answer, Error, ErrorKind};

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn a_network_that_comes_and_goes_is_not_taken_for_a_new_one_each_time(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let network = cx.read(|cx| services(cx).network.clone());
        let told = Rc::new(Cell::new(0));
        let tells = told.clone();
        cx.update(|cx| {
            cx.subscribe(&network, move |_, _: &Back, _| tells.set(tells.get() + 1))
                .detach();
        });
        for losses in 1..=5 {
            let lost = Error::new(ErrorKind::Offline, "");
            cx.update(|cx| services(cx).engine.heard(&lost));
            // Any response that was still on its way ends offline mode.
            until(cx, "the loss", |cx| network.read(cx).reach.losses == losses);
            let answer =
                cx.update(|cx| services(cx).ask(|_| -> Answer<()> { Box::pin(ready(Ok(()))) }));
            cx.foreground_executor()
                .spawn(async move { drop(answer.await) })
                .detach();
            until(cx, "a network", |cx| !network.read(cx).is_offline());
        }
        assert_eq!(told.get(), 1);
        // Requests that failed in the meantime are retried after the pause.
        cx.executor().advance_clock(AGAIN);
        cx.run_until_parked();
        assert_eq!(told.get(), 2);
    }
}
