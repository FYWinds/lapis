//! The dialog that sends an item to other users as a private message.

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, Render, SharedString,
    Subscription, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use gpui_base::Scrollbar;
use lapis_find::Query;
use lapis_model::{Conversation, Episode, Person, Shared, Song, UserId, UserRef};
use lapis_store::CacheKey;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, Dialog, Ground, Grounded as _, IconName,
    InputState, MenuItem, Message, Skeleton, TextField, Toast, ToastTone, Wording, toast,
};

use super::body::Tile;
use super::feed::Feed;
use super::{MessagesPanel, trouble, with_panel};
use crate::data::artwork;
use crate::data::asked::Asked;
use crate::dialogs;
use crate::search;
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::{installed, navigator};
use crate::text::{comments, common, messages as text};
use crate::things::{Kind, Thing, cards, episodes, song_marks};
use crate::words::failed;

/// Maximum length of the text, in UTF-16 code units.
const LONGEST: usize = 200;
const ROW: f32 = 44.;
/// The height of the list, and of everything else in the dialog with the margin
/// around it. In a low window the list is lower.
const LIST: f32 = 6. * ROW;
const OTHERS: f32 = 420.;
const COVER: f32 = 44.;

/// An item as the dialog shows it.
#[derive(Clone)]
pub struct Parcel {
    item: Shared,
    title: Wording,
    line: String,
    look: Look,
}

#[derive(Clone)]
enum Look {
    Song(Arc<Song>),
    Episode(Arc<Episode>),
    Thing(Thing),
}

impl Parcel {
    pub fn song(song: &Arc<Song>, cx: &App) -> Self {
        Self {
            item: Shared::Song(song.id),
            title: song_marks::title(song, cx),
            line: song_marks::names(&song.artists).to_string(),
            look: Look::Song(song.clone()),
        }
    }

    pub fn episode(episode: &Arc<Episode>) -> Self {
        Self {
            item: Shared::Episode(episode.id),
            title: episode.title.clone().into(),
            line: episodes::of_podcast(episode),
            look: Look::Episode(episode.clone()),
        }
    }

    /// `None` if it cannot be sent.
    pub fn of(thing: &Thing, cx: &App) -> Option<Self> {
        let (item, line) = match thing.kind {
            Kind::Playlist(id) | Kind::Chart(id) => (Shared::Playlist(id), common::playlist()),
            Kind::Album(id) => (Shared::Album(id), common::album()),
            Kind::Artist(id) => (Shared::Artist(id), common::artist()),
            Kind::Podcast(id) => (Shared::Podcast(id), common::podcast()),
            Kind::Person(_) | Kind::Daily => return None,
        };
        Some(Self {
            item,
            title: thing.name(cx),
            line: line.to_owned(),
            look: Look::Thing(thing.clone()),
        })
    }

    fn tile(&self, window: &mut Window, cx: &mut App) -> Tile {
        let side = px(COVER);
        let is_round = matches!(self.item, Shared::Artist(_));
        let art = match &self.look {
            Look::Song(song) => {
                let (album, seed) = (&song.album, artwork::seed(&song.album));
                artwork::cover(&album.artwork, seed, side, window, cx)
            }
            Look::Episode(episode) => episodes::art(episodes::picture(episode), side, window, cx),
            Look::Thing(thing) => cards::art(thing, side, window, cx),
        };
        Tile::new("parcel", self.title.clone())
            .art(art, is_round, cx)
            .line(self.line.clone())
    }
}

/// The menu item that opens the dialog.
pub fn item(parcel: Parcel, cx: &App) -> MenuItem {
    let item = MenuItem::new(text::share()).icon(IconName::Send);
    account::needs_account(item, cx).on_select(move |_, cx| open(parcel.clone(), cx))
}

fn open(parcel: Parcel, cx: &mut App) {
    if account::locked(Act::Message, cx).is_some() {
        return;
    }
    navigator::in_window(cx, move |window, cx| {
        let Some(panel) = installed::get::<MessagesPanel>(cx) else {
            return;
        };
        let share = cx.new(|cx| Share::new(parcel, &panel, window, cx));
        dialogs::show_share(share, cx);
    });
}

