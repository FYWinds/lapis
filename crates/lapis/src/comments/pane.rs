//! Comments on the current track or another item, in a pane of fixed height: the
//! number of comments and the sort order at the top, a list that scrolls on its
//! own, and the input field always at the bottom.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, Entity, Pixels, Render, Subscription, Window};
use gpui::{div, prelude::*, px};
use lapis_model::{Thread, Track};
use lapis_ui::{ActiveTheme, BarButton, FadingEnd, IconName, Message, format};

use super::{Body, Comments};
use crate::services::services;
use crate::text;

/// Where a pane is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Below a tab that already names it.
    Panel,
    /// On its own, with a title and a close button.
    Sheet,
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// Shows the comments on an item, or follows the current track while it is on
/// screen. Several panes can share one [`Comments`], so that a draft typed in one
/// of them also appears in the others.
pub struct CommentsPane {
    comments: Entity<Comments>,
    /// `None` for the current track.
    fixed: Option<Thread>,
    surface: Surface,
    width: Pixels,
    close: Option<Close>,
    _watching: [Subscription; 2],
}

/// The comment thread of the current track.
fn thread(cx: &App) -> Option<Thread> {
    let playback = services(cx).playback.read(cx);
    match playback.track()? {
        Track::Song(id) => Some(Thread::Song(id)),
        Track::Episode(id) => Some(Thread::Episode(id)),
        // The online song that the file was matched to.
        Track::File(_) => {
            let song = playback.song().filter(|song| song.id.0 != 0)?;
            Some(Thread::Song(song.id))
        }
    }
}

impl CommentsPane {
    /// Pass [`Comments::empty`], or the comments of another pane.
    pub fn new(comments: Entity<Comments>, surface: Surface, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        Self {
            _watching: [
                cx.observe(&comments, |_, _, cx| cx.notify()),
                cx.observe(&playback, |this, _, cx| {
                    if this.comments.read(cx).thread != this.thread(cx) {
                        cx.notify();
                    }
                }),
            ],
            comments,
            fixed: None,
            surface,
            width: px(0.),
            close: None,
        }
    }

    /// Shows this thread instead of the one of the current track.
    pub fn on(mut self, thread: Thread) -> Self {
        self.fixed = Some(thread);
        self
    }

    fn thread(&self, cx: &App) -> Option<Thread> {
        self.fixed.or_else(|| thread(cx))
    }

    /// Number of comments on the item, once loaded in this pane.
    pub fn count(&self, cx: &App) -> Option<u64> {
        let comments = self.comments.read(cx);
        comments
            .count()
            .filter(|_| comments.thread == self.thread(cx))
    }

    /// Sets the width available to the pane.
    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    /// Sets the action of the close button of a sheet.
    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.close = Some(Rc::new(close));
        self
    }

    pub fn comments(&self) -> &Entity<Comments> {
        &self.comments
    }
}

/// Padding beside the list, and beside its rows.
const LEFT: f32 = 14.;
const RIGHT: f32 = 12.;
const ROW: f32 = 6.;

impl Comments {
    fn pane_head(
        &self,
        surface: Surface,
        close: Option<Close>,
        is_loaded: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let orders = is_loaded.then(|| self.orders(cx));
        let theme = cx.theme();
        let is_sheet = surface == Surface::Sheet;
        let total = is_loaded.then(|| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(if is_sheet {
                    format::count(self.count)
                } else {
                    text::comments::total(self.count)
                })
        });
        let head = div().flex_none().flex().items_center().gap(px(8.));
        let head = if is_sheet {
            head.min_h(px(46.))
                .pt(px(12.))
                .pb(px(6.))
                .pl(px(18.))
                .pr(px(10.))
                .child(
                    div()
                        .text_size(theme.text_emphasis)
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(text::common::comments()),
                )
        } else {
            head.min_h(px(40.))
                .pt(px(6.))
                .pb(px(2.))
                .pl(px(20.))
                .pr(px(16.))
        };
        head.children(total)
            .child(div().flex_1())
            .children(orders)
            .children(close.map(|close| {
                BarButton::new("close-comments", IconName::X)
                    .tooltip(text::common::close())
                    .act(move |window, cx| {
                        close(window, cx);
                        None
                    })
            }))
    }

    fn pane(
        &mut self,
        surface: Surface,
        close: Option<Close>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let around = |note: Message| {
            let middle = div().size_full().flex().flex_col().justify_center();
            middle.child(note).into_any_element()
        };
        let body = match self.thread {
            Some(_) => self.body(window, cx),
            None => Body::Note(
                Message::new(IconName::MessageCircle, text::comments::not_possible())
                    .text(text::comments::not_possible_hint()),
            ),
        };
        let is_loaded = matches!(body, Body::List(_));
        let list = match body {
            Body::Note(note) => around(note),
            Body::Pending(rows) => {
                let place = div().size_full().overflow_hidden();
                let rows = place.pl(px(LEFT)).pr(px(RIGHT)).child(rows);
                FadingEnd::new(px(22.), rows).into_any_element()
            }
            Body::List(list) => {
                let rows = div()
                    .id("comments")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pl(px(LEFT))
                    .pr(px(RIGHT))
                    .pb(px(18.))
                    .child(list);
                FadingEnd::new(px(22.), rows)
                    .start(px(0.), px(10.))
                    .into_any_element()
            }
        };
        let head = self.pane_head(surface, close, is_loaded, cx);
        let compose = self.thread.map(|_| {
            let compose = self.compose(window, cx);
            compose.flex_none().mt(px(4.)).mx(px(12.)).mb(px(12.))
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(head)
            .child(div().relative().flex_1().min_h_0().child(list))
            .children(compose)
            .child(self.question(cx))
            .into_any_element()
    }
}

impl Render for CommentsPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (thread, surface, close) = (self.thread(cx), self.surface, self.close.clone());
        let width = self.width - px(LEFT + RIGHT + 2. * ROW);
        self.comments.update(cx, |comments, cx| {
            comments.turn_to(thread, window, cx);
            comments.set_width(width);
            comments.pane(surface, close, window, cx)
        })
    }
}
