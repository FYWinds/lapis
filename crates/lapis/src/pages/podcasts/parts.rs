//! What the pages about podcasts have in common.

use std::time::{Duration, Instant};

use gpui::{AnyElement, App, AppContext as _, Context, Entity, Window, div, prelude::*, px};
use lapis_model::{Episode, Error, ErrorKind, PodcastSummary, Thread};
use lapis_ui::{
    Button, IconName, Message, PageRoom, Tabs, Toast, ToastTone, metrics, motion, toast,
};

use crate::account::{self, Act};
use crate::collection;
use crate::comments::Comments;
use crate::route::Route;
use crate::services::services;
use crate::{navigator, words};

/// How long what was chosen takes to come up, and from how far below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;
/// No line of a comment is wider.
const READ: f32 = 760.;

/// Whether the account subscribed to it. `told` is what the service said when
/// the page asked; what the user did since counts more.
pub fn is_subscribed(podcast: &PodcastSummary, told: bool, cx: &App) -> bool {
    let collection = services(cx).collection.read(cx);
    let changed = collection.shelf::<PodcastSummary>().changed(podcast.id.0);
    changed.unwrap_or(told)
}

pub fn subscribe(podcast: &PodcastSummary, told: bool, cx: &App) -> Button {
    let subscribed = is_subscribed(podcast, told, cx);
    let (label, icon) = if subscribed {
        ("已订阅", IconName::Check)
    } else {
        ("订阅", IconName::Plus)
    };
    let podcast = podcast.clone();
    Button::new("subscribe", label)
        .icon(icon)
        .locked(account::locked(Act::Subscribe, cx))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            collection::keep(podcast.clone(), !subscribed, cx);
        })
}

/// The line that says the most about an episode.
pub fn first_line(episode: &Episode) -> Option<&str> {
    let text = episode.description.as_deref()?;
    text.lines().map(str::trim).find(|line| !line.is_empty())
}

/// Has something come up that was chosen just now.
pub fn coming(
    body: gpui::Div,
    since: Option<Instant>,
    window: &mut Window,
    cx: &App,
) -> AnyElement {
    let come = since.map_or(1., |at| {
        motion::since(at, COME, motion::EMPHASIZED_OUT, window, cx)
    });
    if come >= 1. {
        return body.into_any_element();
    }
    body.relative()
        .top(px(BELOW * (1. - come)))
        .opacity(come)
        .into_any_element()
}

/// Tabs with the line under them, as far from the content as on all pages.
pub fn tab_row(tabs: Tabs) -> gpui::Div {
    div()
        .px(px(metrics::GUTTER))
        .pb(px(8.))
        .child(tabs.divider(true))
}

/// What people wrote about it. They are asked for when it is first shown.
pub fn comments<P: 'static>(
    kept: &mut Option<Entity<Comments>>,
    thread: Thread,
    room: gpui::Pixels,
    window: &mut Window,
    cx: &mut Context<P>,
) -> gpui::Div {
    let comments = kept
        .get_or_insert_with(|| {
            let comments = cx.new(|cx| Comments::new(thread, window, cx));
            cx.observe(&comments, |_, _, cx| cx.notify()).detach();
            comments
        })
        .clone();
    let width = room.min(px(READ)) - px(2. * metrics::GUTTER);
    comments.update(cx, |comments, _| comments.set_width(width));
    div()
        .max_w(px(READ))
        .pt(px(4.))
        .px(px(metrics::GUTTER))
        .child(comments)
}

/// Of the page, with what is left and right of its content.
pub fn page_room(window: &Window, cx: &App) -> gpui::Pixels {
    window.viewport_size().width - px(metrics::PAGE_LEFT) - PageRoom::get(cx).right
}

/// What stands in for a page without its content.
pub fn failure(
    error: &Error,
    gone: impl FnOnce() -> Message,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Message {
    match error.kind {
        ErrorKind::NotFound | ErrorKind::Denied => gone().page(),
        ErrorKind::Offline => Message::new(IconName::WifiOff, "没有网络")
            .text("下载好的节目和本地音乐还能听")
            .action(
                Button::new("local", "看看本地与下载")
                    .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
            )
            .action(self::retry("retry", retry))
            .page(),
        _ => crate::pages::failure(error, retry),
    }
}

pub fn retry(id: &'static str, act: impl Fn(&mut Window, &mut App) + 'static) -> Button {
    Button::new(id, "重试")
        .icon(IconName::RotateCw)
        .on_click(move |_, window, cx| act(window, cx))
}

/// The page shows what it had the last time.
pub fn stale(error: &Error, cx: &mut App) {
    let old = Toast::new("没能刷新，这里是上次的内容");
    let old = old.description(words::trouble(error));
    toast(cx, old.tone(ToastTone::Error));
}
