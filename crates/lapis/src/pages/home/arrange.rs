//! Puts the shelves of the home page into an order, and hides some.

use gpui::{
    AnyElement, App, Context, ElementId, FontWeight, IntoElement, MouseButton, MouseDownEvent,
    Render, Window, deferred, div, prelude::*, px,
};
use gpui_base::spring;
use lapis_store::{HomeShelf, Layout};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Carry, Dialog, Icon, IconName, Slides, Toggle, motion,
};

use super::shelves::{icon, name, offered};
use crate::services::services;
use crate::text::{common, home_shelves as text};

/// The height of a line.
const LINE: f32 = 44.;
/// Above the dialog it is in.
const LIFTED: usize = 1000;
/// Farther than this a line is carried.
const REACH: f32 = 4.;

pub struct Arrange {
    is_open: bool,
    carry: Carry<HomeShelf>,
    slides: Slides,
    /// Counts what was carried, so that lines that stepped aside for one do not
    /// remember it at the next.
    carried: usize,
}

impl Arrange {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let arrangement = services(cx).arrangement.clone();
        cx.observe(&arrangement, |this: &mut Self, _, cx| {
            this.slides.begin();
            cx.notify();
        })
        .detach();
        Self {
            is_open: true,
            carry: Carry::default(),
            slides: Slides::default(),
            carried: 0,
        }
    }

    fn change(change: impl FnOnce(&mut Layout), cx: &mut App) {
        let arrangement = services(cx).arrangement.clone();
        arrangement.update(cx, |arrangement, cx| arrangement.change(change, cx));
    }

    /// Lets one go so many lines from where it was.
    fn drop(&mut self, shelf: HomeShelf, away: f32, cx: &mut Context<Self>) {
        self.carried += 1;
        self.slides.begin();
        cx.notify();
        let mut order: Vec<HomeShelf> = offered(cx).into_iter().map(|(shelf, _)| shelf).collect();
        let Some(from) = order.iter().position(|it| *it == shelf) else {
            return;
        };
        let last = order.len() as isize - 1;
        let to = (from as isize + (away / LINE).round() as isize).clamp(0, last) as usize;
        if to == from {
            return;
        }
        order.remove(from);
        order.insert(to, shelf);
        Self::change(
            |layout| {
                // The ones that are not offered now keep to the end.
                layout.shelves.sort_by_key(|place| {
                    let at = order.iter().position(|it| *it == place.shelf);
                    at.unwrap_or(order.len())
                });
            },
            cx,
        );
    }

    fn line(shelf: HomeShelf, shown: bool, lifted: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let hover = theme.hover;
        let faded = if shown { 1. } else { 0.45 };
        let toggle = Toggle::new(("show", shelf as usize), shown).on_change(move |on, _, cx| {
            Self::change(
                |layout| {
                    let place = layout.shelves.iter_mut();
                    if let Some(place) = place.into_iter().find(|it| it.shelf == shelf) {
                        place.shown = on;
                    }
                },
                cx,
            );
        });
        div()
            .id(("line", shelf as usize))
            .w_full()
            .h(px(LINE))
            .pl(px(6.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_md)
            .cursor_grab()
            .map(|line| {
                if lifted {
                    line.bg(theme.floating).shadow(theme.shadow_raised())
                } else {
                    line.hover(move |style| style.bg(hover))
                }
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.carry.press(shelf, event.position);
                }),
            )
            .child(
                Icon::new(IconName::Grip)
                    .size(px(14.))
                    .color(theme.text_tertiary),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .opacity(faded)
                    .child(
                        Icon::new(icon(shelf))
                            .size(px(16.))
                            .color(theme.text_secondary),
                    )
                    .child(div().font_weight(FontWeight::MEDIUM).child(name(shelf))),
            )
            .child(
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(toggle),
            )
            .into_any_element()
    }
}

impl Render for Arrange {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = offered(cx);
        let hand = self.carry.carried().and_then(|carried| {
            let from = all.iter().position(|(shelf, _)| *shelf == carried.what)?;
            let away = (carried.now.y - carried.from.y).as_f32();
            let last = all.len() as isize - 1;
            let to = (from as isize + (away / LINE).round() as isize).clamp(0, last);
            Some((from, to as usize, away))
        });
        let mut lines = Vec::with_capacity(all.len());
        for (at, (shelf, shown)) in all.into_iter().enumerate() {
            let lifted = hand.is_some_and(|(from, ..)| from == at);
            let aside = match hand {
                Some((_, _, away)) if lifted => away,
                Some((from, to, _)) => {
                    // The others make room for it.
                    let aside = if (from + 1..=to).contains(&at) {
                        -LINE
                    } else if (to..from).contains(&at) {
                        LINE
                    } else {
                        0.
                    };
                    let id = ElementId::from(("aside", at));
                    let id = ElementId::from((id, self.carried.to_string()));
                    spring(id, aside, motion::quick(), window, cx)
                }
                None => 0.,
            };
            let line = Self::line(shelf, shown, lifted, cx);
            let line = if lifted {
                deferred(line).with_priority(LIFTED).into_any_element()
            } else {
                line
            };
            let id = ElementId::from(("shelf", shelf as usize));
            lines.push(self.slides.row(id, px(aside), line, window, cx));
        }
        let this = cx.entity().downgrade();
        let watch = self.carry.watch(px(REACH), move |carried, _, cx| {
            let away = (carried.now.y - carried.from.y).as_f32();
            let _ = this.update(cx, |this, cx| this.drop(carried.what, away, cx));
        });
        let body = div()
            .relative()
            .mx(px(-8.))
            .child(self.slides.top())
            .children(lines)
            .child(watch);
        let (this, done) = (cx.entity(), cx.entity());
        Dialog::new("arrange-shelves", self.is_open)
            .title(text::arrange())
            .width(px(380.))
            .child(body)
            .button(Button::new("reset", common::reset()).on_click(|_, _, cx| {
                let shelves = Layout::default().shelves;
                Self::change(|layout| layout.shelves = shelves, cx);
            }))
            .button(
                Button::new("done", common::done())
                    .variant(ButtonVariant::Primary)
                    .on_click(move |_, _, cx| {
                        done.update(cx, |this, cx| {
                            this.is_open = false;
                            cx.notify();
                        });
                    }),
            )
            .on_close(move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| {
                    this.is_open = false;
                    cx.notify();
                });
            })
    }
}
