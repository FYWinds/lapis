//! Private messages and the message center, in a panel below the button in the
//! top bar.

mod body;
mod chat;
mod feed;
mod outbox;
mod rows;
pub mod share;
mod shots;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, FocusHandle, FontWeight,
    IntoElement, Pixels, Point, Render, SharedString, Size, Subscription, Window, canvas, div,
    prelude::*, px, size, with_effect,
};
use gpui_base::Easing;
use lapis_model::{
    Answer, Backend, CommentId, CommentPlace, Conversation, Error, Mention, Notice, Unread, UserId,
    UserRef,
};
use lapis_ui::metrics::{BAR_ROOM, CAPSULE, FLOAT_GAP};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, DropdownMenu, Glass, GlassButton, Icon, IconButton,
    IconName, Menu, MenuItem, Message, Tabs, Toast, component_meta, inert, is_anything_open,
    motion, tipped, toast, window_size,
};

use self::chat::{Chat, ChatEvent};
use self::feed::{Feed, Item};
use self::rows::{Listing, unread_mark};
use crate::comments::{Comments, CommentsPane, Surface};
use crate::data::messages::{Inbox, Looked};
use crate::dialogs::{self, Question};
use crate::pages::common::failure;
use crate::player::{self, PlayerPage};
use crate::services::services;
use crate::shell::account;
use crate::shell::route::Route;
use crate::shell::{installed, navigator};
use crate::text::{common, messages as text, shell};
use crate::words::failed;

static META: ComponentMeta = component_meta!("MessagesPanel");

const WIDTH: f32 = 400.;
const HEIGHT: f32 = 620.;
const CORNER: f32 = 18.;

/// The previous view leaves in this time while the next one is already sliding
/// in.
const OUT: Duration = Duration::from_millis(200);
const FADE: Duration = Duration::from_millis(180);
const MOVE: Duration = Duration::from_millis(300);
const ASIDE: f32 = 14.;

/// An open conversation is not requested again within this time, except by the
/// user.
const FRESH: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Private,
    Replies,
    Mentions,
    Notices,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Private, Self::Replies, Self::Mentions, Self::Notices];

    fn name(self) -> &'static str {
        match self {
            Self::Private => text::private(),
            Self::Replies => common::comments(),
            Self::Mentions => text::mentions(),
            Self::Notices => text::notices(),
        }
    }

    fn unread(self, unread: Unread) -> u32 {
        match self {
            Self::Private => unread.messages,
            Self::Replies => unread.replies,
            Self::Mentions => unread.mentions,
            Self::Notices => unread.notices,
        }
    }
}

/// What the panel shows.
#[derive(Clone)]
enum View {
    Tab(Tab),
    Chat(Entity<Chat>),
    /// The comments on an item, with its title.
    Comments(Entity<CommentsPane>, Option<Arc<str>>),
}

#[derive(Clone, Copy)]
enum Phase {
    Closed,
    Open(Instant),
    /// When it was opened, and when it was closed.
    Leaving(Instant, Instant),
}

pub struct MessagesPanel {
    phase: Phase,
    is_window_seen: bool,
    tab: Tab,
    /// The conversation or the comments above the tab.
    over: Option<View>,
    /// The previous view, when it was left, and whether the user goes back.
    left: Option<(View, Instant, bool)>,
    conversations: Listing<Conversation>,
    replies: Listing<Mention>,
    mentions: Listing<Mention>,
    notices: Listing<Notice>,
    /// Kept for their drafts and the messages that were not sent.
    chats: HashMap<UserId, Entity<Chat>>,
    /// The counts when they were last compared.
    unread: Unread,
    /// The [`era`](crate::services::Services::era) that everything belongs to.
    era: usize,
    /// The number of page changes so far.
    turns: usize,
    /// Where the button was last drawn, and how wide the window was.
    button: Rc<Cell<(Bounds<Pixels>, Pixels)>>,
    focus: FocusHandle,
    _watching: Vec<Subscription>,
}

/// Runs `then` with the panel, once nothing else is updating it.
fn with_panel(
    cx: &mut App,
    then: impl FnOnce(&mut MessagesPanel, &mut Window, &mut Context<MessagesPanel>) + 'static,
) {
    navigator::in_window(cx, move |window, cx| {
        if let Some(panel) = installed::get::<MessagesPanel>(cx) {
            panel.update(cx, |panel, cx| then(panel, window, cx));
        }
    });
}

/// Opens a page, which closes the panel.
fn leave_for(route: Route, cx: &mut App) {
    with_panel(cx, |panel, window, cx| panel.close(window, cx));
    navigator::go(route, cx);
}

