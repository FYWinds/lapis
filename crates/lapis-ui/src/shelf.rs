//! A row of pictures wider than the page, to be leafed through.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Effect, ElementId, IntoElement, LinearMask, MouseButton, Pixels, RenderOnce,
    ScrollHandle, Window, div, mask_stop, point, prelude::*, px, with_effect,
};

use crate::{
    ActiveTheme, ComponentMeta, ComponentUse, Icon, IconName, PageRoom, component_meta, metrics,
    motion,
};

static META: ComponentMeta = component_meta!("Shelf");

const GAP: f32 = 20.;
/// How far in what goes on beyond an edge fades.
const FADE: f32 = 44.;
const GROUP: &str = "shelf";
/// How long it takes to go to the next ones.
const LEAF: Duration = Duration::from_millis(420);

type Build = Box<dyn Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement>;

/// It is as wide as the page and begins at its margin.
#[derive(IntoElement)]
pub struct Shelf {
    id: ElementId,
    count: usize,
    build: Build,
    usage: ComponentUse,
}

#[derive(Default)]
struct Place {
    scroll: ScrollHandle,
    /// On its way from one place to another since then.
    leaf: Cell<Option<(f32, f32, Instant)>>,
}

/// How many stand side by side in a page so wide.
fn columns(page: f32) -> usize {
    match page {
        ..480. => 2,
        480. ..660. => 3,
        660. ..860. => 4,
        860. ..1080. => 5,
        1080. ..1300. => 6,
        _ => 7,
    }
}

impl Shelf {
    /// `build` makes one of them, so wide.
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        count: usize,
        build: impl Fn(usize, Pixels, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            build: Box::new(build),
            usage: ComponentUse::new(&META),
        }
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
        let width = window.viewport_size().width.as_f32()
            - metrics::PAGE_LEFT
            - PageRoom::get(cx).right.as_f32();
        let fitting = columns(width);
        let inner = width - 2. * metrics::GUTTER;
        let each = ((inner - GAP * (fitting - 1) as f32) / fitting as f32).max(80.);
        let all = each * self.count as f32
            + GAP * self.count.saturating_sub(1) as f32
            + 2. * metrics::GUTTER;
        let most = (all - width).max(0.);
        let at = (-place.scroll.offset().x.as_f32()).clamp(0., most);
        let (before, after) = (at > 1., at < most - 1.);

        let items: Vec<_> = (0..self.count)
            .map(|index| (self.build)(index, px(each), window, cx))
            .collect();
        let row = div()
            .id(self.id.clone())
            .w_full()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .track_scroll(&place.scroll)
            .on_scroll({
                let place = place.clone();
                move |_, _, _| place.leaf.set(None)
            })
            .child(
                div()
                    .w(px(all))
                    .px(px(metrics::GUTTER))
                    .pt(px(2.))
                    .pb(px(4.))
                    .flex()
                    .gap(px(GAP))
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
        let button = |id: &'static str, icon, there: bool, way: f32| {
            let place = place.clone();
            let page = (each + GAP) * fitting as f32;
            let hover = theme.pressed;
            there.then(|| {
                div()
                    .id(id)
                    .absolute()
                    .top(px(each / 2. - 16.))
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
                    // Not occluding: the shelf would no longer count as hovered
                    // and take the button away from under the pointer.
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
                        // To a place where one of them begins.
                        let to = ((at + way * page) / (each + GAP)).round() * (each + GAP);
                        let to = to.clamp(0., most);
                        place.leaf.set(Some((at, to, Instant::now())));
                        window.refresh();
                    })
            })
        };
        let back = button("back", IconName::ChevronLeft, before, -1.).map(|it| it.left(px(10.)));
        let on = button("on", IconName::ChevronRight, after, 1.).map(|it| it.right(px(10.)));
        let shelf = div()
            .group(GROUP)
            .relative()
            .w_full()
            .child(row)
            .children(back)
            .children(on);
        self.usage.tag(shelf)
    }
}
