//! The covers, the slot names above them and the loading placeholder.

use std::{time::Duration, time::Instant};

use gpui::{
    AnyElement, App, Context, CursorStyle, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, ScrollDelta, Window, black, canvas, div, point, prelude::*, px, relative,
};
use lapis_ui::{
    ActiveTheme, Appearance, ContextMenu, Cover, CoverArt, CoverSwap, Icon, IconName, PlayButton,
    Skeleton, metrics, motion, page_width, text_width, window_size,
};

use super::super::item::Slot;
use super::Covers;
use super::sizes::{GAP, Sizes};
use super::words::{menu, tertiary, waiting_rows};
use crate::data::artwork;

/// How far the shadows of the covers extend above and below them.
const SHADOW: [f32; 2] = [104., 152.];
/// Size at which covers are loaded, in physical pixels, regardless of the
/// window size. Covers are loaded larger if the interface is scaled up.
const PICTURE: f32 = 800.;
/// With reduced motion, items only fade in.
const FADE: Duration = Duration::from_millis(150);

/// Returns one fixed size, so that resizing the window does not reload covers.
fn picture(window: &Window) -> Pixels {
    let scale = window.display_scale_factor().min(window.scale_factor());
    px(PICTURE / scale)
}

impl Covers {
    fn names(&self, sizes: &Sizes, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let (text, quiet, accent) = (theme.text, tertiary(cx), theme.accent);
        let front = self.index();
        let size = px(sizes.index_text);
        let mut left = 0.;
        let mut spots = Vec::with_capacity(self.items.len());
        for item in self.items.iter() {
            let label = item.slot.name();
            let width = text_width(label, size, FontWeight::SEMIBOLD, window, cx).as_f32() + 8.;
            spots.push((left, width));
            left += width + sizes.index_gap;
        }
        let (first, part) = self.turning.between();
        let first = first.min(spots.len().saturating_sub(1));
        let next = (first + 1).min(spots.len().saturating_sub(1));
        let between = |a: f32, b: f32| a + (b - a) * part;
        let mark = div()
            .absolute()
            .left(px(between(spots[first].0, spots[next].0)))
            .bottom_0()
            .w(px(between(spots[first].1, spots[next].1)))
            .h(px(2.))
            .rounded(px(1.))
            .bg(accent);
        let names = self.items.iter().enumerate().map(|(at, item)| {
            let is_front = at == front;
            let live = item.playing(cx).map(|_| {
                div()
                    .absolute()
                    .right_0()
                    .top(px(6.))
                    .size(px(4.))
                    .rounded_full()
                    .bg(accent)
            });
            div()
                .id(("name", at))
                .absolute()
                .left(px(spots[at].0))
                .w(px(spots[at].1))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .whitespace_nowrap()
                .text_size(size)
                .text_color(if is_front { text } else { quiet })
                .hover(move |style| style.text_color(text))
                .when(is_front, |name| name.font_weight(FontWeight::SEMIBOLD))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.go(at as isize, cx)))
                .child(item.slot.name())
                .children(live)
        });
        div()
            .absolute()
            .left(px(metrics::GUTTER - 4.))
            .top_0()
            .w(px(left))
            .h(px(32.))
            .children(names)
            .child(mark)
            .into_any_element()
    }

    /// Draws one cover. `away` is its distance from the front, in covers.
    fn cover(
        &self,
        at: usize,
        away: f32,
        side: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let item = &self.items[at];
        let size = picture(window);
        let art = if item.is_coming() {
            CoverArt::Loading
        } else {
            artwork::cover(&item.artwork, item.seed, size, window, cx)
        };
        // A cover shrinks a little and darkens as the next one slides over it.
        let scale = 1. + away.min(0.) * 0.05;
        let own = side * scale;
        let left = away.max(0.) * (side + GAP);
        let radius = px(cx.theme().radius_xl.as_f32() * scale);
        let shade = if away < 0. {
            -away * 0.5
        } else if at != self.index() && self.over_next && !self.turning.is_held() {
            0.16
        } else {
            0.
        };
        let shade = (shade > 0.).then(|| {
            div()
                .absolute()
                .inset_0()
                .rounded(radius)
                .bg(black().opacity(shade))
        });
        let picture = if item.slot == Slot::Roam {
            CoverSwap::new("roam-cover", art, px(own), radius).into_any_element()
        } else {
            Cover::new(art, px(own)).radius(radius).into_any_element()
        };
        let is_light = cx.theme().appearance == Appearance::Light;
        let shadow = |y: f32, blur: f32, spread: f32, strength: f32| gpui::BoxShadow {
            color: black().opacity(strength),
            offset: point(px(0.), px(y)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        let shadows = if is_light {
            vec![shadow(24., 60., -24., 0.34), shadow(2., 10., 0., 0.08)]
        } else {
            vec![shadow(24., 60., -20., 0.5), shadow(2., 10., 0., 0.16)]
        };
        let face = div()
            .size(px(own))
            .rounded(radius)
            .shadow(shadows)
            .child(picture)
            .children(shade);
        let about = item.clone();
        div()
            .id(("cover", at))
            .absolute()
            .left(px(left))
            .top(metrics::centering(px(side), px(own), window))
            .child(ContextMenu::new(("cover-menu", at), face, move |_, cx| {
                menu(&about, cx)
            }))
            .into_any_element()
    }

    fn deck(
        &self,
        sizes: &Sizes,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = sizes.side;
        let count = self.items.len();
        let covers: Vec<_> = (0..count)
            .filter_map(|at| {
                let away = at as f32 - self.turning.at();
                if away <= -1. || away >= 2.2 {
                    // Preload covers that are about to become visible.
                    if away.abs() < 2.5 {
                        let item = &self.items[at];
                        let size = picture(window);
                        artwork::cover(&item.artwork, item.seed, size, window, cx);
                    }
                    return None;
                }
                Some(self.cover(at, away, side, window, cx))
            })
            .collect();
        let front = self.index();
        let is_shown = self.is_over && !self.turning.is_held();
        let item = self.items[front].clone();
        let playing = item.playing(cx) == Some(true);
        let play = div().absolute().right(px(18.)).bottom(px(18.)).child(
            PlayButton::new("cover-play", 54., move |_, _, cx| item.toggle(cx))
                .shown(is_shown)
                .playing(playing),
        );
        let theme = cx.theme();
        let hover = theme.pressed;
        let step = |id: &'static str, icon, by: isize| {
            is_shown.then(|| {
                div()
                    .id(id)
                    .absolute()
                    .top(metrics::centering(px(side), px(40.), window))
                    .size(px(40.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(theme.floating)
                    .border_1()
                    .border_color(theme.border_strong)
                    .shadow(theme.shadow_floating())
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_full()
                            .hover(move |style| style.bg(hover)),
                    )
                    .child(Icon::new(icon).size(px(20.)).color(theme.text))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.step(by, cx);
                    }))
            })
        };
        let previous = step("previous", IconName::ChevronLeft, -1)
            .filter(|_| front > 0)
            .map(|step| step.left(px(-20.)));
        let next = step("next", IconName::ChevronRight, 1)
            .filter(|_| front + 1 < count)
            .map(|step| step.right(px(-28.)));
        let place = self.deck.clone();
        let held = self.turning.is_held();
        let this = cx.entity();
        let follow = self.turning.is_pressed();
        // Listens on the window, because a drag can leave the covers.
        let follow = canvas(
            move |bounds, _, _| place.set(bounds),
            move |_, (), window: &mut Window, _: &mut App| {
                if !follow {
                    return;
                }
                let moving = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase.capture() {
                        moving.update(cx, |this, cx| this.moved(event, side, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase.capture() {
                        this.update(cx, |this, cx| this.let_go(event, side, cx));
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full();
        div()
            .id("deck")
            .absolute()
            .left(px(sizes.deck(width)))
            .top(px(sizes.deck_top()))
            // Includes the visible part of the next cover.
            .w(px(side + GAP + sizes.peek))
            .h(px(side))
            .cursor(if held {
                CursorStyle::ClosedHand
            } else {
                CursorStyle::PointingHand
            })
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                this.is_over = *over;
                this.over_next &= *over;
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let over = event.position.x > this.deck.get().left() + px(side + GAP);
                if this.over_next != over {
                    this.over_next = over;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let x = event.position.x.as_f32();
                    this.turning.press(x, Instant::now());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .size(px(side))
                    .children(covers)
                    .child(follow)
                    .child(play)
                    .children(previous)
                    .children(next),
            )
            .into_any_element()
    }

    pub(super) fn stage(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.advance(window);
        let width = page_width(window, cx).as_f32();
        let sizes = Sizes::of(width, window_size(window, cx).height.as_f32());
        let front = self.index();
        let from = self
            .items
            .iter()
            .position(|item| Some(item.slot) == self.from);
        let (first, _) = self.turning.between();
        let held = self.turning.is_held();
        let words: Vec<_> = (0..self.items.len())
            .filter_map(|at| {
                let near =
                    at == front || Some(at) == from || (held && (at == first || at == first + 1));
                let away = at as f32 - self.turning.at();
                let mut opacity = (1. - away.abs() * 2.1).clamp(0., 1.);
                if let Some(changed) = self.changed {
                    opacity *= motion::faded(changed, FADE, window);
                }
                let aside = if opacity < 1. {
                    away.clamp(-1., 1.) * 48.
                } else {
                    0.
                };
                (near && opacity > 0.).then(|| self.words(at, (opacity, aside), &sizes, window, cx))
            })
            .collect();
        let names = self.names(&sizes, window, cx);
        let deck = self.deck(&sizes, width, window, cx);
        let place = self.stage.clone();
        let [above, below] = SHADOW;
        let stage = div()
            .absolute()
            .top(px(above))
            .left_0()
            .w_full()
            .h(px(sizes.height()))
            .child(
                canvas(move |bounds, _, _| place.set(bounds), |_, (), _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(words)
            .child(names)
            .child(deck);
        div()
            .id("stage")
            .relative()
            .w(px(width))
            .h(px(above + sizes.height() + below))
            .mt(px(14. - above))
            .mb(px(40. - below))
            // Clips the covers that extend past the sides. This also clips
            // above and below, so the height includes room for the shadows.
            .overflow_hidden()
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                let ScrollDelta::Pixels(by) = event.delta else {
                    if event.modifiers.shift
                        && let ScrollDelta::Lines(lines) = event.delta
                    {
                        let by = if lines.x == 0. { lines.y } else { lines.x };
                        this.turn((-by * 33., 0.), cx);
                        cx.stop_propagation();
                    }
                    return;
                };
                if by.x.abs() > by.y.abs() {
                    this.turn((-by.x.as_f32(), 0.), cx);
                    cx.stop_propagation();
                }
            }))
            .child(stage)
            .into_any_element()
    }

    pub(super) fn loading(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let width = page_width(window, cx).as_f32();
        let sizes = Sizes::of(width, window_size(window, cx).height.as_f32());
        let bar = |width: gpui::DefiniteLength, height: f32| Skeleton::bar(width, px(height));
        let line = (sizes.title * 1.22).round();
        let used = sizes.drop + 17. + 10. + line + 18. + sizes.above_acts + 32. + sizes.above_list;
        let fit = ((sizes.words() - used) / sizes.row).floor().max(0.) as usize;
        let rows = waiting_rows(fit, &sizes);
        let button = |width: f32| Skeleton::new().w(px(width)).h(px(32.)).rounded(px(8.));
        let words = div()
            .absolute()
            .left(px(metrics::GUTTER))
            .top(px(sizes.head() + sizes.drop))
            .w(px(sizes.text))
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(17.))
                    .flex()
                    .items_center()
                    .child(bar(px(96.).into(), 9.)),
            )
            .child(
                div()
                    .mt(px(4.))
                    .mb(px(6.))
                    .h(px(line))
                    .flex()
                    .items_center()
                    .child(bar(relative(0.62), 20.)),
            )
            .child(
                div()
                    .h(px(18.))
                    .flex()
                    .items_center()
                    .child(bar(px(130.).into(), 9.)),
            )
            .child(
                div()
                    .mt(px(sizes.above_acts))
                    .flex()
                    .gap(px(8.))
                    .child(button(86.))
                    .child(button(96.)),
            )
            .child(div().mt(px(sizes.above_list)).children(rows));
        div()
            .relative()
            .w(px(width))
            .h(px(sizes.height()))
            .mt(px(14.))
            .mb(px(40.))
            .child(
                div()
                    .absolute()
                    .left(px(metrics::GUTTER))
                    .h(px(32.))
                    .flex()
                    .items_center()
                    .child(bar(px(sizes.text * 0.7).into(), 9.)),
            )
            .child(words)
            .child(
                Skeleton::new()
                    .absolute()
                    .left(px(sizes.deck(width)))
                    .top(px(sizes.deck_top()))
                    .size(px(sizes.side))
                    .rounded(cx.theme().radius_xl),
            )
            .into_any_element()
    }
}
