//! What people wrote about something, and the line to write in: a list that is
//! part of whatever shows it and scrolls with that, or a [pane](CommentsPane)
//! that scrolls by itself.

mod pane;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Div, Entity, Focusable as _, FontWeight, IntoElement,
    KeyDownEvent, MouseButton, Pixels, Render, ScrollHandle, Subscription, Task, TextRun, Window,
    div, point, prelude::*, px, relative,
};

use gpui_base::input::Input;
use lapis_model::{
    Answer, Comment, CommentId, CommentOrder, Cursor, Error, Load, Phase, Thread, UserId,
};
use lapis_text::Script;
use lapis_ui::format::{self, Calendar};
use lapis_ui::{
    ActiveTheme, Avatar, Button, ButtonVariant, ConfirmDialog, Icon, IconName, InputState,
    LinkText, Message, Segmented, Skeleton, Spinner, Toast, Wording, clipboard, motion, tipped,
    toast,
};

pub use pane::{CommentsPane, Surface};

use crate::data::library::Library;
use crate::data::scripts;
use crate::data::switch::{self, Switch, Telling};
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::{login, text, words};

/// Longer texts are folded to so many lines.
const FOLDED: usize = 5;
const TEXT_LINE: f32 = 1.6;
/// How long one may be.
const LONGEST: usize = 140;

/// The comments in one order, as far as they are loaded.
#[derive(Default)]
struct Lane {
    items: Load<Vec<Comment>>,
    next: Option<Cursor>,
    more: Option<Task<()>>,
}

pub struct Comments {
    /// `None` where there is nothing to write about.
    thread: Option<Thread>,
    /// The most liked ones, and the newest.
    hot: Lane,
    latest: Lane,
    order: CommentOrder,
    count: u64,
    asking: [Task<()>; 2],
    /// Whose likes are shown.
    user: Option<UserId>,
    telling: Telling<(Thread, CommentId)>,
    unfolded: HashSet<CommentId>,
    popped: Option<(CommentId, Instant)>,
    /// Was just written here.
    fresh: Option<(CommentId, Instant)>,
    input: Entity<InputState>,
    answering: Option<(CommentId, Arc<str>)>,
    sending: bool,
    deleting: Option<CommentId>,
    is_asking_to_delete: bool,
    /// How wide the page has it.
    width: Pixels,
    /// In a pane.
    scroll: ScrollHandle,
    _watching: [Subscription; 2],
}

impl Comments {
    pub fn new(thread: Thread, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self::empty(window, cx);
        this.thread = Some(thread);
        this.load(CommentOrder::Hot, cx);
        this
    }

