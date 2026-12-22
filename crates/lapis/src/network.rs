//! Whether the service can be reached.

use std::time::Duration;

use gpui::{Context, Task};

use crate::services::services;

/// How often it is tried again while nothing can be reached.
const AGAIN: Duration = Duration::from_secs(15);

/// While there is no network, whatever loads or sends by itself waits.
pub struct Network {
    offline: bool,
    trying: Task<()>,
}

impl Network {
    pub fn new() -> Self {
        Self {
            offline: false,
            trying: Task::ready(()),
        }
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    /// To be called when the engine tells of a change.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let engine = &services(cx).engine;
        let offline = engine.is_offline();
        if self.offline == offline {
            return;
        }
        self.offline = offline;
        engine.follow_network();
        self.trying = if offline {
            Self::keep_trying(cx)
        } else {
            Task::ready(())
        };
        cx.notify();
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
