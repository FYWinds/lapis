//! The lists of the message center, and their rows.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, Entity, FontWeight, IntoElement, ListAlignment, SharedString, Stateful,
    Window, div, list, prelude::*, px, relative,
};
use gpui_base::Scrollbar;
use lapis_model::{Card, Conversation, Mention, Notice, NoticeAct, UserRef};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ContextMenu, Cover, FadingEnd, Icon, IconName, Message, Scripted as _,
    Skeleton, Spinner,
};

use super::feed::{Feed, Item, Rows};
use super::{body, chat, leave_for, open_comments, trouble};
use crate::data::scripts;
use crate::links::Target;
use crate::shell::account::{self, Act};
use crate::shell::route::Route;
use crate::text::{comments, common, messages as text};

const AVATAR: f32 = 40.;
/// The picture of an announcement.
const COVER: f32 = 40.;
/// Margins of the rows, and of what is in them.
const SIDES: f32 = 6.;
const INSET: f32 = 10.;
/// More items are requested when this many rows or fewer are below the visible
/// ones.
const AHEAD: usize = 6;

/// A feed with its place on screen.
pub struct Listing<T: Item> {
    pub feed: Entity<Feed<T>>,
    place: Rows<T::Key>,
    /// What the last row showed: whether more is being loaded, and whether that
    /// has failed.
    end: (bool, bool),
}

impl<T: Item + Clone> Listing<T> {
    pub fn new(feed: Entity<Feed<T>>) -> Self {
        Self {
            feed,
            place: Rows::new(ListAlignment::Top, 1),
            end: (false, false),
        }
    }

    /// Updates the rows after the feed has changed.
    pub fn changed(&mut self, cx: &App) {
        let feed = self.feed.read(cx);
        let keys: Vec<_> = feed.items().iter().map(Item::key).collect();
        let last = keys.len();
        self.place.set_from_top(keys);
        let end = (feed.is_loading_more(), feed.has_more_failed());
        if std::mem::replace(&mut self.end, end) != end {
            self.place.list().remeasure_items(last..last + 1);
        }
    }

    /// The list, or what is shown in its place.
    pub fn draw(
        &self,
        empty: Message,
        row: impl Fn(&T, &mut Window, &mut App) -> AnyElement + 'static,
        cx: &App,
    ) -> AnyElement {
        let feed = self.feed.read(cx);
        let load = feed.load();
        let Some(items) = load.value() else {
            let again = self.feed.clone();
            let retry =
                move |_: &mut Window, cx: &mut App| again.update(cx, |feed, cx| feed.renew(cx));
            return match load.error() {
                Some(error) => super::centered(trouble(error, retry)).into_any_element(),
                None => pending().into_any_element(),
            };
        };
        if items.is_empty() && !feed.has_more() {
            return super::centered(empty).into_any_element();
        }
        let feed = self.feed.clone();
        let rows = move |at: usize, window: &mut Window, cx: &mut App| {
            let items = feed.read(cx).items();
            let (count, item) = (items.len(), items.get(at).cloned());
            if at + AHEAD >= count {
                // The list is being laid out, so the request has to wait.
                let feed = feed.clone();
                cx.defer(move |cx| feed.update(cx, |feed, cx| feed.more(cx)));
            }
            let row = match item {
                Some(item) => row(&item, window, cx),
                None => end(&feed, cx),
            };
            div().w_full().child(row).into_any_element()
        };
        let place = self.place.list();
        let rows = list(place.clone(), rows).size_full();
        div()
            .relative()
            .size_full()
            .child(FadingEnd::new(px(16.), rows).start(px(0.), px(10.)))
            .child(Scrollbar::vertical(place))
            .into_any_element()
    }
}

/// The row after the last item.
fn end<T: Item>(feed: &Entity<Feed<T>>, cx: &mut App) -> AnyElement {
    let state = feed.read(cx);
    let theme = cx.theme();
    let line = div()
        .h(px(52.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .text_size(theme.text_small)
        .text_color(theme.text_tertiary);
    if state.is_loading_more() {
        line.child(Spinner::new(px(16.), theme.text_secondary))
            .into_any_element()
    } else if state.has_more_failed() {
        let feed = feed.clone();
        let retry = Button::new("retry-more", common::retry())
            .icon(IconName::RotateCw)
            .small()
            .on_click(move |_, _, cx| feed.update(cx, |feed, cx| feed.retry_more(cx)));
        line.child(text::more_failed())
            .child(retry)
            .into_any_element()
    } else {
        div().h(px(12.)).into_any_element()
    }
}

fn pending() -> Div {
    let row = |at: usize| {
        let width = [150., 220., 180.][at % 3];
        div()
            .h(px(60.))
            .px(px(SIDES + INSET))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(Skeleton::new().size(px(AVATAR)).rounded_full())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(Skeleton::bar(px(96.), px(11.)))
                    .child(Skeleton::bar(px(width), px(10.))),
            )
    };
    let rows = div().size_full().pt(px(4.)).overflow_hidden();
    rows.children((0..9).map(row))
}

/// The number of unread items on the accent color.
pub fn unread_mark(count: u32, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.accent)
        .text_color(theme.on_accent)
        .text_size(px(10.))
        .line_height(relative(1.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(super::shown(count))
}

/// A row with a picture on the left. `opens` is whether a click does something.
fn row(id: impl Into<gpui::ElementId>, opens: bool, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let (hover, pressed) = (theme.hover, theme.pressed);
    div()
        .id(id)
        .mx(px(SIDES))
        .px(px(INSET))
        .py(px(10.))
        .flex()
        .gap(px(12.))
        .rounded(theme.radius_md)
        .when(opens, |row| {
            row.cursor_pointer()
                .hover(move |style| style.bg(hover))
                .active(move |style| style.bg(pressed))
        })
}

/// The avatar of a user, which opens their page.
fn picture(user: &UserRef, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let id = user.id;
    div()
        .id("avatar")
        .flex_none()
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            leave_for(Route::Person(id), cx);
        })
        .child(account::avatar(user, AVATAR, window, cx))
}