/// Whether the panel is open above the page.
pub fn is_open(cx: &App) -> bool {
    let panel = installed::get::<MessagesPanel>(cx);
    panel.is_some_and(|panel| panel.read(cx).is_open())
}

/// Opens the conversation with a user.
pub fn talk_to(user: UserRef, cx: &mut App) {
    if !account::is_signed_in(cx) {
        return;
    }
    player::leave(cx);
    with_panel(cx, |panel, window, cx| panel.enter(user, window, cx));
}

/// Opens a tab of the panel, or a conversation in it.
#[cfg(feature = "devtools")]
pub fn show(tab: Tab, cx: &mut App) {
    with_panel(cx, move |panel, window, cx| {
        if panel.over.is_some() {
            panel.go(None, true, cx);
        }
        panel.choose(tab, cx);
        panel.open(window, cx);
    });
}

/// The item in a user's menu that opens the conversation with them.
pub fn item(user: UserRef, cx: &App) -> MenuItem {
    let item = MenuItem::new(text::private()).icon(IconName::Mail);
    account::needs_account(item, cx).on_select(move |_, cx| talk_to(user.clone(), cx))
}

/// Shows the comments in the panel. `answered` is the comment to reply to, with
/// the name of its author.
fn open_comments(place: CommentPlace, answered: Option<(CommentId, Arc<str>)>, cx: &mut App) {
    with_panel(cx, move |panel, window, cx| {
        panel.show_comments(place, answered, window, cx);
    });
}

/// The menu of a conversation.
fn conversation_menu(with: &UserRef, unread: u32) -> Menu {
    let id = with.id;
    let menu = Menu::new().item(
        MenuItem::new(text::see_page())
            .icon(IconName::User)
            .on_select(move |_, cx| leave_for(Route::Person(id), cx)),
    );
    let menu = if unread > 0 {
        menu.item(
            MenuItem::new(text::mark_read())
                .icon(IconName::Check)
                .on_select(move |_, cx| with_panel(cx, move |panel, _, cx| panel.read(id, cx))),
        )
    } else {
        menu
    };
    let with = with.clone();
    menu.separator().item(
        MenuItem::new(text::delete())
            .icon(IconName::Trash)
            .danger()
            .on_select(move |_, cx| ask_to_delete(&with, cx)),
    )
}

fn ask_to_delete(with: &UserRef, cx: &mut App) {
    let id = with.id;
    let question = Question {
        title: text::delete_ask(&with.name).into(),
        text: text::delete_text().into(),
        yes: common::delete().into(),
        is_danger: true,
        then: Rc::new(move |cx| with_panel(cx, move |panel, _, cx| panel.delete(id, cx))),
    };
    dialogs::ask(question, cx);
}

fn ask_to_mark_all(cx: &mut App) {
    let question = Question {
        title: text::mark_all_ask().into(),
        text: text::mark_all_text().into(),
        yes: text::mark_all_confirm().into(),
        is_danger: false,
        then: Rc::new(|cx| with_panel(cx, |panel, _, cx| panel.read_all(cx))),
    };
    dialogs::ask(question, cx);
}

/// A number of unread items.
fn shown(count: u32) -> SharedString {
    if count > 99 {
        text::many().into()
    } else {
        count.to_string().into()
    }
}

/// A message in the middle of a view.
fn centered(message: Message) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .justify_center()
        .child(message)
}

fn trouble(error: &Error, retry: impl Fn(&mut Window, &mut App) + 'static) -> Message {
    failure(error, retry).block()
}

