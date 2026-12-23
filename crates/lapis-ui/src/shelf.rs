//! A horizontally scrolling row of items that is wider than the page.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Effect, ElementId, IntoElement, LinearMask, MouseButton, Pixels, RenderOnce,
    ScrollHandle, Window, div, mask_stop, point, prelude::*, px, relative, with_effect,
};

use crate::floating;
use crate::{
    ActiveTheme, CardShape, ComponentMeta, ComponentUse, Icon, IconName, component_meta, metrics,
    motion, page_width,
};

static META: ComponentMeta = component_meta!("Shelf");

/// Width of the fade at an edge that has more items beyond it.
const FADE: f32 = 44.;
const GROUP: &str = "shelf";
/// How long it takes to scroll to the next items.
const LEAF: Duration = Duration::from_millis(420);
/// Fraction of the visible width that a button scrolls by.
const PAGE: f32 = 0.9;

type Build = Box<dyn Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement>;

/// Widths of the items, and the gaps between them.
enum Widths {
    /// The same as cards of this shape in a grid.
    Cards(CardShape),
    Each {
        width: Pixels,
        gap: Pixels,
    },
    Own {
        widths: Vec<Pixels>,
        gap: Pixels,
    },
}

/// By default, it is as wide as the page and starts at the page margin. Only the
/// visible items are built.
#[derive(IntoElement)]
pub struct Shelf {
    id: ElementId,
    count: usize,
    widths: Widths,
    /// Width of the whole shelf, if it does not fill the page.
    room: Option<Pixels>,
    margins: (f32, f32),
    /// How far above its middle the buttons are, to center them on the pictures.
    lift: f32,
    build: Build,
    usage: ComponentUse,
}

#[derive(Default)]
struct Place {
    scroll: ScrollHandle,
    /// Running scroll animation: from, to, and when it started.
    leaf: Cell<Option<(f32, f32, Instant)>>,
}

impl Shelf {
    /// `build` creates the item at an index in the given width.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        count: usize,
        build: impl Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            widths: Widths::Cards(CardShape::Square),
            room: None,
            margins: (metrics::GUTTER, metrics::GUTTER),
            lift: 26.,
            build: Box::new(build),
            usage: ComponentUse::new(&META),
        }
    }

    pub fn shape(mut self, shape: CardShape) -> Self {
        self.widths = Widths::Cards(shape);
        self
    }

    /// Gives all items the same width.
    pub fn each(mut self, width: Pixels, gap: Pixels) -> Self {
        self.widths = Widths::Each { width, gap };
        self
    }

    /// Gives every item its own width.
    pub fn widths(mut self, widths: Vec<Pixels>, gap: Pixels) -> Self {
        self.count = widths.len();
        self.widths = Widths::Own { widths, gap };
        self
    }

    /// For a shelf beside something else: sets its width and inner margins.
    pub fn within(mut self, room: Pixels, left: Pixels, right: Pixels) -> Self {
        self.room = Some(room);
        self.margins = (left.as_f32(), right.as_f32());
        self
    }

    /// How far above its middle the buttons are placed.
    pub fn lift(mut self, lift: f32) -> Self {
        self.lift = lift;
        self
    }
}

impl RenderOnce for Shelf {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let place = window
            .use_keyed_state((self.id.clone(), "place"), cx, |_, _| {
                Rc::new(Place::default())
            })
            .read(cx)
            .clone();
        if let Some((from, to, since)) = place.leaf.get() {
            let part = motion::since(since, LEAF, motion::EMPHASIZED_OUT, window, cx);
            place
                .scroll
                .set_offset(point(px(-(from + (to - from) * part)), px(0.)));
            if part >= 1. {
                place.leaf.set(None);
            }
        }
        let width = self.room.unwrap_or_else(|| page_width(window, cx)).as_f32();
        let (widths, gap): (Vec<f32>, f32) = match self.widths {
            Widths::Cards(shape) => {
                let columns = shape.columns(window, cx);
                (
                    vec![columns.each.as_f32(); self.count],
                    columns.gap.as_f32(),
                )
            }
            Widths::Each { width, gap } => (vec![width.as_f32(); self.count], gap.as_f32()),
            Widths::Own { widths, gap } => {
                (widths.iter().map(|it| it.as_f32()).collect(), gap.as_f32())
            }
        };
        let (left, right) = self.margins;
        let mut end = left;
        let starts: Vec<f32> = widths
            .iter()
            .map(|width| {
                let start = end;
                end += width + gap;
                start
            })
            .collect();
        let all = end - if widths.is_empty() { 0. } else { gap } + right;
        let most = (all - width).max(0.);
        let at = (-place.scroll.offset().x.as_f32()).clamp(0., most);
        let (before, after) = (at > 1., at < most - 1.);

