//! The conversation with one user.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, ClickEvent, Context, Div, Entity, EventEmitter,
    Focusable as _, FontWeight, ImageSource, IntoElement, KeyDownEvent, ListAlignment, ObjectFit,
    Render, SharedString, Size, Subscription, Window, div, img, list, prelude::*, px, relative,
};
use gpui_base::Scrollbar;
use lapis_model::{
    Attachment, CommentPlace, MessageBody, Picture, PrivateMessage, SharedComment, UserRef,
};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Cover, FadingEnd, Icon, IconName, InputState,
    Menu, MenuItem, Message, Skeleton, Spinner, clipboard, clock, open_menu, toast,
};

use super::body::{self, CARD, cover_of, note, words};
use super::feed::{Feed, Rows};
use super::outbox::{Outbox, Outgoing, State};
use super::shots::{Seen, Shots};
use super::{open_comments, trouble};
use crate::app::outside;
use crate::comments::writing_field;
use crate::links::Target;
use crate::services::services;
use crate::shell::account;
use crate::shell::route::Route;
use crate::text::{comments, common, messages as text};
use crate::words::failed;

/// Maximum length of a message, in UTF-16 code units.
const LONGEST: usize = 1_000;
/// A line with the time separates messages that are further apart, in
/// milliseconds.
const PAUSE: i64 = 10 * 60 * 1_000;
/// Older messages are requested when this many rows or fewer are above the
/// visible ones.
const AHEAD: usize = 6;
const SIDES: f32 = 14.;
const AVATAR: f32 = 28.;
const GAP: f32 = 8.;
/// Maximum width of a text.
const TEXT: f32 = 276.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Message(u64),
    Outgoing(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Row {
    key: Key,
    /// Its position in the list of messages, or in the outbox.
    index: usize,
    is_mine: bool,
    /// Whether the time is shown above it.
    has_time: bool,
    /// Whether it is the first of several from the same person.
    is_first: bool,
}

/// The rows of the conversation, oldest first. The time is always shown above
/// the messages in `timed`.
fn rows(messages: &[PrivateMessage], outgoing: &[Outgoing], timed: &HashSet<u64>) -> Vec<Row> {
    let messages = messages.iter().enumerate().rev();
    let messages =
        messages.map(|(index, it)| (Key::Message(it.id.0), index, it.is_mine, it.sent_at));
    let outgoing = outgoing.iter().enumerate();
    let outgoing = outgoing.map(|(index, it)| (Key::Outgoing(it.number), index, true, it.at));
    let mut before: Option<(bool, i64)> = None;
    let rows = messages.chain(outgoing).map(|(key, index, is_mine, at)| {
        let has_time = before.is_none_or(|(_, before)| at - before > PAUSE)
            || matches!(key, Key::Message(id) if timed.contains(&id));
        let is_first = has_time || before.is_none_or(|(was_mine, _)| was_mine != is_mine);
        before = Some((is_mine, at));
        Row {
            key,
            index,
            is_mine,
            has_time,
            is_first,
        }
    });
    rows.collect()
}

pub enum ChatEvent {
    /// The user has sent a message.
    Sent,
    /// A message has arrived while the conversation was already loaded.
    Came,
}

pub struct Chat {
    with: UserRef,
    messages: Entity<Feed<PrivateMessage>>,
    /// When the newest messages were last requested.
    asked_at: Instant,
    /// Whether to request them once nothing is being sent.
    is_due: bool,
    /// The number of first pages that `outbox` knows about.
    renewals: usize,
    outbox: Outbox,
    /// Keeps the draft while the conversation is not shown.
    input: Entity<InputState>,
    rows: Vec<Row>,
    place: Rows<Key>,
    /// Messages that were at the top when older ones were added above them.
    /// Without the time their content would move.
    timed: HashSet<u64>,
    /// The newest message of the other user.
    newest: Option<u64>,
    shots: Shots,
    _watching: [Subscription; 2],
}

impl EventEmitter<ChatEvent> for Chat {}

impl Chat {
    pub fn new(with: UserRef, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = with.id;
        let messages = Feed::new(move |it, from| it.private_messages(id, from));
        Self::of(with, messages, window, cx)
    }

    fn of(
        with: UserRef,
        messages: Feed<PrivateMessage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let messages = cx.new(|_| messages);
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(text::write()));
        input.update(cx, |input, cx| {
            input.set_validator(|text, _| text.encode_utf16().count() <= LONGEST, cx);
        });
        Self {
            _watching: [
                cx.observe(&messages, |this, _, cx| this.changed(cx)),
                cx.observe(&input, |_, _, cx| cx.notify()),
            ],
            with,
            messages,
            asked_at: Instant::now(),
            is_due: false,
            renewals: 0,
            outbox: Outbox::default(),
            input,
            rows: Vec::new(),
            place: Rows::new(ListAlignment::Bottom, 0),
            timed: HashSet::new(),
            newest: None,
            shots: Shots::default(),
        }
    }

    pub fn with(&self) -> &UserRef {
        &self.with
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.focus_handle(cx).focus(window, cx);
    }

    /// Whether the account has written to this user, as far as it is known.
    pub fn has_written(&self, cx: &App) -> bool {
        let messages = self.messages.read(cx).items();
        !self.outbox.all().is_empty() || messages.iter().any(|it| it.is_mine)
    }

    /// Requests the newest messages. If a message is being sent, this waits for
    /// it, because they may or may not include it.
    pub fn renew(&mut self, cx: &mut Context<Self>) {
        self.is_due = self.outbox.is_sending();
        if !self.is_due {
            self.asked_at = Instant::now();
            self.messages.update(cx, |messages, cx| messages.renew(cx));
        }
    }

    /// Like [`Self::renew`], unless that was less than `pause` ago.
    pub fn renew_after(&mut self, pause: Duration, cx: &mut Context<Self>) {
        if self.asked_at.elapsed() >= pause {
            self.renew(cx);
        }
    }

    /// Frees the pictures, once the conversation is no longer on screen.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.shots.clear(cx);
    }

    /// Updates the rows after the messages have changed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let messages = self.messages.read(cx);
        if std::mem::replace(&mut self.renewals, messages.renewals()) != messages.renewals() {
            self.outbox.renewed();
        }
        let theirs = messages.items().iter().find(|it| !it.is_mine);
        let newest = theirs.map(|it| it.id.0);
        let had_any = !self.rows.is_empty();
        if self.newest.replace(newest.unwrap_or_default()) != newest && had_any && newest.is_some()
        {
            cx.emit(ChatEvent::Came);
        }
        self.arrange(cx);
    }

    fn arrange(&mut self, cx: &mut Context<Self>) {
        let messages = self.messages.read(cx).items();
        let make = |timed: &HashSet<u64>| rows(messages, self.outbox.all(), timed);
        let mut rows = make(&self.timed);
        let is_at_top = self.place.list().logical_scroll_top().item_ix == 0;
        if is_at_top
            && let (Some(top), Some(first)) = (self.rows.first(), rows.first())
            && top.key != first.key
            && let Key::Message(id) = top.key
        {
            self.timed.insert(id);
            rows = make(&self.timed);
        }
        self.place.set(rows.iter().map(|row| row.key).collect());
        // The height depends on the row before.
        let before: HashMap<_, _> = (self.rows.iter())
            .map(|row| (row.key, (row.has_time, row.is_first)))
            .collect();
        for (at, row) in rows.iter().enumerate() {
            let look = (row.has_time, row.is_first);
            if before.get(&row.key).is_some_and(|before| *before != look) {
                self.place.list().remeasure_items(at..at + 1);
            }
        }
        self.rows = rows;
        cx.notify();
    }

    // Sending.

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text: Arc<str> = self.input.read(cx).value().trim().into();
        if text.is_empty() {
            return;
        }
        let input = self.input.clone();
        input.update(cx, |input, cx| input.set_value("", window, cx));
        self.send_text(text, cx);
    }

    fn send_text(&mut self, text: Arc<str>, cx: &mut Context<Self>) {
        // A page from before does not include the message, and would remove it.
        self.is_due |= self.messages.update(cx, Feed::stop_renewing);
        let to = self.with.id;
        let number = self.outbox.add(text.clone(), clock::now().as_millisecond());
        self.arrange(cx);
        self.place.list().scroll_to_end();
        let answer = services(cx).ask(|it| it.send_message(to, text));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let messages = this.messages.clone();
                match answer {
                    Ok(Some(message)) if messages.read(cx).load().value().is_some() => {
                        this.outbox.remove(number);
                        messages.update(cx, |messages, cx| {
                            messages.change(|all| add(all, message), cx);
                        });
                        cx.emit(ChatEvent::Sent);
                    }
                    Ok(_) => {
                        this.outbox.set(number, State::Accepted);
                        this.is_due = true;
                        cx.emit(ChatEvent::Sent);
                    }
                    Err(error) => {
                        this.outbox.set(number, State::Failed);
                        toast(cx, failed(comments::not_sent(), &error));
                    }
                }
                if this.is_due {
                    this.renew(cx);
                }
                this.arrange(cx);
            });
        })
        .detach();
    }

    fn send_again(&mut self, number: u64, cx: &mut Context<Self>) {
        if let Some(text) = self.outbox.take_failed(number) {
            self.send_text(text, cx);
        }
    }

    fn drop_failed(&mut self, number: u64, cx: &mut Context<Self>) {
        self.outbox.remove(number);
        self.arrange(cx);
    }

    // Rendering.

    fn row(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if at < AHEAD {
            // The list is being laid out, so the request has to wait.
            let messages = self.messages.clone();
            cx.defer(move |cx| messages.update(cx, |messages, cx| messages.more(cx)));
        }
        let Some(row) = self.rows.get(at).copied() else {
            return div().into_any_element();
        };
        let (sent_at, content) = match row.key {
            Key::Message(_) => {
                let message = self.messages.read(cx).items().get(row.index).cloned();
                let Some(message) = message else {
                    return div().into_any_element();
                };
                let content = self.body(&message.body, row.is_mine, window, cx);
                (message.sent_at, content)
            }
            Key::Outgoing(_) => {
                let Some(outgoing) = self.outbox.all().get(row.index).cloned() else {
                    return div().into_any_element();
                };
                (outgoing.at, Self::outgoing(&outgoing, cx))
            }
        };
        let avatar = (!row.is_mine && row.is_first).then(|| {
            let id = self.with.id;
            div()
                .id("avatar")
                .cursor_pointer()
                .on_click(move |_, _, cx| super::leave_for(Route::Person(id), cx))
                .child(account::avatar(&self.with, AVATAR, window, cx))
        });
        let theme = cx.theme();
        let time = row.has_time.then(|| {
            div()
                .pt(px(14.))
                .pb(px(4.))
                .text_center()
                .text_size(theme.text_caption)
                .text_color(theme.text_tertiary)
                .child(Calendar::now().day_and_time(sent_at))
        });
        let side = (!row.is_mine).then(|| div().flex_none().w(px(AVATAR)).children(avatar));
        let line = div()
            .pt(px(if row.is_first { 10. } else { 3. }))
            .flex()
            .gap(px(GAP))
            .when(row.is_mine, |line| line.justify_end())
            .children(side)
            .child(content);
        let is_last = at + 1 == self.rows.len();
        div()
            .id(match row.key {
                Key::Message(id) => ("message", id),
                Key::Outgoing(number) => ("outgoing", number),
            })
            .w_full()
            .px(px(SIDES))
            .when(is_last, |row| row.pb(px(14.)))
            .children(time)
            .child(line)
            .into_any_element()
    }

    /// The content of a message, from top to bottom.
    fn body(
        &mut self,
        body: &MessageBody,
        is_mine: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let bubble = (body.text.as_ref()).map(|said| bubble(said, is_mine, cx));
        let card = body.attachment.as_ref().map(|it| match it {
            Attachment::Picture(picture) => self.picture(picture, window, cx),
            Attachment::Comment(comment) => shared_comment(comment, window, cx),
            other => body::card(other, window, cx).unwrap_or_else(|| div().into_any_element()),
        });
        let card = card.map(|card| match body.attachment {
            Some(Attachment::Picture(_) | Attachment::Unknown) => div().child(card),
            _ => div().w(px(CARD)).child(card),
        });
        let is_empty = bubble.is_none() && card.is_none();
        let theme = cx.theme();
        let remark = body.remark.clone().map(|remark| {
            div()
                .max_w(px(TEXT))
                .text_size(theme.text_caption)
                .text_color(theme.text_tertiary)
                .child(SharedString::from(remark))
        });
        column(is_mine)
            .children(bubble)
            .children(card)
            .children(is_empty.then(|| note(text::unknown(), cx)))
            .children(remark)
    }

    fn picture(
        &mut self,
        picture: &Picture,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut shots = std::mem::take(&mut self.shots);
        let loaded = |this: &mut Self, cx: &mut Context<Self>| {
            // Pictures of unknown size are now higher or lower.
            let count = this.rows.len();
            this.place.list().remeasure_items(0..count);
            cx.notify();
        };
        let (seen, Size { width, height }) = shots.get(
            picture,
            window.scale_factor(),
            |this: &mut Self| &mut this.shots,
            loaded,
            cx,
        );
        self.shots = shots;
        let theme = cx.theme();
        let radius = theme.radius_lg;
        let frame = div()
            .id("picture")
            .relative()
            .w(width)
            .h(height)
            .rounded(radius)
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        let frame = match seen {
            Seen::Loading => frame.child(Skeleton::new().size_full()),
            Seen::Ready(image) => frame.child(
                img(ImageSource::Render(image))
                    .size_full()
                    .rounded(radius)
                    .object_fit(ObjectFit::Cover),
            ),
            Seen::Failed => frame.bg(theme.ink(0.06)).child(
                Icon::new(IconName::Image)
                    .size(px(22.))
                    .color(theme.text_tertiary),
            ),
        };
        let original = [picture.original.clone()];
        let Some(Target::Web(address)) = Target::of(&original) else {
            return frame.into_any_element();
        };
        frame
            .cursor_pointer()
            .on_click(move |_, _, cx| outside::open_page(&address, cx))
            .into_any_element()
    }

    /// A message that the service has not returned yet.
    fn outgoing(outgoing: &Outgoing, cx: &mut Context<Self>) -> Div {
        let number = outgoing.number;
        let bubble = bubble(&outgoing.text, true, cx);
        let theme = cx.theme();
        let line = div().flex().items_center().gap(px(GAP));
        match outgoing.state {
            State::Accepted => column(true).child(bubble),
            State::Sending => column(true).child(
                line.child(Spinner::new(px(14.), theme.text_tertiary))
                    .child(bubble),
            ),
            State::Failed => {
                let this = cx.entity().downgrade();
                let menu = move |_: &mut Window, _: &mut App| {
                    let (again, gone) = (this.clone(), this.clone());
                    Menu::new()
                        .item(
                            MenuItem::new(text::send_again())
                                .icon(IconName::RotateCw)
                                .on_select(move |_, cx| {
                                    let _ = again.update(cx, |it, cx| it.send_again(number, cx));
                                }),
                        )
                        .item(
                            MenuItem::new(common::delete())
                                .icon(IconName::Trash)
                                .danger()
                                .on_select(move |_, cx| {
                                    let _ = gone.update(cx, |it, cx| it.drop_failed(number, cx));
                                }),
                        )
                };
                let line = line
                    .child(
                        Icon::new(IconName::CircleAlert)
                            .size(px(16.))
                            .color(theme.danger),
                    )
                    .child(bubble);
                let failed = div()
                    .id("failed")
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(3.))
                    .cursor_pointer()
                    .on_click(move |event: &ClickEvent, window, cx| {
                        let at = Bounds::new(event.position(), Size::default());
                        open_menu("failed-menu", at, menu.clone(), window, cx);
                    })
                    .child(line)
                    .child(
                        div()
                            .text_size(theme.text_caption)
                            .text_color(theme.danger)
                            .child(comments::not_sent()),
                    );
                column(true).child(failed)
            }
        }
    }

    fn pending() -> Div {
        const BUBBLES: [(bool, f32); 6] = [
            (false, 180.),
            (false, 120.),
            (true, 150.),
            (false, 220.),
            (true, 90.),
            (true, 200.),
        ];
        let bubble = |(is_mine, width): (bool, f32)| {
            let bubble = Skeleton::new().w(px(width)).h(px(34.)).rounded(px(12.));
            div()
                .flex()
                .when(is_mine, |line| line.justify_end())
                .child(bubble)
        };
        div()
            .size_full()
            .p(px(SIDES))
            .flex()
            .flex_col()
            .justify_end()
            .gap(px(12.))
            .children(BUBBLES.map(bubble))
    }

    /// The state of the request for older messages, over the top of the list.
    fn older(&self, cx: &Context<Self>) -> Option<Div> {
        let messages = self.messages.read(cx);
        let (is_loading, has_failed) = (messages.is_loading_more(), messages.has_more_failed());
        let is_near = self.place.list().logical_scroll_top().item_ix < AHEAD;
        if !is_near || !(is_loading || has_failed) {
            return None;
        }
        let theme = cx.theme();
        let feed = self.messages.clone();
        let state = if has_failed {
            Button::new("older", common::retry())
                .icon(IconName::RotateCw)
                .small()
                .round()
                .on_click(move |_, _, cx| feed.update(cx, |feed, cx| feed.retry_more(cx)))
                .into_any_element()
        } else {
            Spinner::new(px(16.), theme.text_secondary).into_any_element()
        };
        let state = div()
            .rounded_full()
            .bg(theme.floating)
            .p(px(4.))
            .child(state);
        Some(
            div()
                .absolute()
                .top(px(8.))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(state),
        )
    }

    fn list(&self, cx: &mut Context<Self>) -> AnyElement {
        let messages = self.messages.read(cx);
        if self.rows.is_empty() {
            let feed = self.messages.clone();
            let retry = move |_: &mut Window, cx: &mut App| {
                feed.update(cx, |feed, cx| feed.renew(cx));
            };
            return match (messages.load().value(), messages.load().error()) {
                (Some(_), _) => super::centered(
                    Message::new(IconName::Mail, text::none()).text(text::none_hint()),
                ),
                (None, Some(error)) => super::centered(trouble(error, retry)),
                (None, None) => Self::pending(),
            }
            .into_any_element();
        }
        let place = self.place.list();
        let rows = cx.processor(|this, at, window, cx| this.row(at, window, cx));
        let rows = list(place.clone(), rows).size_full();
        div()
            .relative()
            .size_full()
            .child(FadingEnd::new(px(12.), rows).start(px(0.), px(10.)))
            .child(Scrollbar::vertical(place))
            .children(self.older(cx))
            .into_any_element()
    }

    fn compose(&self, cx: &mut Context<Self>) -> Div {
        let is_empty = self.input.read(cx).value().trim().is_empty();
        let on_key = cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "enter" {
                this.send(window, cx);
                cx.stop_propagation();
            }
        });
        writing_field(&self.input, None, on_key, cx).child(
            Button::new("send", comments::send())
                .variant(ButtonVariant::Primary)
                .small()
                .round()
                .disabled(is_empty)
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
        )
    }
}