impl MessagesPanel {
    pub fn new(player: &Entity<PlayerPage>, cx: &mut Context<Self>) -> Self {
        let inbox = services(cx).inbox.clone();
        let library = services(cx).library.clone();
        let mut watching = vec![
            cx.observe(&inbox, |this, inbox, cx| this.counted(&inbox, cx)),
            cx.subscribe(&inbox, |this, _, _: &Looked, cx| this.looked(cx)),
            cx.observe(&library, |this, _, cx| {
                if this.era != services(cx).era() {
                    this.start_over(cx);
                }
            }),
            cx.observe(player, |this, player, cx| {
                if player.read(cx).is_open() {
                    this.hide(cx);
                }
            }),
        ];
        if let Some(navigator) = navigator::installed(cx) {
            watching.push(cx.observe(&navigator, |this, navigator, cx| {
                let turns = navigator.read(cx).turns();
                if std::mem::replace(&mut this.turns, turns) != turns {
                    this.hide(cx);
                }
            }));
        }
        installed::set(cx);
        Self {
            phase: Phase::Closed,
            is_window_seen: true,
            tab: Tab::Private,
            over: None,
            left: None,
            conversations: listing(
                Feed::new(|it, from| it.conversations(from)),
                |it| &mut it.conversations,
                cx,
            ),
            replies: listing(
                Feed::new(|it, from| it.replies(from)),
                |it| &mut it.replies,
                cx,
            ),
            mentions: listing(
                Feed::new(|it, from| it.mentions(from)),
                |it| &mut it.mentions,
                cx,
            ),
            notices: listing(
                Feed::new(|it, from| it.notices(from)),
                |it| &mut it.notices,
                cx,
            ),
            chats: HashMap::new(),
            unread: Unread::default(),
            era: services(cx).era(),
            turns: 0,
            button: Rc::default(),
            focus: cx.focus_handle(),
            _watching: watching,
        }
    }

    fn is_open(&self) -> bool {
        matches!(self.phase, Phase::Open(_))
    }

    /// Whether the user can see the panel.
    fn is_seen(&self) -> bool {
        self.is_open() && self.is_window_seen
    }

    fn view(&self) -> View {
        self.over.clone().unwrap_or(View::Tab(self.tab))
    }

