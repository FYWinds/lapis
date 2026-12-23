//! The signed-in account. All changes to it go through here one at a time, and
//! the interface is updated after each.

use std::sync::Arc;

use async_channel::Receiver;
use futures_lite::StreamExt as _;
use gpui::{App, AppContext as _, Task};
use lapis_model::{Account, Error, SessionEnd};
use lapis_store::CacheKey;
use lapis_ui::{IconName, Toast, ToastTone, toast};

use crate::data::days;
use crate::engine::{Change, Changed, Engine};
use crate::services::{reload, services};
use crate::shell::navigator;
use crate::text::{app as text, common};
use crate::{login, onboarding, words};

/// Signs an account in or out. This happens in the background; the interface is
/// updated afterwards.
pub fn change(change: Change, cx: &App) {
    // Only fails while the program is shutting down.
    let _ = services(cx).changes.try_send(change);
}

/// Requests the account and its rights from the service and updates the
/// interface.
pub fn refresh(cx: &App) -> Task<Result<(), Error>> {
    let answer = services(cx).ask(|it| it.refresh_account());
    let profile = services(cx).engine.profile();
    cx.spawn(async move |cx| {
        let error = match answer.await {
            Ok(account) => {
                cx.update(|cx| {
                    change(Change::Refreshed(account), cx);
                    note_seen(cx);
                });
                return Ok(());
            }
            Err(error) => error,
        };
        log::warn!("cannot refresh the account: {error}");
        let kept = profile.cached(CacheKey::account_seen()).await;
        let kept = kept.ok().flatten().map(|kept| kept.saved_at);
        cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| {
                let at = library.seen_at().or(kept);
                library.set_seen_at(at, cx);
            });
        });
        Err(error)
    })
}

fn note_seen(cx: &mut App) {
    let services = services(cx);
    let library = services.library.clone();
    // The write goes through even if the returned task is dropped.
    drop(
        services
            .engine
            .profile()
            .cache(CacheKey::account_seen(), ()),
    );
    let now = days::stamp();
    library.update(cx, |library, cx| library.set_seen_at(Some(now), cx));
}

/// Processes account changes one after the other.
pub fn follow(engine: &Arc<Engine>, happened: Receiver<Change>, cx: &App) {
    let changes = services(cx).changes.clone();
    let backend = engine.backend();
    let mut ends = backend.session_ends();
    if engine.account().is_some() {
        refresh(cx).detach();
    }
    let engine = Arc::downgrade(engine);
    cx.spawn(async move |_| {
        while let Some(end) = ends.next().await {
            if changes.try_send(Change::Ended(end)).is_err() {
                return;
            }
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(change) = happened.recv().await {
            let Some(engine) = engine.upgrade() else {
                return;
            };
            let end = match &change {
                Change::Ended(end) => Some((end.clone(), engine.account())),
                _ => None,
            };
            let is_other_device = matches!(change, Change::RandomDevice(_));
            let work = cx.background_spawn(async move { engine.change(change).await });
            let changed = work.await;
            let is_signed_out = matches!(changed, Changed::Account { .. });
            cx.update(|cx| {
                show(changed, end, cx);
                if is_other_device && is_signed_out {
                    let switched = Toast::new(text::device_switched())
                        .icon(IconName::LogOut)
                        .action(common::sign_in(), |_, cx| login::open(cx));
                    toast(cx, switched);
                }
            });
        }
    })
    .detach();
}

/// Updates the interface after an account change.
fn show(changed: Changed, end: Option<(SessionEnd, Option<Account>)>, cx: &mut App) {
    match changed {
        Changed::Nothing => {}
        Changed::Failed(error) => {
            toast(cx, words::failed(text::not_changed(), &error));
        }
        Changed::Looks => {
            let account = services(cx).engine.account();
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| library.set_account(account, cx));
        }
        Changed::Rights => {
            reload(cx);
            navigator::restart(None, cx);
        }
        Changed::Account { session_left } => {
            reload(cx);
            if services(cx).engine.account().is_some() {
                note_seen(cx);
            }
            navigator::restart(None, cx);
            if session_left {
                let left = Toast::new(text::session_left());
                toast(cx, left.tone(ToastTone::Error));
            }
        }
    }
    if let Some((end, who)) = end {
        onboarding::after(cx, move |cx| login::session_ended(end, who, cx));
    }
}
