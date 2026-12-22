//! Comments on what plays, for a place of a fixed height: how many there are
//! and the order on top, a list that scrolls by itself, and the line to write
//! in always at the bottom.

use std::rc::Rc;

use gpui::{AnyElement, App, Context, Entity, Pixels, Render, Subscription, Window};
use gpui::{div, prelude::*, px};
use lapis_model::{Thread, Track};
use lapis_ui::{ActiveTheme, BarButton, FadingEnd, IconName, Message, format, format::thousands};

use super::{Body, Comments};
use crate::services::services;

/// Where a pane is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// Under a tab that says what it is.
    Panel,
    /// By itself, with a title and a way to close it.
    #[cfg_attr(not(test), allow(dead_code, reason = "comes with the full page"))]
    Sheet,
}

type Close = Rc<dyn Fn(&mut Window, &mut App)>;

/// Shows comments, and has them follow the current track for as long as it is
/// on screen. Several panes can share one [`Comments`], so that what is typed
/// in one of them is there in the others.
pub struct CommentsPane {
    comments: Entity<Comments>,
    surface: Surface,
    width: Pixels,
    close: Option<Close>,
    _watching: [Subscription; 2],
}

/// What the current track is called where people write about it.
fn thread(cx: &App) -> Option<Thread> {
    let playback = services(cx).playback.read(cx);
    match playback.track()? {
        Track::Song(id) => Some(Thread::Song(id)),
        Track::Episode(id) => Some(Thread::Episode(id)),
        // The song a file was found to be.
        Track::File(_) => {
            let song = playback.song().filter(|song| song.id.0 != 0)?;
            Some(Thread::Song(song.id))
        }
    }
}

impl CommentsPane {
    /// Give it [`Comments::empty`], or those of another pane.
    pub fn new(comments: Entity<Comments>, surface: Surface, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        Self {
            _watching: [
                cx.observe(&comments, |_, _, cx| cx.notify()),
                cx.observe(&playback, |this, _, cx| {
                    if this.comments.read(cx).thread != thread(cx) {
                        cx.notify();
                    }
                }),
            ],
            comments,
            surface,
            width: px(0.),
            close: None,
        }
    }

    /// How many there are about the current track, once they were loaded here.
    pub fn count(&self, cx: &App) -> Option<u64> {
        let comments = self.comments.read(cx);
        comments.count().filter(|_| comments.thread == thread(cx))
    }

    /// How wide the place for it is.
    pub fn set_width(&mut self, width: Pixels) {
        self.width = width;
    }

    /// What the button at the end of the head of a sheet does.
    #[cfg_attr(not(test), allow(dead_code, reason = "comes with the full page"))]
    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.close = Some(Rc::new(close));
        self
    }

    #[cfg_attr(not(test), allow(dead_code, reason = "comes with the full page"))]
    pub fn comments(&self) -> &Entity<Comments> {
        &self.comments
    }
}

/// The room beside the list, and beside its rows.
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
                    format!("共 {} 条", thousands(self.count as usize))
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
                        .child("评论"),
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
                    .tooltip("关闭")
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
                Message::new(IconName::MessageCircle, "这首歌没有评论")
                    .text("它只在这台电脑上，没有和曲库里的歌对上"),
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
        let (thread, surface, close) = (thread(cx), self.surface, self.close.clone());
        let width = self.width - px(LEFT + RIGHT + 2. * ROW);
        self.comments.update(cx, |comments, cx| {
            comments.turn_to(thread, window, cx);
            comments.set_width(width);
            comments.pane(surface, close, window, cx)
        })
    }
}