/// Adds a message that the service has returned for a request to send it. It may
/// also have come with the newest page.
fn add(all: &mut Vec<PrivateMessage>, message: PrivateMessage) {
    if all.iter().all(|it| it.id != message.id) {
        let at = all.iter().position(|it| it.sent_at <= message.sent_at);
        all.insert(at.unwrap_or(all.len()), message);
    }
}

/// The parts of a message, at the side of the person who wrote it.
fn column(is_mine: bool) -> Div {
    div().min_w_0().flex().flex_col().gap(px(4.)).map(|column| {
        if is_mine {
            column.items_end()
        } else {
            column.items_start()
        }
    })
}

fn bubble(said: &Arc<str>, is_mine: bool, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let (ground, ink) = if is_mine {
        (theme.accent, theme.on_accent)
    } else {
        (theme.ink(0.08), theme.text)
    };
    let bubble = div()
        .max_w(px(TEXT))
        .py(px(6.))
        .px(px(11.))
        .rounded(px(14.))
        .bg(ground)
        .text_color(ink)
        .child(words("words".into(), said, is_mine, cx));
    let said = said.clone();
    let menu = move |_: &mut Window, _: &mut App| {
        let said = said.clone();
        Menu::new().item(
            MenuItem::new(text::copy())
                .icon(IconName::Copy)
                .on_select(move |_, cx| clipboard::write(&*said, cx)),
        )
    };
    ContextMenu::new("words-menu", bubble, menu).into_any_element()
}