    // Opening and closing.

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            self.close(window, cx);
        } else {
            self.open(window, cx);
        }
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open() {
            return;
        }
        self.phase = Phase::Open(Instant::now());
        self.drop_left(cx);
        self.focus.focus(window, cx);
        self.watch(cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.contains_focused(window, cx) {
            window.blur(cx);
        }
        self.hide(cx);
    }

    fn hide(&mut self, cx: &mut Context<Self>) {
        if let Phase::Open(since) = self.phase {
            self.phase = Phase::Leaving(since, Instant::now());
            self.watch(cx);
            cx.notify();
        }
    }

    /// Call when the user presses something behind the panel.
    pub fn press_behind(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // The button closes the panel itself. If a menu is open above the panel,
        // the press closes only the menu.
        let is_on_button = self.button.get().0.contains(&at);
        if self.is_open() && !is_on_button && !is_anything_open(window, cx) {
            self.close(window, cx);
        }
    }

    /// Goes back to the tabs, or closes the panel. Returns `false` if it is
    /// closed.
    pub fn step_back(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.is_open() {
            return false;
        }
        if self.over.is_some() {
            self.go_back(window, cx);
        } else {
            self.close(window, cx);
        }
        true
    }

    /// Call when the window is hidden or shown again.
    pub fn set_window_seen(&mut self, is_seen: bool, cx: &mut Context<Self>) {
        self.is_window_seen = is_seen;
        self.watch(cx);
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let is_seen = self.is_seen();
        services(cx)
            .inbox
            .clone()
            .update(cx, |inbox, cx| inbox.watch(is_seen, cx));
        if is_seen {
            self.look(cx);
        }
    }

    /// Discards everything, because it belongs to another account.
    fn start_over(&mut self, cx: &mut Context<Self>) {
        self.hide(cx);
        dialogs::drop_share(cx);
        self.era = services(cx).era();
        self.tab = Tab::Private;
        (self.over, self.left) = (None, None);
        for (_, chat) in self.chats.drain() {
            chat.update(cx, |chat, cx| chat.rest(cx));
        }
        clear(&self.conversations, cx);
        clear(&self.replies, cx);
        clear(&self.mentions, cx);
        clear(&self.notices, cx);
        cx.notify();
    }

    // Moving between the views.

    fn go(&mut self, over: Option<View>, is_back: bool, cx: &mut Context<Self>) {
        let before = self.view();
        self.over = over;
        self.leave(before, is_back, cx);
        cx.notify();
    }

    /// Lets the previous view leave, or drops it at once if nobody sees it.
    fn leave(&mut self, before: View, is_back: bool, cx: &mut Context<Self>) {
        self.drop_left(cx);
        self.left = Some((before, Instant::now(), is_back));
        if !self.is_open() {
            self.drop_left(cx);
        }
    }

    /// Call when the previous view is no longer drawn.
    fn drop_left(&mut self, cx: &mut Context<Self>) {
        let Some((View::Chat(chat), ..)) = self.left.take() else {
            return;
        };
        // The user may have come back to it in the meantime.
        if !matches!(&self.over, Some(View::Chat(over)) if *over == chat) {
            chat.update(cx, |chat, cx| chat.rest(cx));
        }
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.go(None, true, cx);
        self.look(cx);
    }

    fn choose(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            let before = std::mem::replace(&mut self.tab, tab);
            let is_back = (tab as u8) < before as u8;
            self.leave(View::Tab(before), is_back, cx);
            if self.is_open() {
                self.look(cx);
            }
            cx.notify();
        }
    }

    fn enter(&mut self, user: UserRef, window: &mut Window, cx: &mut Context<Self>) {
        let id = user.id;
        let chat = self.chats.get(&id).cloned().unwrap_or_else(|| {
            let chat = cx.new(|cx| Chat::new(user, window, cx));
            cx.subscribe(&chat, |this, chat, event, cx| match event {
                ChatEvent::Sent => renew_if_known(&this.conversations, cx),
                ChatEvent::Came => {
                    let with = chat.read(cx).with().id;
                    if this.is_seen() && this.is_with(with, cx) {
                        this.tell_read(with, cx);
                    }
                }
            })
            .detach();
            self.chats.insert(id, chat.clone());
            chat
        });
        let is_with = self.is_with(id, cx);
        if !is_with {
            self.tab = Tab::Private;
            self.go(Some(View::Chat(chat.clone())), false, cx);
        }
        // What is current when the panel opens counts as read.
        if !self.is_open() {
            self.open(window, cx);
        } else if !is_with {
            self.look(cx);
        }
        chat.update(cx, |chat, cx| chat.focus(window, cx));
    }

    /// Whether the conversation with this user is open.
    fn is_with(&self, user: UserId, cx: &App) -> bool {
        matches!(&self.over, Some(View::Chat(chat)) if chat.read(cx).with().id == user)
    }

    fn show_comments(
        &mut self,
        place: CommentPlace,
        answered: Option<(CommentId, Arc<str>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let thread = place.thread;
        let comments = cx.new(|cx| Comments::new(thread, window, cx));
        if let Some((comment, name)) = answered {
            comments.update(cx, |it, cx| it.answer(comment, name, window, cx));
        }
        let pane = cx.new(|cx| CommentsPane::new(comments, Surface::Panel, cx).on(thread));
        self.go(Some(View::Comments(pane, place.title)), false, cx);
    }

    // Loading.

    /// Requests what the current view needs, now that the user looks at it.
    fn look(&mut self, cx: &mut Context<Self>) {
        match &self.over {
            Some(View::Chat(chat)) => {
                let id = chat.read(cx).with().id;
                chat.update(cx, |chat, cx| chat.renew(cx));
                self.read(id, cx);
            }
            Some(_) => {}
            None => {
                let is_unread = self.tab.unread(self.unread) > 0;
                match self.tab {
                    Tab::Private => look_at(&self.conversations, is_unread, cx),
                    Tab::Replies => look_at(&self.replies, is_unread, cx),
                    Tab::Mentions => look_at(&self.mentions, is_unread, cx),
                    Tab::Notices => look_at(&self.notices, is_unread, cx),
                }
            }
        }
    }

    /// Compares the new counts with the ones before.
    fn counted(&mut self, inbox: &Entity<Inbox>, cx: &mut Context<Self>) {
        let unread = inbox.read(cx).unread();
        let before = std::mem::replace(&mut self.unread, unread);
        let has_risen = |tab: Tab| tab.unread(unread) > tab.unread(before);
        if self.is_seen() {
            if self.over.is_none() && has_risen(self.tab) {
                self.look(cx);
            } else if has_risen(Tab::Private) {
                renew_if_known(&self.conversations, cx);
            }
        }
        if !matches!(self.phase, Phase::Closed) {
            cx.notify();
        }
    }

    /// The counts were requested, which is also the time to request new
    /// messages.
    fn looked(&mut self, cx: &mut Context<Self>) {
        if let Some(View::Chat(chat)) = &self.over
            && self.is_seen()
        {
            chat.update(cx, |chat, cx| chat.renew_after(FRESH, cx));
        }
    }

    // Changes.

    /// Marks the messages of a user as read, if any are not.
    fn read(&mut self, user: UserId, cx: &mut Context<Self>) {
        let feed = self.conversations.feed.clone();
        let rows = feed.read(cx).items();
        let row = rows.iter().find(|it| it.with.id == user);
        let unread = row.map_or(0, |it| it.unread);
        if unread == 0 {
            // The list may be older than the counts.
            if self.unread.messages > 0 {
                self.tell_read(user, cx);
            }
            return;
        }
        feed.update(cx, |feed, cx| feed.change(|all| set_read(all, user), cx));
        let inbox = services(cx).inbox.clone();
        inbox.update(cx, |inbox, cx| {
            inbox.change(|all| all.messages = all.messages.saturating_sub(unread), cx);
        });
        self.tell_read(user, cx);
    }

    /// Sends a request and passes the answer to `then`, unless another account
    /// has signed in by then.
    fn ask(
        ask: impl FnOnce(&Arc<dyn Backend>) -> Answer<()>,
        then: impl FnOnce(&mut Self, Result<(), Error>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let era = services(cx).era();
        let answer = services(cx).ask(ask);
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if services(cx).era() == era {
                    then(this, answer, cx);
                }
            });
        })
        .detach();
    }

    fn tell_read(&mut self, user: UserId, cx: &mut Context<Self>) {
        let then = |this: &mut Self, answer, cx: &mut Context<Self>| match answer {
            Ok(()) => {
                let inbox = services(cx).inbox.clone();
                inbox.update(cx, Inbox::ask);
                renew_if_known(&this.conversations, cx);
            }
            Err(Error { kind, .. }) => {
                log::debug!("a conversation was not marked as read: {kind:?}");
            }
        };
        Self::ask(|it| it.mark_conversation_read(user), then, cx);
    }

    fn read_all(&mut self, cx: &mut Context<Self>) {
        let then = |this: &mut Self, answer, cx: &mut Context<Self>| match answer {
            Ok(()) => {
                let inbox = services(cx).inbox.clone();
                inbox.update(cx, |inbox, cx| {
                    inbox.change(|unread| *unread = Unread::default(), cx);
                });
                this.conversations.feed.update(cx, |feed, cx| {
                    feed.change(|all| all.iter_mut().for_each(|it| it.unread = 0), cx);
                });
                // Replaces a request from before, whose answer is out of date.
                renew_if_known(&this.conversations, cx);
            }
            Err(error) => toast(cx, failed(text::mark_all_failed(), &error)),
        };
        Self::ask(|it| it.mark_all_read(), then, cx);
    }

    fn delete(&mut self, user: UserId, cx: &mut Context<Self>) {
        let then = move |this: &mut Self, answer, cx: &mut Context<Self>| match answer {
            Ok(()) => {
                this.forget(user, cx);
                toast(cx, Toast::new(text::delete_done()).icon(IconName::Trash));
            }
            Err(error) => toast(cx, failed(text::delete_failed(), &error)),
        };
        Self::ask(|it| it.delete_conversation(user), then, cx);
    }

    /// Removes a conversation that has been deleted.
    fn forget(&mut self, user: UserId, cx: &mut Context<Self>) {
        if self.is_with(user, cx) {
            self.go(None, true, cx);
        }
        self.chats.remove(&user);
        self.conversations.feed.update(cx, |feed, cx| {
            feed.change(|all| all.retain(|it| it.with.id != user), cx);
        });
        renew_if_known(&self.conversations, cx);
        let inbox = services(cx).inbox.clone();
        inbox.update(cx, Inbox::ask);
    }

    /// The users that the account has written to since lapis was started.
    fn written_to(&self, cx: &App) -> HashSet<UserId> {
        let chats = self.chats.iter();
        let written = chats.filter(|(_, chat)| chat.read(cx).has_written(cx));
        written.map(|(id, _)| *id).collect()
    }

    /// Requests the messages again after an item has been sent.
    fn sent_to(&mut self, users: &[UserId], cx: &mut Context<Self>) {
        for chat in users.iter().filter_map(|id| self.chats.get(id)) {
            chat.update(cx, |chat, cx| chat.renew(cx));
        }
        renew_if_known(&self.conversations, cx);
    }

    // Rendering.

    fn tabs(&self, tab: Tab, cx: &mut Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        let mut tabs = Tabs::new("tabs", tab).items(Tab::ALL.map(|tab| (tab, tab.name())));
        for tab in Tab::ALL {
            let unread = tab.unread(self.unread);
            if unread > 0 {
                tabs = tabs.unread(tab, shown(unread));
            }
        }
        let tabs = tabs.tight(true).on_change(move |tab, _, cx| {
            let _ = this.update(cx, |this, cx| this.choose(tab, cx));
        });
        div()
            .flex_none()
            .pt(px(8.))
            .pb(px(4.))
            .pl(px(16.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(tabs))
            .child(
                IconButton::new("mark-all", IconName::CheckCheck)
                    .icon_size(px(17.))
                    .tooltip(text::mark_all())
                    .disabled(self.unread.total() == 0)
                    .on_click(|_, _, cx| ask_to_mark_all(cx)),
            )
    }

    fn list(&self, tab: Tab, cx: &mut Context<Self>) -> AnyElement {
        match tab {
            Tab::Private => {
                let this = cx.entity().downgrade();
                let empty = Message::new(IconName::Mail, text::no_conversations());
                let row = move |it: &Conversation, window: &mut Window, cx: &mut App| {
                    let (this, with) = (this.clone(), it.with.clone());
                    let open = move |window: &mut Window, cx: &mut App| {
                        let with = with.clone();
                        let _ = this.update(cx, |this, cx| this.enter(with, window, cx));
                    };
                    rows::conversation(it, open, window, cx)
                };
                self.conversations.draw(empty, row, cx)
            }
            Tab::Replies => {
                let empty = Message::new(IconName::MessageCircle, text::no_replies());
                let empty = empty.text(text::no_replies_hint());
                self.replies.draw(empty, rows::mention, cx)
            }
            Tab::Mentions => {
                let empty = Message::new(IconName::MessageCircle, text::no_mentions());
                self.mentions.draw(empty, rows::mention, cx)
            }
            Tab::Notices => {
                let empty = Message::new(IconName::Info, text::no_notices());
                self.notices.draw(empty, rows::notice, cx)
            }
        }
    }

    /// The head of a view with a button that goes back.
    fn head(title: impl IntoElement, cx: &mut Context<Self>) -> Div {
        div()
            .flex_none()
            .h(px(48.))
            .pt(px(4.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                IconButton::new("back", IconName::ChevronLeft)
                    .icon_size(px(18.))
                    .tooltip(shell::back())
                    .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx))),
            )
            .child(div().flex_1().min_w_0().flex().child(title))
    }

    fn chat(chat: &Entity<Chat>, cx: &mut Context<Self>) -> Div {
        let with = chat.read(cx).with().clone();
        let (id, accent) = (with.id, cx.theme().accent);
        let name = div()
            .id("name")
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(move |style| style.text_color(accent))
            .on_click(move |_, _, cx| leave_for(Route::Person(id), cx))
            .child(SharedString::from(with.name.clone()));
        let more = DropdownMenu::new(
            "chat-menu",
            IconButton::new("chat-menu-button", IconName::Ellipsis).tooltip(common::more()),
            move |_, _| conversation_menu(&with, 0),
        );
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::head(name, cx).child(more))
            .child(div().flex_1().min_h_0().child(chat.clone()))
    }

    fn comments(
        pane: &Entity<CommentsPane>,
        title: Option<&Arc<str>>,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        pane.update(cx, |pane, _| pane.set_width(width));
        let title = title.map_or(common::comments().into(), |it| {
            SharedString::from(it.clone())
        });
        let title = div()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title);
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(Self::head(title, cx))
            .child(div().flex_1().min_h_0().child(pane.clone()))
    }

    fn whole(&self, view: &View, width: Pixels, cx: &mut Context<Self>) -> AnyElement {
        let (id, view) = match view {
            View::Tab(tab) => {
                let list = self.list(*tab, cx);
                let all = div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(self.tabs(*tab, cx));
                let all = all.child(div().flex_1().min_h_0().child(list));
                ("tabs".into(), all)
            }
            View::Chat(chat) => {
                let id = gpui::ElementId::from(("chat", chat.entity_id()));
                (id, Self::chat(chat, cx))
            }
            View::Comments(pane, title) => {
                let id = gpui::ElementId::from(("comments", pane.entity_id()));
                (id, Self::comments(pane, title.as_ref(), width, cx))
            }
        };
        view.id(id).into_any_element()
    }

    /// The current view, and the previous one while it leaves.
    fn content(&mut self, width: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let view = self.view();
        let body = div().relative().size_full().overflow_hidden();
        let body = body.rounded(px(CORNER));
        let Some((before, since, is_back)) = self.left.clone() else {
            return body.child(self.whole(&view, width, cx));
        };
        let at = |length: Duration, easing: Easing, window: &mut Window| {
            motion::since(since, length, easing, window, cx)
        };
        let gone = at(OUT, Easing::EaseIn, window);
        let seen = at(FADE, Easing::EaseOut, window);
        let moved = at(MOVE, motion::EMPHASIZED_OUT, window);
        if moved >= 1. {
            self.drop_left(cx);
        }
        // Everything moves to the left, or to the right on the way back.
        let side = if is_back { -ASIDE } else { ASIDE };
        let place = |content: AnyElement, opacity: f32, left: f32| {
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(left))
                .w_full()
                .opacity(opacity)
                .child(content)
        };
        if let (View::Tab(old), View::Tab(new)) = (&before, &view) {
            let old = (gone < 1.).then(|| {
                let list = div().id("before").size_full().child(self.list(*old, cx));
                place(
                    inert(list, true).into_any_element(),
                    1. - gone,
                    -side * gone,
                )
            });
            let new = place(self.list(*new, cx), seen, side * (1. - moved));
            let lists = div().relative().flex_1().min_h_0().children(old).child(new);
            let all = div().id("tabs").size_full().flex().flex_col();
            return body.child(all.child(self.tabs(self.tab, cx)).child(lists));
        }
        let old = (gone < 1.).then(|| {
            let old = inert(self.whole(&before, width, cx), true);
            place(old.into_any_element(), 1. - gone, -side * gone)
        });
        let new = place(self.whole(&view, width, cx), seen, side * (1. - moved));
        body.children(old).child(new)
    }
}