    /// About nothing yet; see [`Self::turn_to`].
    pub fn empty(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(text::comments::write()));
        input.update(cx, |input, cx| {
            input.set_validator(|text, _| text.chars().count() <= LONGEST, cx);
        });
        let library = services(cx).library.clone();
        let watching = [
            cx.observe(&input, |_, _, cx| cx.notify()),
            cx.observe_in(&library, window, Self::follow_account),
        ];
        Self {
            thread: None,
            hot: Lane::default(),
            latest: Lane::default(),
            order: CommentOrder::Hot,
            count: 0,
            asking: [Task::ready(()), Task::ready(())],
            user: services(cx).library.read(cx).user_id(),
            telling: Telling::default(),
            unfolded: HashSet::new(),
            popped: None,
            fresh: None,
            input,
            answering: None,
            sending: false,
            deleting: None,
            is_asking_to_delete: false,
            width: px(0.),
            scroll: ScrollHandle::new(),
            _watching: watching,
        }
    }

    /// Signing in changes what one can do here, and which of them one likes.
    fn follow_account(
        &mut self,
        library: Entity<Library>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let user = library.read(cx).user_id();
        if self.user != user {
            self.user = user;
            self.telling.clear();
            let thread = self.thread.take();
            self.turn_to(thread, window, cx);
        }
        cx.notify();
    }

    /// Goes on with what people wrote about something else, from the
    /// beginning. What was typed and not sent stays, but answers nobody.
    pub fn turn_to(&mut self, thread: Option<Thread>, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread == thread {
            return;
        }
        self.thread = thread;
        // What was asked for is about the other one.
        self.asking = [Task::ready(()), Task::ready(())];
        (self.hot, self.latest) = (Lane::default(), Lane::default());
        (self.order, self.count) = (CommentOrder::Hot, 0);
        self.unfolded.clear();
        (self.popped, self.fresh, self.deleting) = (None, None, None);
        self.is_asking_to_delete = false;
        self.stop_answering(window, cx);
        self.to_top();
        self.load(CommentOrder::Hot, cx);
    }

    fn to_top(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    /// Lays texts out for a page that gives it so much room.
    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    /// How many there are, once that is known.
    pub fn count(&self) -> Option<u64> {
        let is_known = self.hot.items.value().is_some() || self.latest.items.value().is_some();
        is_known.then_some(self.count)
    }

    fn lane(&mut self, order: CommentOrder) -> &mut Lane {
        match order {
            CommentOrder::Hot => &mut self.hot,
            CommentOrder::Latest => &mut self.latest,
        }
    }

    fn load(&mut self, order: CommentOrder, cx: &mut Context<Self>) {
        let Some(thread) = self.thread else {
            return;
        };
        self.lane(order).items.begin();
        cx.notify();
        let answer = services(cx).ask(|it| it.comments(thread, order, None));
        self.asking[order as usize] = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let answer = answer.map(|comments| {
                    this.count = comments.count;
                    this.lane(order).next = comments.page.next;
                    comments.page.items
                });
                // Nothing stands out yet: then the newest are all there is.
                let is_plain =
                    order == CommentOrder::Hot && matches!(&answer, Ok(items) if items.is_empty());
                this.lane(order).items.finish(answer);
                if let Some((_, at)) = &mut this.fresh {
                    *at = Instant::now();
                }
                if is_plain && this.order == CommentOrder::Hot {
                    this.show(CommentOrder::Latest, cx);
                }
                cx.notify();
            });
        });
    }

    fn show(&mut self, order: CommentOrder, cx: &mut Context<Self>) {
        if self.order != order {
            self.to_top();
        }
        self.order = order;
        if matches!(self.lane(order).items.phase(), Phase::Idle) {
            self.load(order, cx);
        }
        cx.notify();
    }

    fn load_more(&mut self, cx: &mut Context<Self>) {
        let (order, thread) = (self.order, self.thread);
        let lane = self.lane(order);
        if lane.more.is_some() {
            return;
        }
        let (Some(from), Some(thread)) = (lane.next.clone(), thread) else {
            return;
        };
        let answer = services(cx).ask(|it| it.comments(thread, order, Some(from)));
        let more = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                let lane = this.lane(order);
                lane.more.take().into_iter().for_each(Task::detach);
                match answer {
                    Ok(comments) => {
                        lane.next = comments.page.next;
                        if let Some(items) = lane.items.value_mut() {
                            // Some may have moved from one page to the next.
                            let there: HashSet<_> = items.iter().map(|it| it.id).collect();
                            let new = comments.page.items.into_iter();
                            items.extend(new.filter(|comment| !there.contains(&comment.id)));
                        }
                    }
                    Err(error) => toast(cx, words::failed(text::comments::more_failed(), &error)),
                }
                cx.notify();
            });
        });
        self.lane(order).more = Some(more);
        cx.notify();
    }

    fn set_liked(&mut self, id: CommentId, liked: bool, cx: &mut Context<Self>) {
        let Some(thread) = self.thread else {
            return;
        };
        self.popped = Some((id, Instant::now()));
        switch::set(LikedComment(thread, id), liked, self, cx);
    }

    fn answer(&mut self, comment: &Comment, window: &mut Window, cx: &mut Context<Self>) {
        let name = comment.author.name.clone();
        self.answering = Some((comment.id, name.clone()));
        self.input.update(cx, |input, cx| {
            input.set_placeholder(text::comments::reply_to(name), window, cx);
        });
        self.input.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    fn stop_answering(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.answering = None;
        self.input.update(cx, |input, cx| {
            input.set_placeholder(text::comments::write(), window, cx);
        });
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text: Arc<str> = self.input.read(cx).value().trim().into();
        let Some(thread) = self.thread.filter(|_| !text.is_empty() && !self.sending) else {
            return;
        };
        self.sending = true;
        cx.notify();
        let answer = services(cx).ask(|it| match &self.answering {
            Some((comment, _)) => it.reply_to_comment(thread, *comment, text),
            None => it.add_comment(thread, text),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match answer {
                    Ok(comment) => {
                        this.input
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        this.stop_answering(window, cx);
                        if this.thread != Some(thread) {
                            return;
                        }
                        this.to_top();
                        this.fresh = Some((comment.id, Instant::now()));
                        this.count += 1;
                        this.order = CommentOrder::Latest;
                        match this.latest.items.value_mut() {
                            Some(items) => items.insert(0, comment),
                            // It comes with the others.
                            None => this.load(CommentOrder::Latest, cx),
                        }
                    }
                    // What was written stays in the field.
                    Err(error) => toast(cx, words::failed(text::comments::not_sent(), &error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        self.is_asking_to_delete = false;
        cx.notify();
        let (Some(id), Some(thread)) = (self.deleting, self.thread) else {
            return;
        };
        let answer = services(cx).ask(|it| it.delete_comment(thread, id));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(()) => {
                        for lane in [&mut this.hot, &mut this.latest] {
                            if let Some(items) = lane.items.value_mut() {
                                items.retain(|comment| comment.id != id);
                            }
                        }
                        if this.thread == Some(thread) {
                            this.count = this.count.saturating_sub(1);
                        }
                        toast(
                            cx,
                            Toast::new(text::comments::deleted()).icon(IconName::Trash),
                        );
                    }
                    Err(error) => toast(cx, words::failed(text::comments::not_deleted(), &error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // Drawing.

    /// The line to write in, or the way to be able to.
    fn compose(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let me = services(cx).library.read(cx).user().cloned();
        let theme = cx.theme();
        let line = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .py(px(6.))
            .pl(px(8.))
            .pr(px(6.))
            .rounded_full()
            .bg(theme.ink(0.06))
            .border_1()
            .border_color(theme.border)
            .text_size(theme.text_small);
        let Some(me) = me else {
            return line
                .child(Avatar::new(px(28.)))
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.text_tertiary)
                        .child(text::comments::sign_in_first()),
                )
                .child(
                    Button::new("sign-in", text::common::sign_in())
                        .variant(ButtonVariant::Primary)
                        .small()
                        .round()
                        .on_click(|_, _, cx| login::open(cx)),
                );
        };
        let is_empty = self.input.read(cx).value().trim().is_empty();
        let is_answering = self.answering.is_some();
        let focus = self.input.focus_handle(cx);
        line.cursor_text()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx);
                // Keeps a focusable ancestor from taking the focus back.
                window.prevent_default();
            })
            .child(account::avatar(&me.user, 28., window, cx))
            .child(
                clipboard::serve(div(), &self.input, cx)
                    .flex_1()
                    .min_w_0()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                        match &*event.keystroke.key {
                            "enter" => this.send(window, cx),
                            "escape" if is_answering => this.stop_answering(window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .child(Input::new(&self.input)),
            )
            .child(
                Button::new(
                    "send",
                    if self.sending {
                        text::comments::sending()
                    } else {
                        text::comments::send()
                    },
                )
                .variant(ButtonVariant::Primary)
                .small()
                .round()
                .disabled(is_empty || self.sending)
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
    }

    fn head(&self, cx: &mut Context<Self>) -> Div {
        let orders = self.orders(cx);
        let theme = cx.theme();
        div()
            .min_h(px(40.))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(text::comments::total(self.count)),
            )
            .child(orders)
    }

    fn orders(&self, cx: &mut Context<Self>) -> Segmented {
        let has_hot = (self.hot.items.value()).is_none_or(|items| !items.is_empty());
        let orders = [text::comments::popular(), text::common::latest()];
        let orders = &orders[usize::from(!has_hot)..];
        let selected = if has_hot { self.order as usize } else { 0 };
        let this = cx.entity();
        Segmented::new("order", selected)
            .items(orders.iter().copied())
            .on_change(move |index, _, cx| {
                if has_hot {
                    let order = [CommentOrder::Hot, CommentOrder::Latest][index];
                    this.update(cx, |this, cx| this.show(order, cx));
                }
            })
    }

    /// Whether a text is longer than what is shown of it.
    fn is_long(&self, text: &str, script: Script, window: &Window, cx: &App) -> bool {
        let theme = cx.theme();
        // Beside the avatar, and within the margins of the list.
        let width = self.width - px(32. + 10.);
        // Most are far from it, also with nothing but wide characters.
        let most = text.chars().count() as f32 * theme.text_body.as_f32();
        if !text.contains('\n') && most <= width.as_f32() * FOLDED as f32 {
            return false;
        }
        let run = TextRun {
            len: text.len(),
            font: theme.font_for(script),
            color: theme.text,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window.text_system().shape_text(
            text.to_owned().into(),
            theme.text_body,
            &[run],
            Some(width),
            None,
        );
        let Ok(lines) = lines else {
            return false;
        };
        let count = |line: &gpui::WrappedLine| line.wrap_boundaries().len() + 1;
        lines.iter().map(count).sum::<usize>() > FOLDED
    }

    fn comment(
        &self,
        comment: &Comment,
        is_first: bool,
        calendar: &Calendar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let id = comment.id;
        let author = comment.author.clone();
        let picture = account::avatar(&author, 32., window, cx);
        let is_mine =
            (services(cx).library.read(cx).user()).is_some_and(|me| me.user.id == author.id);
        let script = scripts::sentence(&comment.text, cx);
        let is_long = self.is_long(&comment.text, script, window, cx);
        let is_open = self.unfolded.contains(&id);
        let come = (self.fresh)
            .filter(|(fresh, _)| *fresh == id)
            .map(|(_, at)| motion::since(at, ENTER, motion::EMPHASIZED_OUT, window, cx));
        let scale = (self.popped)
            .filter(|(popped, _)| *popped == id)
            .map_or(1., |(_, at)| motion::pop(at, window, cx));
        let theme = cx.theme();
        let person = author.id;
        let go = move |_: &mut Window, cx: &mut App| {
            navigator::go(Route::Person(person), cx);
        };
        let who = div()
            .flex()
            .items_center()
            .gap(px(5.))
            .min_w_0()
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .child(
                div()
                    .min_w_0()
                    .font_weight(FontWeight::MEDIUM)
                    .child(LinkText::new("name").link(author.name.clone(), go)),
            )
            .children(comment.by_member.then(account::member));
        let text = div()
            .line_height(relative(TEXT_LINE))
            .when(is_long && !is_open, |text| {
                text.line_clamp(FOLDED).text_ellipsis()
            })
            .child(Wording::new(comment.text.clone(), script));
        let unfold = is_long.then(|| {
            div()
                .id("unfold")
                .self_start()
                .cursor_pointer()
                .text_size(theme.text_small)
                .text_color(theme.accent)
                .hover(|style| style.underline())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.unfolded.remove(&id) {
                        this.unfolded.insert(id);
                    }
                    cx.notify();
                }))
                .child(if is_open {
                    text::common::collapse()
                } else {
                    text::common::unfold()
                })
        });
        let quote = comment.quote.as_ref().map(|quote| {
            let text: Wording = match &quote.text {
                Some(text) => {
                    // The name is on the same line.
                    let script = scripts::sentence(text, cx).of_beside([&*quote.author.name]);
                    Wording::new(text::comments::quote(&quote.author.name, text), script)
                }
                None => text::comments::quote_deleted(&quote.author.name).into(),
            };
            div()
                .py(px(6.))
                .px(px(10.))
                .rounded(theme.radius_sm)
                .bg(theme.ink(0.06))
                .text_size(theme.text_small)
                .line_height(relative(1.5))
                .text_color(theme.text_secondary)
                .child(text)
        });
        let place = comment.place.as_ref().map(text::comments::from_place);
        let act = |name: &'static str, locked: bool| {
            let (hover, ink) = (theme.hover, theme.text_secondary);
            div()
                .id(name)
                .h(px(26.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(4.))
                .rounded(theme.radius_sm)
                .map(|act| {
                    if locked {
                        act.opacity(0.4)
                    } else {
                        act.cursor_pointer()
                            .hover(move |style| style.bg(hover).text_color(ink))
                    }
                })
        };
        let no_reply = account::locked(Act::Reply, cx);
        let no_thumb = account::locked(Act::Thumb, cx);
        let answered = comment.clone();
        let reply = if is_mine {
            act("delete", false)
                .child(text::common::delete())
                .on_click(cx.listener(move |this, _, _, cx| {
                    (this.deleting, this.is_asking_to_delete) = (Some(id), true);
                    cx.notify();
                }))
                .into_any_element()
        } else {
            let reply = act("reply", no_reply.is_some()).child(text::comments::reply());
            match no_reply {
                Some(why) => tipped("reply-why", why, reply).into_any_element(),
                None => reply
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.answer(&answered, window, cx);
                    }))
                    .into_any_element(),
            }
        };
        let liked = comment.liked;
        let ink = if liked {
            theme.accent
        } else {
            theme.text_tertiary
        };
        let thumb = act("like", no_thumb.is_some())
            .text_color(ink)
            .child(
                div()
                    .size(px(14.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        Icon::new(IconName::ThumbsUp)
                            .size(px(14. * scale))
                            .color(ink),
                    ),
            )
            .children((comment.like_count > 0).then(|| format::count(comment.like_count)));
        let thumb = match no_thumb {
            Some(why) => tipped("like-why", why, thumb).into_any_element(),
            None => thumb
                .on_click(cx.listener(move |this, _, _, cx| this.set_liked(id, !liked, cx)))
                .into_any_element(),
        };
        let foot = div()
            .min_h(px(26.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_caption)
            .text_color(theme.text_tertiary)
            .child(calendar.moment(comment.posted_at))
            .children(place)
            .child(div().flex_1())
            .child(reply)
            .child(thumb);
        let avatar = div()
            .id("avatar")
            .flex_none()
            .cursor_pointer()
            .on_click(move |_, window, cx| go(window, cx))
            .child(picture);
        div()
            .id(("comment", id.0))
            .relative()
            .flex()
            .gap(px(10.))
            .py(px(10.))
            .px(px(6.))
            .when(!is_first, |item| {
                item.border_t_1().border_color(theme.divider)
            })
            .when_some(come, |item, come| {
                item.top(px(8. * (1. - come))).opacity(come)
            })
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(who)
                    .child(text)
                    .children(unfold)
                    .children(quote)
                    .child(foot),
            )
            .into_any_element()
    }

    /// What comes after the last one.
    fn end(&self, lane: &Lane, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme();
        let is_hot = self.order == CommentOrder::Hot;
        if lane.next.is_some() {
            let is_loading = lane.more.is_some();
            let (pressed, text) = (theme.pressed, theme.text);
            let label = match (is_loading, is_hot) {
                (true, _) => text::common::loading(),
                (false, true) => text::comments::more_popular(),
                (false, false) => text::common::load_more(),
            };
            return div()
                .id("more")
                .h(px(36.))
                .my(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(theme.radius_md)
                .bg(theme.hover)
                .text_size(theme.text_small)
                .text_color(theme.text_secondary)
                .when(!is_loading, |more| {
                    more.cursor_pointer()
                        .hover(move |style| style.bg(pressed).text_color(text))
                })
                .children(is_loading.then(|| Spinner::new(px(14.), theme.text_secondary)))
                .child(label)
                .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
                .into_any_element();
        }
        let this = cx.entity();
        let theme = cx.theme();
        let end = div()
            .pt(px(14.))
            .pb(px(6.))
            .flex()
            .justify_center()
            .text_size(theme.text_caption)
            .text_color(theme.text_tertiary);
        if !is_hot {
            return end.child(text::common::no_more()).into_any_element();
        }
        let (accent, latest) = (theme.accent, CommentOrder::Latest);
        end.child(text::comments::no_more_popular())
            .child(
                div()
                    .id("latest")
                    .cursor_pointer()
                    .text_color(accent)
                    .hover(|style| style.underline())
                    .on_click(move |_, _, cx| this.update(cx, |this, cx| this.show(latest, cx)))
                    .child(text::comments::no_more_popular_see_latest()),
            )
            .into_any_element()
    }

    fn pending() -> Div {
        const WIDTHS: [[f32; 3]; 5] = [
            [0.34, 0.92, 0.6],
            [0.28, 0.8, 0.],
            [0.4, 0.96, 0.74],
            [0.3, 0.7, 0.],
            [0.36, 0.88, 0.52],
        ];
        div().children(WIDTHS.map(|widths| {
            let bars = widths.into_iter().filter(|width| *width > 0.);
            let bar = |width| Skeleton::bar(relative(width), px(10.));
            div()
                .flex()
                .gap(px(10.))
                .py(px(12.))
                .px(px(6.))
                .child(Skeleton::new().flex_none().size(px(32.)).rounded_full())
                .child(
                    div()
                        .flex_1()
                        .pt(px(3.))
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .children(bars.map(bar)),
                )
        }))
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> Body {
        let lane = match self.order {
            CommentOrder::Hot => &self.hot,
            CommentOrder::Latest => &self.latest,
        };
        let Some(items) = lane.items.value() else {
            return match lane.items.error() {
                Some(error) => Body::Note(
                    Message::new(IconName::CircleAlert, text::comments::not_loaded())
                        .text(words::trouble(error))
                        .action(
                            Button::new("retry", text::common::retry())
                                .icon(IconName::RotateCw)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let order = this.order;
                                    this.load(order, cx);
                                })),
                        ),
                ),
                None => Body::Pending(Self::pending()),
            };
        };
        if items.is_empty() {
            let text = if account::is_signed_in(cx) {
                text::comments::none_hint()
            } else {
                text::comments::none_hint_signed_out()
            };
            return Body::Note(
                Message::new(IconName::MessageCircle, text::comments::none()).text(text),
            );
        }
        let calendar = Calendar::now();
        let is_hot = self.order == CommentOrder::Hot;
        let rows: Vec<_> = (items.iter().enumerate())
            .map(|(at, comment)| self.comment(comment, at == 0, &calendar, window, cx))
            .collect();
        let end = self.end(lane, cx);
        let theme = cx.theme();
        let section = div()
            .pt(px(10.))
            .pb(px(4.))
            .px(px(6.))
            .text_size(theme.text_caption)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_tertiary)
            .child(if is_hot {
                text::comments::popular_title()
            } else {
                text::comments::latest_title()
            });
        Body::List(div().child(section).children(rows).child(end))
    }

    /// Asks before one is deleted.
    fn question(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (this, close) = (cx.entity(), cx.entity());
        ConfirmDialog::new("delete-comment", self.is_asking_to_delete)
            .title(text::comments::ask_delete())
            .description(text::comments::ask_delete_text())
            .confirm_label(text::common::delete())
            .danger(true)
            .on_confirm(move |_, cx| this.update(cx, |this, cx| this.delete(cx)))
            .on_close(move |_, cx| {
                close.update(cx, |this, cx| {
                    this.is_asking_to_delete = false;
                    cx.notify();
                });
            })
    }
}