        let first = (0..widths.len())
            .position(|index| starts[index] + widths[index] > at)
            .unwrap_or(0);
        let count = (first..widths.len())
            .take_while(|&index| starts[index] < at + width)
            .count();
        let items: Vec<_> = (first..first + count)
            .map(|index| {
                let width = px(widths[index]);
                div()
                    // Items may use the same ids for their children.
                    .id(index)
                    .flex_none()
                    .w(width)
                    .child((self.build)(index, width, window, cx))
            })
            .collect();
        let row = div()
            .id(self.id.clone())
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&place.scroll)
            .on_scroll({
                let place = place.clone();
                move |_, window, cx| {
                    place.leaf.set(None);
                    floating::scrolled(window, cx);
                }
            })
            .child(
                div()
                    .w(px(all))
                    .pl(px(starts.get(first).copied().unwrap_or(left)))
                    .pt(px(2.))
                    .pb(px(4.))
                    .flex()
                    .gap(px(gap))
                    .children(items),
            );
        let edge = |fades: bool| if fades { FADE / width } else { 0. };
        let mask = LinearMask::new(
            point(px(0.), px(0.)),
            point(px(width), px(0.)),
            &[
                mask_stop(0., if before { 0. } else { 1. }),
                mask_stop(edge(before), 1.),
                mask_stop(1. - edge(after), 1.),
                mask_stop(1., if after { 0. } else { 1. }),
            ],
        );
        let row = with_effect(row, Effect::new().mask(mask));

        let theme = cx.theme();
        // Offsets at which an item begins.
        let on_at = (starts.iter())
            .map(|start| start - left)
            .rfind(|start| *start <= at + width * PAGE && *start > at + 1.);
        let back_at = (starts.iter())
            .map(|start| start - left)
            .find(|start| *start >= at - width * PAGE);
        let on_at = on_at.unwrap_or(at + width * PAGE).clamp(0., most);
        let back_at = back_at.unwrap_or(0.).clamp(0., most);
        let lift = self.lift;
        let button = |id: &'static str, icon, there: bool, to: f32| {
            let place = place.clone();
            let hover = theme.pressed;
            there.then(|| {
                div()
                    .id(id)
                    .absolute()
                    .top(relative(0.5))
                    .mt(px(-lift))
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.floating)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow(theme.shadow_floating())
                    .cursor_pointer()
                    // Not occluding: the shelf would no longer count as hovered,
                    // and the button would disappear from under the pointer.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .invisible()
                    .group_hover(GROUP, |style| style.visible())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .hover(move |style| style.bg(hover)),
                    )
                    .child(Icon::new(icon).size(px(18.)).color(theme.text))
                    .on_click(move |_, window, _| {
                        place.leaf.set(Some((at, to, Instant::now())));
                        window.refresh();
                    })
            })
        };
        let back =
            button("back", IconName::ChevronLeft, before, back_at).map(|it| it.left(px(10.)));
        let on = button("on", IconName::ChevronRight, after, on_at).map(|it| it.right(px(10.)));
        let shelf = div()
            .group(GROUP)
            .relative()
            .w(px(width))
            .child(row)
            .children(back)
            .children(on);
        self.usage.tag(shelf)
    }
}
