//! What pages about one thing have in common: getting it, what stands there
//! when that fails, and the text about it.

use std::pin::pin;
use std::time::{Duration, Instant};

use futures_lite::future::or;
use gpui::{
    AnyElement, App, Context, Div, IntoElement, SharedString, Window, div, prelude::*, px, relative,
};
use lapis_model::{Answer, Error, ErrorKind, Result};
use lapis_store::{Cached, Reply};
use lapis_ui::{
    ActiveTheme, Button, IconName, Message, Toast, ToastTone, metrics, motion, page_width, toast,
};

use super::failure;
use crate::route::Route;
use crate::{navigator, words};

/// How long what is in a tab takes to come up, and from how far below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;
/// Text is not wider than this.
pub const TEXT: f32 = 760.;

/// Waits for an answer. What is kept from last time is shown until then, if it
/// is found before.
pub async fn ask<T>(
    kept: Option<Reply<Option<Cached<T>>>>,
    answer: Answer<T>,
    show: impl FnOnce(T),
) -> Result<T> {
    let mut answer = pin!(answer);
    let first = or(
        async {
            if let Some(kept) = kept
                && let Ok(Some(kept)) = kept.await
            {
                show(kept.value);
            }
            None
        },
        async { Some((&mut answer).await) },
    );
    match first.await {
        Some(answer) => answer,
        None => answer.await,
    }
}

/// Calls `back` whenever the user comes back to a page that was left.
pub fn on_return<T: 'static>(
    route: Route,
    back: impl Fn(&mut T, &mut Context<T>) + 'static,
    cx: &mut Context<T>,
) {
    // The very first page is made before there is anything to go back with.
    cx.spawn(async move |this, cx| {
        let _ = this.update(cx, |_, cx| {
            let Some(navigator) = navigator::installed(cx) else {
                return;
            };
            let mut is_away = navigator.read(cx).current().route != route;
            cx.observe(&navigator, move |this, navigator, cx| {
                let was_away = is_away;
                is_away = navigator.read(cx).current().route != route;
                if was_away && !is_away {
                    back(this, cx);
                }
            })
            .detach();
        });
    })
    .detach();
}

/// Whether what a page shows is of no use any more after this error.
pub fn is_gone(error: &Error) -> bool {
    matches!(error.kind, ErrorKind::NotFound | ErrorKind::Denied)
}

/// Says that what is on screen could not be brought up to date. Without a
/// network the whole window says so already.
pub fn stale(error: &Error, cx: &mut App) {
    if error.kind != ErrorKind::Offline {
        let old = Toast::new("没能刷新，这里是上次的内容");
        let old = old.description(words::trouble(error));
        toast(cx, old.tone(ToastTone::Error));
    }
}

/// What stands there when the content of a page could not be had. `gone` is
/// for something the service no longer has.
pub fn trouble(
    error: &Error,
    gone: Message,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Message {
    match error.kind {
        _ if is_gone(error) => gone.action(back("回去")).page(),
        ErrorKind::Offline => offline(retry).page(),
        _ => failure(error, retry),
    }
}

pub fn back(label: &'static str) -> Button {
    Button::new("back", label).on_click(|_, _, cx| {
        if let Some(navigator) = navigator::installed(cx) {
            navigator.update(cx, |it, cx| it.go_back(cx));
        }
    })
}

pub fn offline(retry: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    Message::new(IconName::WifiOff, "没有网络")
        .text("下载好的歌和本地音乐还能听")
        .action(
            Button::new("local", "看看本地与下载")
                .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
        )
        .action(
            Button::new("retry", "重试")
                .icon(IconName::RotateCw)
                .on_click(move |_, window, cx| retry(window, cx)),
        )
}

/// One line in place of a part of a page that could not be had.
pub fn part_failed(
    what: &'static str,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let again = Button::new("retry-part", "重试")
        .small()
        .on_click(move |_, window, cx| retry(window, cx));
    div().px(px(metrics::GUTTER)).child(
        Message::new(IconName::CircleAlert, what)
            .line()
            .action(again),
    )
}

/// A row of a page that keeps to its margins, such as its tabs.
pub fn section() -> Div {
    div().px(px(metrics::GUTTER)).pb(px(8.))
}

/// Brings up what is in a tab after another one was chosen `since` then.
pub fn come(body: Div, since: Option<Instant>, window: &mut Window, cx: &App) -> AnyElement {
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

/// A text, and what else there is to know in as many columns as fit.
pub struct Facts {
    text: SharedString,
    facts: Vec<(&'static str, AnyElement)>,
}

impl Facts {
    pub fn new(text: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            facts: Vec::new(),
        }
    }

    pub fn fact(mut self, name: &'static str, value: impl IntoElement) -> Self {
        self.facts.push((name, value.into_any_element()));
        self
    }

    pub fn draw(self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        // With at least 150 each.
        let inner = page_width(window, cx).min(px(TEXT)) - px(2. * metrics::GUTTER);
        let columns = ((inner + px(24.)) / px(174.)).max(1.) as u16;
        let theme = cx.theme();
        let facts = self.facts.into_iter().map(|(name, value)| {
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(theme.text_small)
                        .text_color(theme.text_tertiary)
                        .child(name),
                )
                .child(value)
        });
        div()
            .max_w(px(TEXT))
            .pt(px(12.))
            .pb(px(32.))
            .px(px(metrics::GUTTER))
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(
                div()
                    .line_height(relative(1.75))
                    .text_color(theme.text_secondary)
                    .child(self.text),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap_x(px(24.))
                    .gap_y(px(16.))
                    .children(facts),
            )
    }
}
