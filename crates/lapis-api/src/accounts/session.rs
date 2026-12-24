//! Manages the session: checks it when the service refuses it, refreshes it
//! periodically, and ends it locally and on the service.

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use lapis_model::{Result, SessionEnd, SessionEndCause};
use serde::Deserialize;

use crate::{
    client::{Client, Engine, Epoch},
    clock::timeout,
    cookies::Jar,
    params::Params,
    refusal,
    transport::Request,
};

pub const REFRESH_INTERVAL: Duration = Duration::from_secs(20 * 60 * 60);
const REFRESH_RETRY: Duration = Duration::from_secs(60 * 60);

/// Number of consecutive failed checks that end a session.
const CHECK_LIMIT: u32 = 3;
/// How long a session counts as valid after the service has confirmed it.
const CHECK_VALID: Duration = Duration::from_secs(5);

/// Number of refused visitor registrations in quick succession after which this
/// process stops requesting new ones.
const VISITOR_LIMIT: u32 = 4;
const VISITOR_WINDOW: Duration = Duration::from_secs(60);

/// Timeout for telling the service that the user signed out.
const GOODBYE: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct SignInCheck {
    data: Option<SignInVerdict>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignInVerdict {
    action: Option<i64>,
    title: Option<Arc<str>>,
    message: Option<Arc<str>>,
    /// 1 if the queue has to be cleared as well.
    follow_action: Option<i64>,
}

/// Results of the recent session checks.
#[derive(Default)]
pub struct SignInWatch {
    failures: u32,
    valid_until: Option<Instant>,
    visitor_refused: Option<Instant>,
    visitor_streak: u32,
}

impl Client {
    /// Handles a request that was refused because its session is over. `token`
    /// is the session token it was sent with.
    pub async fn refused(self: Arc<Self>, epoch: Epoch, token: Option<String>) {
        let Ok(mut watch) = self.watch.try_lock() else {
            // Another task is already checking, and its result applies here
            // too.
            drop(self.watch.lock().await);
            return;
        };
        let (current, signed_in) = {
            let state = self.state();
            let current = state.epoch() == epoch && state.token() == token.as_deref();
            (current, state.account().is_some())
        };
        if !current {
            return;
        }
        if signed_in {
            self.check_sign_in(&mut watch, epoch).await;
        } else {
            self.replace_visitor(&mut watch).await;
        }
    }

    async fn check_sign_in(self: &Arc<Self>, watch: &mut SignInWatch, epoch: Epoch) {
        if watch
            .valid_until
            .is_some_and(|until| self.tuning.clock.now() < until)
        {
            return;
        }
        let request = Request::new("/api/middle/account/token/refresh", Params::default());
        let Ok(reply) = self.send(&self.start().await, &request).await else {
            return;
        };
        if self.state().epoch() != epoch {
            // The user has signed out or in again in the meantime.
            return;
        }
        let verdict = reply
            .read::<SignInCheck>()
            .ok()
            .and_then(|check| check.data)
            .unwrap_or_default();
        match verdict.action.filter(|_| reply.code == refusal::OK) {
            Some(action) => {
                watch.failures = 0;
                match action {
                    1 => watch.valid_until = Some(self.tuning.clock.now() + CHECK_VALID),
                    2 => self.end_sign_in(SessionEndCause::Removed, verdict),
                    _ => {}
                }
            }
            None => {
                watch.failures += 1;
                if watch.failures == CHECK_LIMIT {
                    watch.failures = 0;
                    self.end_sign_in(SessionEndCause::Unknown, verdict);
                }
            }
        }
    }

    fn end_sign_in(&self, cause: SessionEndCause, verdict: SignInVerdict) {
        log::warn!("the service ended the session");
        // `forget` logs failures; the service has ended the session anyway.
        let _ = self.forget();
        self.ending.announce(SessionEnd {
            cause,
            title: verdict.title,
            message: verdict.message,
            clear_queue: verdict.follow_action == Some(1),
        });
    }

    async fn replace_visitor(self: &Arc<Self>, watch: &mut SignInWatch) {
        if watch.visitor_streak >= VISITOR_LIMIT {
            return;
        }
        let soon = watch
            .visitor_refused
            .replace(self.tuning.clock.now())
            .is_some_and(|last| self.tuning.clock.now() - last < VISITOR_WINDOW);
        watch.visitor_streak = if soon { watch.visitor_streak + 1 } else { 1 };
        if watch.visitor_streak >= VISITOR_LIMIT {
            return;
        }
        self.state().end_visit();
        if let Err(error) = self.prepare().await {
            log::warn!("could not register the device again: {error}");
        }
    }

    /// Ends the session locally.
    pub fn forget(&self) -> io::Result<()> {
        {
            let mut state = self.state();
            if state.saved.account.is_none() && state.token().is_none() {
                state.attempt = None;
                return Ok(());
            }
            state.end_sign_in();
        }
        self.save()
    }

    /// Refreshes the session periodically.
    pub fn keep_signed_in(self: &Arc<Self>, first: Duration) {
        if !self.upkeep.refresh {
            return;
        }
        let client = self.clone();
        let task = tokio::spawn(async move {
            let mut wait = first;
            loop {
                let wait_for = wait + client.tuning.refresh_delay;
                client.tuning.clock.sleep(wait_for).await;
                if client.state().account().is_none() {
                    return;
                }
                wait = match client.refresh_sign_in().await {
                    Ok(()) => REFRESH_INTERVAL,
                    Err(error) => {
                        log::error!("could not refresh the session: {error}");
                        REFRESH_RETRY
                    }
                };
            }
        });
        self.state().refresh_with(task.abort_handle());
    }

    async fn refresh_sign_in(self: &Arc<Self>) -> Result<()> {
        let _watch = self.watch.lock().await;
        // Sent only once: if the answer is lost, it is not known whether the
        // old token is still valid.
        let request = Request::new("/api/login/token/refresh", Params::default()).once();
        let reply = self.send(&self.start().await, &request).await?;
        reply.accept().map(drop)
    }

    /// Tells the service that a session has ended. Nothing waits for this: the
    /// cookies are deleted locally, so the session is lost either way.
    pub fn say_goodbye(self: &Arc<Self>, session: Option<(Arc<Engine>, Jar)>) {
        let Some((engine, jar)) = session else {
            return;
        };
        let client = self.clone();
        tokio::spawn(async move {
            let request = Request::new("/api/logout", Params::default()).once();
            let told = client.exchange(&engine, &request, Some(&jar));
            match timeout(&*client.tuning.clock, GOODBYE, told).await {
                Some(Ok(_)) => {}
                Some(Err(error)) => log::warn!("could not report the sign-out: {error}"),
                None => log::warn!("could not report the sign-out: no answer in time"),
            }
        });
    }
}