fn shared_comment(comment: &SharedComment, window: &mut Window, cx: &mut App) -> AnyElement {
    let place = comment.place.as_ref().map(|it| place_line(it, window, cx));
    let theme = cx.theme();
    let (hover, pressed) = (theme.ink(0.1), theme.ink(0.14));
    let card = div()
        .id("item")
        .w_full()
        .py(px(9.))
        .px(px(11.))
        .flex()
        .flex_col()
        .gap(px(5.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.06))
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_on_glass)
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(comment.author.name.clone())),
        )
        .child(
            div()
                .line_height(relative(1.5))
                .line_clamp(4)
                .text_ellipsis()
                .child(SharedString::from(comment.text.clone())),
        );
    let Some(place) = place else {
        return card
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(text::no_place()),
            )
            .into_any_element();
    };
    let to = comment.place.clone();
    card.cursor_pointer()
        .hover(move |style| style.bg(hover))
        .active(move |style| style.bg(pressed))
        .on_click(move |_, _, cx| {
            if let Some(place) = &to {
                open_comments(place.clone(), None, cx);
            }
        })
        .child(place)
        .into_any_element()
}

/// The item a comment belongs to: a small cover and the name.
pub fn place_line(place: &CommentPlace, window: &mut Window, cx: &mut App) -> Div {
    const SIDE: f32 = 22.;
    let cover = cover_of(&place.cover, SIDE, window, cx);
    let theme = cx.theme();
    div()
        .min_w_0()
        .flex()
        .items_center()
        .gap(px(7.))
        .text_size(theme.text_small)
        .text_color(theme.text_on_glass)
        .children(cover.map(|cover| Cover::new(cover, px(SIDE)).radius(px(5.))))
        .children(place.title.clone().map(|title| {
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(SharedString::from(title))
        }))
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(self.list(cx)))
            .child(self.compose(cx).flex_none().mx(px(12.)).mb(px(12.)))
    }
}