/// A row of the list of users.
enum Row {
    Heading(&'static str),
    User(UserRef),
}

pub struct Share {
    parcel: Parcel,
    is_open: bool,
    is_sending: bool,
    find: Entity<InputState>,
    query: Query,
    words: Entity<InputState>,
    conversations: Entity<Feed<Conversation>>,
    /// The users that the account has written to, as far as it is known.
    written: HashSet<UserId>,
    followed: Entity<Asked<Vec<Person>>>,
    /// In the order they were chosen.
    chosen: Vec<UserRef>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
    _watching: [Subscription; 4],
}

impl Share {
    fn new(
        parcel: Parcel,
        panel: &Entity<MessagesPanel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let me = (services(cx).library.read(cx).user()).map_or(UserId(0), |me| me.user.id);
        let key = move || CacheKey::user_follows(me);
        let followed = cx.new(|cx| Asked::new(key, move |it| it.followed_users(me), cx));
        let panel = panel.read(cx);
        let written = panel.written_to(cx);
        let conversations = panel.conversations.feed.clone();
        conversations.update(cx, |feed, cx| {
            if feed.load().value().is_none() && !feed.load().is_loading() {
                feed.renew(cx);
            }
        });
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(text::share_search()));
        let words = cx.new(|cx| InputState::new(window, cx).placeholder(text::share_write()));
        words.update(cx, |words, cx| {
            words.set_validator(|text, _| text.encode_utf16().count() <= LONGEST, cx);
        });
        let mut this = Self {
            parcel,
            is_open: true,
            is_sending: false,
            _watching: [
                cx.observe(&find, |this, find, cx| {
                    let Some(words) = search::typed(find.read(cx)) else {
                        return;
                    };
                    this.query = Query::new(&words);
                    this.arrange(cx);
                    this.scroll.scroll_to_item(0, gpui::ScrollStrategy::Top);
                }),
                cx.observe(&words, |_, _, cx| cx.notify()),
                cx.observe(&conversations, |this, _, cx| this.arrange(cx)),
                cx.observe(&followed, |this, _, cx| this.arrange(cx)),
            ],
            find,
            query: Query::new(""),
            words,
            conversations,
            written,
            followed,
            chosen: Vec::new(),
            rows: Vec::new(),
            scroll: UniformListScrollHandle::new(),
        };
        this.arrange(cx);
        this
    }