/// Creates a feed and keeps its rows up to date.
fn listing<T: Item + Clone>(
    feed: Feed<T>,
    of: fn(&mut MessagesPanel) -> &mut Listing<T>,
    cx: &mut Context<MessagesPanel>,
) -> Listing<T> {
    let feed = cx.new(|_| feed);
    let mut renewals = 0;
    cx.observe(&feed, move |this, feed, cx| {
        of(this).changed(cx);
        let now = feed.read(cx).renewals();
        let is_new = std::mem::replace(&mut renewals, now) != now;
        // The service may count the items as read once it has returned them.
        if is_new && this.over.is_none() && this.is_seen() {
            let unread = this.tab.unread(this.unread);
            if this.tab != Tab::Private && unread > 0 {
                let inbox = services(cx).inbox.clone();
                inbox.update(cx, Inbox::ask);
            }
        }
        if this.is_open() {
            cx.notify();
        }
    })
    .detach();
    Listing::new(feed)
}

/// Requests the first page unless it is there and nothing in it is unread.
fn look_at<T: Item>(listing: &Listing<T>, is_unread: bool, cx: &mut App) {
    listing.feed.update(cx, |feed, cx| {
        let load = feed.load();
        if is_unread || (load.value().is_none() && !load.is_loading()) {
            feed.renew(cx);
        }
    });
}

