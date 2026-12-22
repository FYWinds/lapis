//! What a page is put into.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, DispatchPhase, ElementId, HitboxBehavior, IntoElement, Pixels, Point,
    RenderOnce, ScrollDelta, ScrollEvent, Window, canvas, div, prelude::*, px,
};
use gpui_base::{spring, transition};

use super::bar::{Grip, scroll_bar};
use super::{BOTTOM, ListGuide, Look, PageScroll};
use crate::floating;
use crate::metrics::{BAR_ROOM, PAGE_LEFT, TOP_BAR};
use crate::text::parts as text;
use crate::tip::tipped;
use crate::toast::has_toasts;
use crate::{ActiveTheme, GlassButton, Icon, IconName, PageRoom, Rgb, motion};

/// One notch of a mouse wheel is three lines, a hundred pixels as in browsers.
const LINE: f32 = 100. / 3.;

type OnWheel = Rc<dyn Fn(Point<Pixels>, f32, &mut Window, &mut App) -> bool>;

/// The scrolling frame of a page. Everything given to it scrolls; it keeps
/// clear of the bars itself.
#[derive(IntoElement)]
pub struct PageFrame {
    id: ElementId,
    scroll: PageScroll,
    look: Look,
    guide: Option<ListGuide>,
    on_wheel: Option<OnWheel>,
    children: Vec<AnyElement>,
    above: Vec<AnyElement>,
}

impl PageFrame {
    /// `id` tells the pages apart; one page has one frame.
    pub fn new(id: impl Into<ElementId>, scroll: &PageScroll) -> Self {
        Self {
            id: id.into(),
            scroll: scroll.clone(),
            look: Look::default(),
            guide: None,
            on_wheel: None,
            children: Vec::new(),
            above: Vec::new(),
        }
    }

    /// Fades this colour of a cover out from the top of the page. Only for a
    /// page that is about one thing with a cover. The shell's
    /// [`PageTint`](crate::PageTint) draws it.
    pub fn tint(mut self, color: Option<Rgb>) -> Self {
        self.look.tint = color;
        self
    }

    /// Puts all of the page, and what is behind the glass around it, into the
    /// light of [these colours](crate::Palette::field).
    pub fn field(mut self, field: Option<([Rgb; 4], f32)>) -> Self {
        self.look.field = field;
        self
    }

    /// Asked about a mouse wheel first, with where the pointer is and how many
    /// pixels it turned by, downwards positive. With `true` something else
    /// moved and the page stays.
    pub fn on_wheel(
        mut self,
        handler: impl Fn(Point<Pixels>, f32, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_wheel = Some(Rc::new(handler));
        self
    }

    /// Helps with getting about in the page's list. Without it the page has
    /// none, or does not show it now.
    pub fn guide(mut self, guide: ListGuide) -> Self {
        self.guide = Some(guide);
        self
    }

    /// Floats over the page and does not scroll with it.
    pub fn above(mut self, element: impl IntoElement) -> Self {
        self.above.push(element.into_any_element());
        self
    }
}

impl ParentElement for PageFrame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for PageFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = self.scroll;
        scroll.0.look.set(self.look);
        scroll.advance(window, cx);
        if scroll.0.seen.replace(scroll.offset()) != scroll.offset() {
            floating::scrolled(window, cx);
        }
        if self.guide.is_none() {
            scroll.0.rows.set(None);
            scroll.0.stuck.set(false);
        }
        let guide = self.guide.unwrap_or_default();
        let grip = Grip {
            scroll: scroll.clone(),
            places: guide.places,
            view: window.current_view(),
        };
        let room = PageRoom::get(cx);