#[cfg(all(test, feature = "devtools"))]
mod sending {
    use std::cell::RefCell;
    use std::rc::Rc;

    use async_channel::Sender;
    use gpui::TestAppContext;
    use lapis_model::{MessageId, Page, UserId};

    use super::*;
    use crate::made_up::{self, until};

    type Asked = Rc<RefCell<Vec<Sender<Page<PrivateMessage>>>>>;

    /// A feed whose requests are answered by the test.
    fn held() -> (Feed<PrivateMessage>, Asked) {
        let asked = Asked::default();
        let asks = asked.clone();
        let feed = Feed::new(move |_, _| {
            let (answer, page) = async_channel::bounded(1);
            asks.borrow_mut().push(answer);
            Box::pin(async move { Ok(page.recv().await.expect("an answer")) })
        });
        (feed, asked)
    }

    fn page() -> Page<PrivateMessage> {
        let message = PrivateMessage {
            id: MessageId(1),
            is_mine: false,
            sent_at: 0,
            body: MessageBody::default(),
        };
        Page {
            items: vec![message],
            total: None,
            next: None,
        }
    }

    #[gpui::test]
    fn a_page_from_before_does_not_remove_a_sent_message(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        // The service returns what is sent to the first, but not to the second.
        for id in [612, 615] {
            let (feed, asked) = held();
            let with = UserRef {
                id: UserId(id),
                name: "".into(),
                avatar: lapis_model::Artwork::None,
            };
            let (chat, cx) = cx.add_window_view(|window, cx| Chat::of(with, feed, window, cx));
            let answer = |at: usize| drop(asked.borrow()[at].try_send(page()));
            chat.update(cx, |chat, cx| chat.renew(cx));
            answer(0);
            until(cx, "the first page", |cx| chat.read(cx).rows.len() == 1);

            chat.update(cx, |chat, cx| {
                chat.renew(cx);
                chat.send_text("text".into(), cx);
            });
            until(cx, "the answer", |cx| !chat.read(cx).outbox.is_sending());
            answer(1);
            cx.run_until_parked();
            assert_eq!(chat.read_with(cx, |chat, _| chat.rows.len()), 2);
            // The request that was stopped is made up for.
            assert_eq!(asked.borrow().len(), 3);
        }
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::MessageId;

    use super::*;

    fn message(id: u64, is_mine: bool, minute: i64) -> PrivateMessage {
        PrivateMessage {
            id: MessageId(id),
            is_mine,
            sent_at: minute * 60_000,
            body: MessageBody::default(),
        }
    }

    #[test]
    fn the_time_is_shown_after_a_pause_and_where_the_list_must_not_move() {
        let all = [
            message(4, true, 31),
            message(3, false, 30),
            message(2, false, 11),
            message(1, false, 1),
        ];
        let looks = |timed: &[u64]| -> Vec<_> {
            let rows = rows(&all, &[], &timed.iter().copied().collect());
            rows.iter().map(|it| (it.has_time, it.is_first)).collect()
        };
        let (timed, first, more) = ((true, true), (false, true), (false, false));
        assert_eq!(looks(&[]), [timed, more, timed, first]);
        assert_eq!(looks(&[2]), [timed, timed, timed, first]);
    }

    #[test]
    fn a_returned_message_is_added_once_and_in_order() {
        let mut all = vec![message(3, false, 3), message(1, false, 1)];
        add(&mut all, message(2, true, 2));
        add(&mut all, message(3, true, 3));
        add(&mut all, message(4, true, 4));
        let ids: Vec<_> = all.iter().map(|it| it.id.0).collect();
        assert_eq!(ids, [4, 3, 2, 1]);
    }
}