/// What there is instead of the comments, or they themselves.
enum Body {
    /// Rows of the same shape.
    Pending(Div),
    Note(Message),
    List(Div),
}

const ENTER: std::time::Duration = std::time::Duration::from_millis(360);

#[derive(Clone)]
struct LikedComment(Thread, CommentId);

impl Switch for LikedComment {
    type Owner = Comments;
    type Key = (Thread, CommentId);

    fn key(&self) -> Self::Key {
        (self.0, self.1)
    }

    fn telling(comments: &mut Comments) -> &mut Telling<Self::Key> {
        &mut comments.telling
    }

    fn turn(&self, liked: bool, comments: &mut Comments) -> bool {
        for lane in [&mut comments.hot, &mut comments.latest] {
            let items = lane.items.value_mut().into_iter().flatten();
            for comment in items.filter(|it| it.id == self.1 && it.liked != liked) {
                comment.liked = liked;
                comment.like_count = if liked {
                    comment.like_count + 1
                } else {
                    comment.like_count.saturating_sub(1)
                };
            }
        }
        true
    }

    fn tell(&self, liked: bool, cx: &App) -> Answer<()> {
        services(cx).ask(|it| it.set_comment_liked(self.0, self.1, liked))
    }

    fn refused(&self, liked: bool, error: Error, _: &mut Comments, cx: &mut Context<Comments>) {
        let title = if liked {
            text::common::not_thumbed()
        } else {
            text::common::not_unthumbed()
        };
        toast(cx, words::failed(title, &error));
    }
}

impl Render for Comments {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compose = self.compose(window, cx).mt(px(4.)).mb(px(10.));
        let page = div().child(compose);
        let page = match self.body(window, cx) {
            Body::Pending(rows) => page.child(rows.pt(px(40.))),
            Body::Note(note) => page.child(note),
            Body::List(list) => page.child(self.head(cx)).child(list.mx(px(-6.))),
        };
        page.child(self.question(cx))
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_model::SongId;

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn another_account_likes_other_comments(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let library = cx.read(|cx| services(cx).library.clone());
        let thread = Thread::Song(SongId(100_001));
        let (comments, cx) = cx.add_window_view(|window, cx| Comments::new(thread, window, cx));
        let is_there = |it: &Comments, _: &App| it.hot.items.value().is_some();
        made_up::until(cx, "the comments", |cx| comments.read_with(cx, is_there));

        library.update(cx, |library, cx| library.set_account(None, cx));
        assert!(!comments.read_with(cx, is_there));
        made_up::until(cx, "those for nobody", |cx| {
            comments.read_with(cx, is_there)
        });
    }
}