    /// Updates the rows: the users of recent conversations, then all others that
    /// the account follows.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        if !self.is_open {
            return;
        }
        let fits = |user: &&UserRef| self.query.is_in([&*user.name]);
        let followed = self
            .followed
            .read(cx)
            .value()
            .map_or(&[][..], Vec::as_slice);
        let ids: HashSet<_> = followed.iter().map(|it| it.user.id).collect();
        let recent = self
            .conversations
            .read(cx)
            .items()
            .iter()
            .map(|it| &it.with);
        let recent = recent.filter(|it| ids.contains(&it.id) || self.written.contains(&it.id));
        let recent: Vec<_> = recent.collect();
        let known: HashSet<_> = recent.iter().map(|it| it.id).collect();
        let others = followed.iter().map(|it| &it.user);
        let others = others.filter(|it| !known.contains(&it.id));

        let mut rows = Vec::new();
        let mut add = |heading: &'static str, users: Vec<&UserRef>| {
            if !users.is_empty() {
                rows.push(Row::Heading(heading));
                rows.extend(users.into_iter().cloned().map(Row::User));
            }
        };
        add(
            text::share_recent(),
            recent.into_iter().filter(fits).collect(),
        );
        add(text::share_followed(), others.filter(fits).collect());
        self.rows = rows;
        cx.notify();
    }

    fn toggle(&mut self, user: &UserRef, cx: &mut Context<Self>) {
        if self.is_sending {
            return;
        }
        match self.chosen.iter().position(|it| it.id == user.id) {
            Some(at) => drop(self.chosen.remove(at)),
            None => self.chosen.push(user.clone()),
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(first) = self.chosen.first().cloned() else {
            return;
        };
        if std::mem::replace(&mut self.is_sending, true) {
            return;
        }
        cx.notify();
        let item = self.parcel.item;
        let to: Vec<_> = self.chosen.iter().map(|it| it.id).collect();
        let words: Arc<str> = self.words.read(cx).value().trim().into();
        let answer = services(cx).ask(|it| it.share(item, to.clone(), words));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.is_sending = false;
                match answer {
                    Ok(()) => {
                        this.close(cx);
                        let said = match to.len() {
                            1 => text::shared(&first.name),
                            count => text::shared_several(&first.name, count),
                        };
                        toast(cx, Toast::new(said).tone(ToastTone::Success));
                        with_panel(cx, move |panel, _, cx| panel.sent_to(&to, cx));
                    }
                    // The dialog stays open so that the user can try again.
                    Err(error) => toast(cx, failed(comments::not_sent(), &error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Rendering.

    fn row(&self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let line = div().h(px(ROW)).w_full();
        let user = match self.rows.get(at) {
            Some(Row::User(user)) => user.clone(),
            Some(Row::Heading(heading)) => {
                let theme = cx.theme();
                return line
                    .px(px(10.))
                    .pb(px(6.))
                    .flex()
                    .items_end()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(*heading)
                    .into_any_element();
            }
            None => return line.into_any_element(),
        };
        let is_chosen = self.chosen.iter().any(|it| it.id == user.id);
        let avatar = account::avatar(&user, 30., window, cx);
        let (clicked, checked) = (user.clone(), user.clone());
        let this = cx.entity().downgrade();
        let theme = cx.theme();
        line.id(("user", user.id.0))
            .relative()
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .ground(Ground::new(theme.radius_md).hover(theme.hover))
            .child(
                Checkbox::new("chosen", is_chosen).on_change(move |_, _, cx| {
                    let _ = this.update(cx, |this, cx| this.toggle(&checked, cx));
                }),
            )
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(SharedString::from(user.name.clone())),
            )
            // Takes the clicks of the whole row, also those on the checkbox.
            .child(
                div()
                    .id("row")
                    .absolute()
                    .inset_0()
                    .cursor_pointer()
                    .block_mouse_except_scroll()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&clicked, cx))),
            )
            .into_any_element()
    }

    fn users(&self, cx: &mut Context<Self>) -> AnyElement {
        if !self.rows.is_empty() {
            let rows = cx.processor(|this, range: std::ops::Range<usize>, window, cx| {
                range.map(|at| this.row(at, window, cx)).collect()
            });
            let rows = uniform_list("users", self.rows.len(), rows)
                .size_full()
                .track_scroll(&self.scroll);
            return div()
                .relative()
                .size_full()
                .child(rows)
                .child(Scrollbar::vertical(&self.scroll))
                .into_any_element();
        }
        let load = self.followed.read(cx).load();
        if load.value().is_none() {
            if let Some(error) = load.error() {
                let followed = self.followed.clone();
                let retry = move |_: &mut Window, cx: &mut App| {
                    followed.update(cx, |followed, cx| followed.again(cx));
                };
                return super::centered(trouble(error, retry)).into_any_element();
            }
            return Self::pending().into_any_element();
        }
        let is_searching = !self.query.is_empty();
        let message = if is_searching {
            Message::new(IconName::Search, common::nothing_found())
        } else {
            Message::new(IconName::Users, text::share_nobody()).text(text::share_nobody_hint())
        };
        super::centered(message).into_any_element()
    }

    fn pending() -> Div {
        let row = |at: usize| {
            div()
                .h(px(ROW))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Skeleton::new().size(px(17.)).rounded(px(5.)))
                .child(Skeleton::new().size(px(30.)).rounded_full())
                .child(Skeleton::bar(px([120., 84., 150.][at % 3]), px(11.)))
        };
        div().children((0..6).map(row))
    }
}

impl Render for Share {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tile = self.parcel.tile(window, cx).draw(cx);
        let users = self.users(cx);
        let send = match self.chosen.len() {
            _ if self.is_sending => comments::sending().into(),
            0 | 1 => comments::send().into(),
            count => SharedString::from(text::share_send(count)),
        };
        let room = window.viewport_size().height.as_f32() - OTHERS;
        let height = room.clamp(3. * ROW, LIST);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(tile)
            .child(
                TextField::new("find", &self.find)
                    .icon(IconName::Search)
                    .clears(),
            )
            .child(div().h(px(height)).mt(px(-10.)).mx(px(-10.)).child(users))
            .child(TextField::new("words", &self.words));
        let this = cx.entity();
        Dialog::new("share", self.is_open)
            .title(text::share())
            .width(px(420.))
            .begin_with(&self.find, cx)
            .child(body)
            .button(
                Button::new("cancel", common::cancel())
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            )
            .button(
                Button::new("send", send)
                    .variant(ButtonVariant::Primary)
                    .disabled(self.chosen.is_empty() || self.is_sending)
                    .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
            )
            .on_close(move |_, cx| this.update(cx, |this, cx| this.close(cx)))
    }
}
