//! Whether the service can be reached.

use std::time::Duration;

use gpui::{App, Context, Entity, Task};
use lapis_model::{Error, ErrorKind};

use crate::services::services;

/// How often it is tried again while nothing can be reached.
const AGAIN: Duration = Duration::from_secs(15);

/// Knows from how the questions of the interface were answered. While there is
/// no network, whatever loads or sends by itself waits.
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

    fn set(&mut self, offline: bool, cx: &mut Context<Self>) {
        if self.offline == offline {
            return;
        }
        self.offline = offline;
        let engine = &services(cx).engine;
        engine.set_offline(offline);
        if !offline {
            engine.pictures().reconnect();
        }
        cx.notify();
        self.trying = if offline {
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(AGAIN).await;
                    let answer = cx.update(|cx| services(cx).backend().refresh_account());
                    let answer = answer.await;
                    let is_offline = matches!(&answer, Err(error) if is_unreachable(error));
                    let told = this.update(cx, |this, cx| {
                        if !is_offline {
                            // Ends this task, which must not be dropped while
                            // it runs.
                            std::mem::replace(&mut this.trying, Task::ready(())).detach();
                            this.set(false, cx);
                        }
                    });
                    if told.is_err() || !is_offline {
                        return;
                    }
                }
            })
        } else {
            Task::ready(())
        };
    }
}

fn is_unreachable(error: &Error) -> bool {
    error.kind == ErrorKind::Offline
}

/// Tells how a question to the service was answered.
pub fn heard<T>(answer: &lapis_model::Result<T>, cx: &mut App) {
    let network: Entity<Network> = services(cx).network.clone();
    let offline = matches!(answer, Err(error) if is_unreachable(error));
    if network.read(cx).offline != offline {
        network.update(cx, |network, cx| network.set(offline, cx));
    }
}