/// The name of a user, which opens their page.
fn name(user: &UserRef, cx: &App) -> impl IntoElement + use<> {
    let (id, accent) = (user.id, cx.theme().accent);
    div()
        .id("name")
        .flex_none()
        .max_w_full()
        .truncate()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |style| style.text_color(accent))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            leave_for(Route::Person(id), cx);
        })
        .child(SharedString::from(user.name.clone()))
}

fn moment(at: i64, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .text_size(theme.text_caption)
        .text_color(theme.text_tertiary)
        .child(Calendar::now().moment(at))
}

/// A text by the account that another user refers to.
fn quoted(words: &Arc<str>, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .py(px(6.))
        .px(px(10.))
        .rounded(theme.radius_sm)
        .bg(theme.ink(0.05))
        .text_size(theme.text_small)
        .text_color(theme.text_on_glass)
        .child(
            div()
                .line_clamp(2)
                .text_ellipsis()
                .child(SharedString::from(words.clone())),
        )
}

/// The parts of a row, from top to bottom.
fn column() -> Div {
    div().flex_1().min_w_0().flex().flex_col().gap(px(5.))
}

/// The conversation with one user. `on_open` opens it.
pub fn conversation(
    it: &Conversation,
    on_open: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let avatar = account::avatar(&it.with, AVATAR, window, cx);
    let said = body::preview(&it.last);
    let theme = cx.theme();
    let first = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(it.with.name.clone())),
        )
        .child(moment(it.last_at, cx));
    let second = div()
        .h(px(18.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .child(said),
        )
        .children((it.unread > 0).then(|| unread_mark(it.unread, cx)));
    let row = row("conversation", true, cx)
        .items_center()
        .on_click(move |_, window, cx| on_open(window, cx))
        .child(avatar)
        .child(column().gap(px(3.)).child(first).child(second));
    let (with, unread) = (it.with.clone(), it.unread);
    let menu = move |_: &mut Window, _: &mut App| super::conversation_menu(&with, unread);
    div()
        .id(("with", it.with.id.0))
        .child(ContextMenu::new("conversation-menu", row, menu))
        .into_any_element()
}

/// A reply to the account's comment, or a text that mentions the account.
pub fn mention(it: &Mention, window: &mut Window, cx: &mut App) -> AnyElement {
    let avatar = picture(&it.author, window, cx);
    let place = (it.comment.as_ref()).map(|(_, place)| chat::place_line(place, window, cx));
    let script = scripts::sentence(&it.text, cx);
    let theme = cx.theme();
    let (hover, small, clear) = (theme.hover, theme.text_small, theme.text);
    let last = place.map(|place| {
        let answered = it
            .comment
            .clone()
            .map(|(id, _)| (id, it.author.name.clone()));
        let to = it.comment.clone().map(|(_, place)| place);
        let why = account::locked(Act::Reply, cx);
        let reply = div()
            .id("reply")
            .flex_none()
            .py(px(2.))
            .px(px(8.))
            .mr(px(-8.))
            .rounded_full()
            .text_size(small)
            .text_color(theme.text_on_glass)
            .hover(move |style| style.bg(hover).text_color(clear))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                if let Some(place) = &to {
                    open_comments(place.clone(), answered.clone(), cx);
                }
            })
            .child(comments::reply());
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(place.flex_1())
            .children(why.is_none().then_some(reply))
    });
    let words = column()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(div().min_w_0().flex().child(name(&it.author, cx)))
                .child(moment(it.written_at, cx)),
        )
        .child(
            div()
                .line_height(relative(1.5))
                .script(script)
                .child(SharedString::from(it.text.clone())),
        )
        .children(it.quoted.as_ref().map(|words| quoted(words, cx)))
        .children(last);
    let to = it.comment.clone().map(|(_, place)| place);
    let id = SharedString::from(format!("{}-{}", it.author.id.0, it.written_at));
    row(id, to.is_some(), cx)
        .when_some(to, |row, place| {
            row.on_click(move |_, _, cx| open_comments(place.clone(), None, cx))
        })
        .child(avatar)
        .child(words)
        .into_any_element()
}

