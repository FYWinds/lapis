//! What pages about one thing have in common: getting it, what stands there
//! when that fails, and the text about it.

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

use crate::asked::{Asked, Stale};
use crate::comments::Comments;
use crate::route::Route;
use crate::{artwork, login, navigator, words};

/// How long what is in a tab takes to come up, and from how far below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;
/// Text is not wider than this.
const TEXT: f32 = 760.;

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

/// Asks for what a page is about. It has a look whenever something came of it.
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

/// Says that what is on screen could not be brought up to date. Without a
/// network the whole window says so already.
pub fn stale(error: &Error, cx: &mut App) {
    if error.kind != ErrorKind::Offline {
        toast(cx, words::failed("没能刷新，这里是上次的内容", error));
    }
}

/// What a page says in place of content it could not get. `again` asks for it
/// once more, where that may help.
pub fn failure(error: &Error, again: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    let (icon, title, text) = match error.kind {
        ErrorKind::Offline => return offline(again).page(),
        ErrorKind::SignedOut => {
            let told = error.notice.as_ref().map(|_| words::trouble(error));
            return signed_out(told.unwrap_or_else(|| SYNCED.into()));
        }
        ErrorKind::Denied => (
            IconName::Lock,
            "没有权限查看",
            Some("对方把这里设成了只有自己可见"),
        ),
        ErrorKind::NotFound => (IconName::Inbox, "这里已经没有了", Some("它可能已经被删除")),
        _ => (IconName::CircleAlert, "没能加载出来", None),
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

/// What signing in is good for on most pages.
pub const SYNCED: &str = "登录后，你的歌单和收藏会同步过来";

/// What a page says that only an account has.
pub fn signed_out(text: impl Into<SharedString>) -> Message {
    let sign_in = Button::new("sign-in", "登录")
        .icon(IconName::User)
        .variant(ButtonVariant::Primary)
        .on_click(|_, _, cx| login::open(cx));
    Message::new(IconName::CircleUser, "登录后才能看到")
        .text(text)
        .page()
        .action(sign_in)
}

pub fn retry(again: impl Fn(&mut Window, &mut App) + 'static) -> Button {
    Button::new("retry", "重试")
        .icon(IconName::RotateCw)
        .on_click(move |_, window, cx| again(window, cx))
}

/// What stands there when the content of a page could not be had. `gone` is
/// for something the service no longer has.
pub fn trouble(
    error: &Error,
    gone: Message,
    retry: impl Fn(&mut Window, &mut App) + 'static,
) -> Message {
    if error.is_gone() {
        gone.action(back("回去")).page()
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
    Message::new(IconName::WifiOff, "没有网络")
        .text("下载好的歌和本地音乐还能听")
        .action(
            Button::new("local", "看看本地与下载")
                .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
        )
        .action(retry(again))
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

/// Who is behind it, in the header of its page. Leads to them.
pub fn owner(header: PageHeader, user: &UserRef, window: &mut Window, cx: &mut App) -> PageHeader {
    let id = user.id;
    let picture = match artwork::cover(&user.avatar, id.0, px(20.), window, cx) {
        CoverArt::Picture(picture) => Some(picture.into()),
        _ => None,
    };
    header.owner(user.name.clone(), picture, move |_, _, cx| {
        navigator::go(Route::Person(id), cx);
    })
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

/// How wide a text is that keeps to the margins of the page, of which there is
/// `room`.
fn text_width(room: Pixels) -> Pixels {
    room.min(px(TEXT)) - px(2. * metrics::GUTTER)
}

/// What people wrote about it. They are asked for when it is first shown.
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

/// A text, and what else there is to know in as many columns as fit.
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

    /// What stands between the text and the rest.
    pub fn tags(mut self, tags: impl IntoIterator<Item = Chip>) -> Self {
        self.tags.extend(tags);
        self
    }

    /// More columns, for facts that are short.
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
