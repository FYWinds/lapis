//! Whether the service can be reached.

use std::time::Duration;

use gpui::{Context, EventEmitter, Task};

use crate::engine::Reach;
use crate::services::services;

/// How often it is tried again while nothing can be reached.
const AGAIN: Duration = Duration::from_secs(15);

/// The network is back: what could not be had without it is to be asked for
/// again. Where only some questions get through it is lost and found with every
/// answer, so this comes only once in a while.
pub struct Back;

/// While there is no network, whatever loads or sends by itself waits.
pub struct Network {
    reach: Reach,
    /// It was lost since the others were last told that it is back.
    was_lost: bool,
    /// They have just been told.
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

    /// To be called when the engine tells of a change.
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
                // This is the end of that task, which must not be dropped while
                // it runs.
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
                // Any answer ends this.
                let answer = cx.update(|cx| services(cx).ask(|it| it.refresh_account()));
                if let Err(error) = answer.await {
                    log::info!("still no network: {error}");
                }
            }
        })
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::future::ready;

    use gpui::{App, TestAppContext};
    use lapis_model::{Answer, Error, ErrorKind};

    use super::*;
    use crate::made_up::{self, until};

    fn lose(cx: &mut TestAppContext) {
        let lost = Error::new(ErrorKind::Offline, "");
        cx.update(|cx| services(cx).engine.heard(&lost));
    }

    /// Something gets through.
    fn find(cx: &mut TestAppContext) {
        let answer =
            cx.update(|cx| services(cx).ask(|_| -> Answer<()> { Box::pin(ready(Ok(()))) }));
        cx.foreground_executor()
            .spawn(async move { drop(answer.await) })
            .detach();
    }

    #[gpui::test]
    fn a_network_that_comes_and_goes_is_not_taken_for_a_new_one_each_time(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        let is_loading = |cx: &App| library.read(cx).playlists().is_loading();
        until(cx, "the playlists", |cx| !is_loading(cx));
        let mut asked = 0;
        for _ in 0..5 {
            lose(cx);
            until(cx, "no network", |cx| {
                services(cx).network.read(cx).is_offline()
            });
            find(cx);
            until(cx, "a network", |cx| {
                !services(cx).network.read(cx).is_offline()
            });
            asked += usize::from(cx.read(is_loading));
            until(cx, "the playlists again", |cx| !is_loading(cx));
        }
        assert_eq!(asked, 1);
        // What failed meanwhile has its turn once it was quiet for a while.
        cx.executor().advance_clock(AGAIN);
        cx.run_until_parked();
        assert!(cx.read(is_loading));
    }
}