fn renew_if_known<T: Item>(listing: &Listing<T>, cx: &mut App) {
    listing.feed.update(cx, |feed, cx| {
        if feed.load().value().is_some() {
            feed.renew(cx);
        }
    });
}

fn clear<T: Item>(listing: &Listing<T>, cx: &mut App) {
    listing.feed.update(cx, Feed::clear);
}

fn set_read(all: &mut [Conversation], user: UserId) {
    if let Some(row) = all.iter_mut().find(|it| it.with.id == user) {
        row.unread = 0;
    }
}

impl Render for MessagesPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let place = div().absolute();
        let (opacity, scale) = match self.phase {
            Phase::Closed => return place,
            Phase::Open(since) => lapis_ui::growing(since, window),
            Phase::Leaving(opened, closed) => {
                let Some(size) = lapis_ui::shrinking(opened, closed, window, cx) else {
                    self.phase = Phase::Closed;
                    self.drop_left(cx);
                    if let Some(View::Chat(chat)) = &self.over {
                        chat.clone().update(cx, |chat, cx| chat.rest(cx));
                    }
                    return place;
                };
                size
            }
        };
        let room = window_size(window, cx);
        let (button, width) = self.button.get();
        let (right, top) = (width - button.right(), button.bottom() + px(FLOAT_GAP));
        let size: Size<Pixels> = size(
            px(WIDTH).min(room.width - right - px(FLOAT_GAP)),
            px(HEIGHT).min(room.height - top - px(BAR_ROOM + FLOAT_GAP)),
        );
        let content = self.content(size.width, window, cx);
        let theme = cx.theme();
        let glass = Glass::large(px(CORNER)).backing(0.92);
        let panel = div()
            .id("messages")
            .relative()
            .w(size.width)
            .h(size.height)
            .occlude()
            .track_focus(&self.focus)
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text);
        let is_still = self.is_open() && scale >= 1.;
        let panel = if is_still {
            panel
                .child(glass.pane(cx))
                .child(content)
                .into_any_element()
        } else {
            // It grows out of the button.
            let effect = glass.effect(theme).opacity(opacity).scale(scale);
            let effect = effect.origin(size.width - px(CAPSULE / 2.), px(-FLOAT_GAP));
            let panel = with_effect(panel.child(content), effect);
            inert(panel, !self.is_open()).into_any_element()
        };
        let tab = self.tab;
        let panel = ComponentUse::new(&META)
            .props(|| format!("tab={tab:?}"))
            .tag(div().child(panel));
        place.top(top).right(right).child(panel)
    }
}