        let on_wheel = self.on_wheel;
        let wheel = {
            let grip = grip.clone();
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        // Only a mouse wheel; a touchpad is smooth by itself.
                        let ScrollDelta::Lines(lines) = event.delta else {
                            grip.scroll.0.glide.set(None);
                            return;
                        };
                        if phase == DispatchPhase::Capture
                            && !event.modifiers.shift
                            && lines.y != 0.
                            && hitbox.should_handle_scroll(window)
                        {
                            cx.stop_propagation();
                            let by = -lines.y * LINE;
                            let is_taken =
                                |on_wheel: &OnWheel| on_wheel(event.position, by, window, cx);
                            if on_wheel.as_ref().is_some_and(is_taken) {
                                return;
                            }
                            grip.scroll.wheel(by);
                            cx.notify(grip.view);
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full()
        };

        // How long the page is shows only when it has been laid out: the bar
        // drawn before that is one frame behind.
        let resized = {
            let (scroll, view) = (scroll.clone(), grip.view);
            let drawn = (scroll.page_height(), scroll.most());
            canvas(
                move |_, window, _| {
                    if (scroll.page_height(), scroll.most()) != drawn {
                        window.on_next_frame(move |_, cx| cx.notify(view));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
        };
        let bar = scroll_bar(&grip, window, cx);
        let locate = locate_button(&grip, guide.playing, window, cx);
        div()
            .id(self.id)
            .relative()
            .size_full()
            .child(wheel)
            .child(
                div()
                    .id("page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    // A swipe to the side belongs to a shelf, or to nobody.
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll.0.handle)
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .min_h_full()
                            .pt(px(TOP_BAR))
                            .pb(px(BAR_ROOM + 16.))
                            .pl(px(PAGE_LEFT))
                            .pr(room.right)
                            .children(self.children),
                    ),
            )
            .children(bar)
            .child(locate)
            .children(self.above)
            .child(resized)
    }
}

/// The button back to the song that plays, while its row is out of sight.
fn locate_button(
    grip: &Grip,
    playing: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let scroll = &grip.scroll;
    let page = scroll.page_height();
    // Above the page's view or below it; nothing while one sees it.
    let way = playing.zip(scroll.0.rows.get()).and_then(|(row, span)| {
        let middle = scroll.row_top(span, row) + 0.5 * span.row - scroll.offset().as_f32();
        if middle < TOP_BAR + span.head {
            Some(IconName::ChevronUp)
        } else if middle > page - BOTTOM {
            Some(IconName::ChevronDown)
        } else {
            None
        }
    });
    let shown = transition(
        "locate",
        if way.is_some() { 1. } else { 0. },
        if way.is_some() {
            motion::fade()
        } else {
            motion::exit()
        },
        window,
        cx,
    );
    // It keeps its direction while it goes.
    let last = window.use_keyed_state("locate-way", cx, |_, _| Cell::new(IconName::ChevronDown));
    if let Some(way) = way {
        last.read(cx).set(way);
    }
    let way = last.read(cx).get();
    // Over the bar for several rows and over a message, never beside them.
    let room = PageRoom::get(cx);
    let clear = match (room.batch, has_toasts(cx)) {
        (true, true) => 100.,
        (false, false) => 0.,
        _ => 52.,
    };
    let clear = spring("locate-clear", clear, motion::quick(), window, cx);
    let layer = div()
        .absolute()
        .right(room.right.max(room.covered) + px(24.))
        .bottom(px(BAR_ROOM + 16. + clear - 8. * (1. - shown)));
    if shown <= 0. {
        return layer;
    }
    let (target, view) = (scroll.clone(), grip.view);
    let ink = cx.theme().text;
    let quiet = cx.theme().text_secondary;
    layer.opacity(shown).child(tipped(
        "locate-tip",
        text::locate_playing(),
        GlassButton::new("locate-playing", px(18.))
            .h(px(36.))
            .pl(px(11.))
            .pr(px(9.))
            .flex()
            .items_center()
            .gap(px(4.))
            .on_click(move |_, _, cx| {
                if let Some(row) = playing {
                    target.reveal_row(row);
                    cx.notify(view);
                }
            })
            .child(Icon::new(IconName::Locate).size(px(17.)).color(ink))
            .child(Icon::new(way).size(px(13.)).color(quiet)),
    ))
}
