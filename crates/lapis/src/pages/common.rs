//! Shared parts of the pages: loading, error messages, comments and details.

use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, Pixels, SharedString,
    Window, div, prelude::*, px, relative,
};
use lapis_model::{Error, ErrorKind, Thread, UserRef};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Chip, CoverArt, IconName, Message, PageHeader, metrics,
    motion, page_width, toast,
};

use crate::comments::Comments;
use crate::data::artwork;
use crate::data::asked::{Asked, Stale};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::{login, text, words};

/// Duration of the animation of new tab content, and the distance in pixels
/// it moves up by.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;
/// Maximum width of text.
const TEXT: f32 = 760.;

/// Requests the content of a page. `look` is called whenever the state of the
/// request changes.
pub fn ask<P: 'static, T: Clone + Send + 'static>(
    make: impl FnOnce(&mut Context<Asked<T>>) -> Asked<T>,
    look: fn(&mut P, &mut Context<P>),
    cx: &mut Context<P>,
) -> Entity<Asked<T>> {
    let asked = cx.new(make);
    cx.observe(&asked, move |page, _, cx| look(page, cx))
        .detach();
    cx.subscribe(&asked, |_, _, Stale(error), cx| stale(error, cx))
        .detach();
    asked
}

/// Shows a toast that the content on screen could not be refreshed. Skipped
/// when offline, because the window already shows that.
pub fn stale(error: &Error, cx: &mut App) {
    if error.kind != ErrorKind::Offline {
        toast(cx, words::failed(text::pages::not_renewed(), error));
    }
}

/// The message shown when content failed to load. `again` repeats the request
/// and is only offered for errors where a retry may help.
pub fn failure(error: &Error, again: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title, text) = match error.kind {
        ErrorKind::Offline => return offline(again).page(),
        ErrorKind::SignedOut => {
            let told = error.notice.as_ref().map(|_| words::trouble(error));
            return signed_out(told.unwrap_or_else(|| synced().into()));
        }
        ErrorKind::Denied => (
            IconName::Lock,
            text::pages::denied(),
            Some(text::pages::denied_hint()),
        ),
        ErrorKind::NotFound => (
            IconName::Inbox,
            text::pages::gone(),
            Some(text::pages::gone_hint()),
        ),
        _ => (IconName::CircleAlert, text::common::not_loaded(), None),
    };
    let text = match text.filter(|_| error.notice.is_none()) {
        Some(text) => text.into(),
        None => words::trouble(error),
    };
    let message = Message::new(icon, title).text(text).page();
    match error.kind {
        ErrorKind::Denied | ErrorKind::NotFound => message,
        _ => message.action(retry(again)),
    }
}

/// The default hint for pages that require signing in.
pub fn synced() -> &'static str {
    text::pages::account_only_hint()
}

/// The message on pages that require signing in.
pub fn signed_out(text: impl Into<SharedString>) -> Message {
    let sign_in = Button::new("sign-in", text::common::sign_in())
        .icon(IconName::User)
        .variant(ButtonVariant::Primary)
        .on_click(|_, _, cx| login::open(cx));
    Message::new(IconName::CircleUser, text::pages::account_only())
        .text(text)
        .page()
        .action(sign_in)
}

pub fn retry(again: impl Fn(&mut Window, &mut App) + 'static) -> Button {
    Button::new("retry", text::common::retry())
        .icon(IconName::RotateCw)
        .on_click(move |_, window, cx| again(window, cx))
}

/// The message shown when the content of a page failed to load. `gone` is used
/// if the item no longer exists on the service.
pub fn trouble(
    error: &Error,
    gone: Message,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Message {
    if error.is_gone() {
        gone.action(back(text::pages::gone_back())).page()
    } else {
        failure(error, retry)
    }
}

pub fn back(label: &'static str) -> Button {
    Button::new("back", label).on_click(|_, _, cx| {
        if let Some(navigator) = navigator::installed(cx) {
            navigator.update(cx, |it, cx| it.go_back(cx));
        }
    })
}

fn offline(again: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    Message::new(IconName::WifiOff, text::common::no_network())
        .text(text::pages::offline_hint())
        .action(
            Button::new("local", text::pages::see_local())
                .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
        )
        .action(retry(again))
}

/// Adds the owner to a page header, with a link to their page.
pub fn owner(header: PageHeader, user: &UserRef, window: &mut Window, cx: &mut App) -> PageHeader {
    let id = user.id;
    let picture = match artwork::cover(&user.avatar, id.0, px(20.), window, cx) {
        CoverArt::Picture { image, .. } => Some(image.into()),
        _ => None,
    };
    header.owner(user.name.clone(), picture, move |_, _, cx| {
        navigator::go(Route::Person(id), cx);
    })
}

/// A row with the page margins, such as the tabs.
pub fn section() -> Div {
    div().px(px(metrics::GUTTER)).pb(px(8.))
}

/// Animates the content of a tab that was selected at `since`.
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

/// The width of text inside the page margins, for a page that is `room` wide.
fn text_width(room: Pixels) -> Pixels {
    room.min(px(TEXT)) - px(2. * metrics::GUTTER)
}

/// The comments of a page. They are requested when they are first shown.
pub fn comments<P: 'static>(
    kept: &mut Option<Entity<Comments>>,
    thread: Thread,
    room: Pixels,
    window: &mut Window,
    cx: &mut Context<P>,
) -> Div {
    let comments = kept
        .get_or_insert_with(|| {
            let comments = cx.new(|cx| Comments::new(thread, window, cx));
            cx.observe(&comments, |_, _, cx| cx.notify()).detach();
            comments
        })
        .clone();
    let width = text_width(room);
    comments.update(cx, |comments, _| comments.set_width(width));
    div()
        .max_w(px(TEXT))
        .pt(px(4.))
        .px(px(metrics::GUTTER))
        .child(comments)
}

/// A text followed by a list of facts, in as many columns as fit.
pub struct Facts {
    text: Option<SharedString>,
    tags: Vec<Chip>,
    facts: Vec<(&'static str, AnyElement)>,
    is_dense: bool,
}

impl Facts {
    pub fn new(text: Option<SharedString>) -> Self {
        Self {
            text,
            tags: Vec::new(),
            facts: Vec::new(),
            is_dense: false,
        }
    }

    /// Adds chips between the text and the facts.
    pub fn tags(mut self, tags: impl IntoIterator<Item = Chip>) -> Self {
        self.tags.extend(tags);
        self
    }

    /// Uses more columns, for short facts.
    pub fn dense(mut self) -> Self {
        self.is_dense = true;
        self
    }

    pub fn fact(mut self, name: &'static str, value: impl IntoElement) -> Self {
        self.facts.push((name, value.into_any_element()));
        self
    }

    pub fn draw(self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let (least, gap) = if self.is_dense {
            (120., 18.)
        } else {
            (150., 22.)
        };
        let columns =
            ((text_width(page_width(window, cx)) + px(24.)) / px(least + 24.)).max(1.) as u16;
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
            .gap(px(gap))
            .children(self.text.map(|text| {
                div()
                    .line_height(relative(1.75))
                    .text_color(theme.text_secondary)
                    .child(text)
            }))
            .children(
                (!self.tags.is_empty())
                    .then(|| div().flex().flex_wrap().gap(px(8.)).children(self.tags)),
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