/// The button in the top bar that opens the panel. `None` while signed out.
pub fn button(cx: &App) -> Option<impl IntoElement + use<>> {
    if !account::is_signed_in(cx) {
        return None;
    }
    let unread = services(cx).inbox.read(cx).unread().total();
    // The miniature in the onboarding has no panel of its own.
    let panel = installed::get::<MessagesPanel>(cx).filter(|_| !services(cx).is_example());
    let is_open = panel.as_ref().is_some_and(|it| it.read(cx).is_open());
    let measured = panel.as_ref().map(|it| it.read(cx).button.clone());
    let theme = cx.theme();
    let button = GlassButton::new("messages-button", px(CAPSULE / 2.))
        .size(px(CAPSULE))
        .flex()
        .items_center()
        .justify_center()
        .held(is_open)
        .on_click(|_, _, cx| with_panel(cx, |panel, window, cx| panel.toggle(window, cx)))
        .child(
            Icon::new(IconName::Mail)
                .size(px(17.))
                .color(theme.text_secondary),
        );
    let measure = measured.map(|place| {
        canvas(
            move |bounds: Bounds<Pixels>, window, cx| {
                let now = (bounds, window_size(window, cx).width);
                if place.replace(now) != now {
                    // The panel is drawn before the button is laid out.
                    window.on_next_frame(|window, _| window.refresh());
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    });
    let mark = (unread > 0).then(|| {
        div()
            .absolute()
            .top(px(-4.))
            .right(px(-6.))
            .child(unread_mark(unread, cx))
    });
    Some(
        div()
            .relative()
            .flex_none()
            .occlude()
            .child(tipped("messages-tip", text::title(), button))
            .children(measure)
            .children(mark),
    )
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_model::Artwork;

    use super::*;
    use crate::made_up::{self, until};
    use crate::shell::parts::Parts;

    /// The panel with the parts of the window that it needs.
    struct Alone {
        parts: Parts,
        panel: Entity<MessagesPanel>,
    }

    impl Alone {
        fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
            let navigator = navigator::install(Route::Home, window, cx);
            let parts = Parts::new(navigator, window, cx);
            let panel = cx.new(|cx| MessagesPanel::new(&parts.player, cx));
            Self { parts, panel }
        }
    }

    impl Render for Alone {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let parts = self.parts.draw(window, cx);
            div().size_full().child(parts).child(self.panel.clone())
        }
    }

    fn user(id: u64) -> UserRef {
        UserRef {
            id: UserId(id),
            name: "".into(),
            avatar: Artwork::None,
        }
    }

    #[gpui::test]
    fn only_the_conversation_that_is_shown_counts_as_read(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (alone, cx) = cx.add_window_view(Alone::new);
        let panel = alone.read_with(cx, |alone, _| alone.panel.clone());
        let inbox = cx.read(|cx| services(cx).inbox.clone());
        let feed = panel.read_with(cx, |panel, _| panel.conversations.feed.clone());
        feed.update(cx, |feed, cx| feed.renew(cx));
        until(cx, "the conversations", |cx| feed.read(cx).renewals() == 1);
        until(cx, "the counts", |cx| inbox.read(cx).unread().messages > 0);
        let unread = |id: u64, cx: &mut gpui::VisualTestContext| {
            let rows = feed.read_with(cx, |feed, _| feed.items().to_vec());
            let row = rows.iter().find(|it| it.with.id == UserId(id));
            row.map_or(0, |it| it.unread)
        };
        let (shown_before, wanted) = (603, 615);
        let before = unread(shown_before, cx);
        assert!(before > 0 && unread(wanted, cx) > 0);

        // As if the first one had been shown when the panel was closed.
        panel.update_in(cx, |panel, window, cx| {
            let chat = cx.new(|cx| Chat::new(user(shown_before), window, cx));
            panel.go(Some(View::Chat(chat)), false, cx);
        });
        cx.update(|_, cx| talk_to(user(wanted), cx));
        until(cx, "the new list", |cx| feed.read(cx).renewals() > 1);
        assert!(panel.read_with(cx, |panel, cx| panel.is_with(UserId(wanted), cx)));
        assert_eq!((unread(wanted, cx), unread(shown_before, cx)), (0, before));
    }
}