/// Where a click on a notice leads.
enum Way {
    Comments(lapis_model::CommentPlace),
    Page(Route),
    Card(Target),
}

/// What a notice says after the name of the user.
struct Said {
    what: SharedString,
    /// The account's comment.
    quoted: Option<Arc<str>>,
    /// The item, or the details of an announcement.
    about: Option<Arc<str>>,
    way: Option<Way>,
}

fn said(act: &NoticeAct) -> Said {
    let about = |what: &'static str, title: &Arc<str>, route: Route| Said {
        what: what.into(),
        quoted: None,
        about: Some(title.clone()),
        way: Some(Way::Page(route)),
    };
    let only = |what: &'static str| Said {
        what: what.into(),
        quoted: None,
        about: None,
        way: None,
    };
    match act {
        NoticeAct::LikedComment { text: words, place } => Said {
            quoted: Some(words.clone()),
            way: place.clone().map(Way::Comments),
            ..only(text::liked_comment())
        },
        NoticeAct::SavedPlaylist(id, title) => {
            about(text::saved_playlist(), title, Route::Playlist(*id))
        }
        NoticeAct::SharedPlaylist(id, title) => {
            about(text::shared_playlist(), title, Route::Playlist(*id))
        }
        NoticeAct::SavedPodcast(id, title) => {
            about(text::saved_podcast(), title, Route::Podcast(*id))
        }
        NoticeAct::LikedEpisode(id, title) => {
            about(text::liked_episode(), title, Route::Episode(*id))
        }
        NoticeAct::SavedEpisode(id, title) => {
            about(text::saved_episode(), title, Route::Episode(*id))
        }
        NoticeAct::SharedEpisode(id, title) => {
            about(text::shared_episode(), title, Route::Episode(*id))
        }
        NoticeAct::LikedPost => only(text::liked_post()),
        NoticeAct::Announced(Card {
            title,
            details,
            addresses,
            ..
        }) => Said {
            what: title.clone().into(),
            quoted: None,
            about: details.clone(),
            way: Target::of(addresses).map(Way::Card),
        },
        NoticeAct::Unknown => Said {
            about: Some(text::unknown_notice().into()),
            ..only("")
        },
    }
}

/// Something that another user did, or an announcement by the service.
pub fn notice(it: &Notice, window: &mut Window, cx: &mut App) -> AnyElement {
    let Said {
        what,
        quoted: words,
        about,
        way,
    } = said(&it.act);
    let avatar = match &it.by {
        Some(user) => picture(user, window, cx).into_any_element(),
        None => sign(cx).into_any_element(),
    };
    let place = match &way {
        Some(Way::Comments(place)) => Some(chat::place_line(place, window, cx)),
        _ => None,
    };
    let is_only_official = matches!(&it.act, NoticeAct::Announced(card)
        if way.is_none() && !card.addresses.is_empty());
    let cover = match &it.act {
        NoticeAct::Announced(card) => body::cover_of(&card.cover, COVER, window, cx),
        _ => None,
    };
    let theme = cx.theme();
    let cover = cover.map(|cover| Cover::new(cover, px(COVER)).radius(theme.radius_xs));
    let about = about.map(|about| {
        div()
            .flex_1()
            .min_w_0()
            .line_clamp(3)
            .text_ellipsis()
            .text_size(theme.text_small)
            .text_color(theme.text_on_glass)
            .child(SharedString::from(about))
    });
    let column = column()
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(5.))
                        .children(it.by.as_ref().map(|user| name(user, cx)))
                        .child(div().min_w_0().max_w_full().child(what)),
                )
                .child(moment(it.at, cx).mt(px(2.))),
        )
        .children(words.as_ref().map(|words| quoted(words, cx)))
        .when(cover.is_some() || about.is_some(), |column| {
            let line = div().flex().items_center().gap(px(10.));
            column.child(line.children(cover).children(about))
        })
        .children(place)
        .children(is_only_official.then(|| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(text::only_official())
        }));
    row(("notice", it.id), way.is_some(), cx)
        .when_some(way, |row, way| {
            row.on_click(move |_, _, cx| match &way {
                Way::Comments(place) => open_comments(place.clone(), None, cx),
                Way::Page(route) => leave_for(*route, cx),
                Way::Card(target) => body::follow(target.clone(), cx),
            })
        })
        .child(avatar)
        .child(column)
        .into_any_element()
}

/// In place of the avatar if the service does not name anyone.
fn sign(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .size(px(AVATAR))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(theme.ink(0.08))
        .child(
            Icon::new(IconName::Info)
                .size(px(18.))
                .color(theme.text_secondary),
        )
}
