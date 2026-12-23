//! The island in a corner of the lyrics: buttons for the display settings. It
//! stays dimmed until the pointer comes near.

use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, FocusHandle, FontWeight, Hsla, IntoElement,
    MouseMoveEvent, Pixels, Point, Render, SharedString, Stateful, Subscription, Window, canvas,
    div, prelude::*, px,
};
use gpui_base::{Easing, Transition};
use lapis_model::Phase;
use lapis_store::settings::{LyricAlignment, LyricSize, Lyrics};
use lapis_ui::{ActiveTheme, Glass, Icon, IconName, TipAnchor, focus, tipped};

use super::{CurrentLyrics, choices};
use crate::text::common;
use crate::{
    services::services,
    settings::{self, Section},
    text::lyrics as text,
};

/// How close the pointer has to be for the island to light up.
const NEAR: f32 = 120.;
const RISE: Duration = Duration::from_millis(320);

pub struct Island {
    lyrics: Entity<CurrentLyrics>,
    /// The island in the side panel is smaller and has no settings button.
    compact: bool,
    near: bool,
    anchors: [TipAnchor; 5],
    focus: [FocusHandle; 5],
    _watching: [Subscription; 2],
}

fn change(cx: &mut App, change: impl FnOnce(&mut Lyrics)) {
    crate::settings::change(cx, |settings| change(&mut settings.lyrics));
}

/// Returns the distance from a point to the bounds, or 0 inside them.
fn distance(bounds: Bounds<Pixels>, point: Point<Pixels>) -> f32 {
    let beyond =
        |from: Pixels, to: Pixels, at: Pixels| (from - at).max(at - to).max(px(0.)).as_f32();
    let x = beyond(bounds.left(), bounds.right(), point.x);
    let y = beyond(bounds.top(), bounds.bottom(), point.y);
    x.hypot(y)
}

fn next_size(size: LyricSize) -> (LyricSize, &'static str) {
    match size {
        LyricSize::Small => (LyricSize::Medium, text::medium()),
        LyricSize::Medium => (LyricSize::Large, text::large()),
        LyricSize::Large => (LyricSize::Small, text::small()),
    }
}

fn size_name(size: LyricSize) -> &'static str {
    match size {
        LyricSize::Small => text::small(),
        LyricSize::Medium => text::medium(),
        LyricSize::Large => text::large(),
    }
}

fn next_alignment(alignment: LyricAlignment) -> LyricAlignment {
    match alignment {
        LyricAlignment::Left => LyricAlignment::Center,
        LyricAlignment::Center => LyricAlignment::Right,
        LyricAlignment::Right => LyricAlignment::Left,
    }
}

fn alignment(alignment: LyricAlignment) -> (IconName, &'static str) {
    match alignment {
        LyricAlignment::Left => (IconName::AlignStart, common::align_left()),
        LyricAlignment::Center => (IconName::AlignCenter, common::align_center()),
        LyricAlignment::Right => (IconName::AlignEnd, common::align_right()),
    }
}

/// The properties of a button.
struct Key {
    /// Index into `anchors` and `focus`.
    at: usize,
    id: &'static str,
    tip: SharedString,
    color: Hsla,
}

impl Island {
    pub fn new(compact: bool, cx: &mut Context<Self>) -> Self {
        let (lyrics, settings) = {
            let services = services(cx);
            (services.lyrics.clone(), services.settings.clone())
        };
        Self {
            _watching: [
                cx.observe(&lyrics, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
            ],
            lyrics,
            compact,
            near: false,
            anchors: Default::default(),
            focus: std::array::from_fn(|_| cx.focus_handle()),
        }
    }

    /// `act` returns a message to show at the button, if any.
    fn button(
        &self,
        Key { at, id, tip, color }: Key,
        face: impl IntoElement,
        act: impl Fn(&mut Window, &mut App) -> Option<SharedString> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let side = if self.compact { 26. } else { 28. };
        let focus = &self.focus[at];
        let theme = cx.theme();
        let (hover, pressed, clear) = (theme.ink(0.08), theme.ink(0.13), theme.text);
        let anchor = self.anchors[at].clone();
        let button = gpui_base::Button::new(id)
            .track_focus(focus)
            .key_context(focus::PRESSED)
            .children(focus::focus_ring(focus, px(side / 2.), window, cx))
            .relative()
            .flex_none()
            .min_w(px(side))
            .h(px(side))
            .px(px(5.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(3.))
            .rounded_full()
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .hover(move |style| style.bg(hover).text_color(clear))
            .active(move |style| style.bg(pressed))
            .on_click({
                let anchor = anchor.clone();
                move |_, window, cx| {
                    cx.stop_propagation();
                    if let Some(said) = act(window, cx) {
                        anchor.flash(said, window, cx);
                    }
                }
            })
            .child(face);
        let button = tipped((id, 1_usize), tip, button);
        anchor.wrap(button).into_any_element()
    }
}

fn rule(cx: &App) -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(14.))
        .mx(px(3.))
        .bg(cx.theme().ink(0.14))
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = choices(cx);
        let (has_translation, has_romanization, has_look) = {
            let lyrics = self.lyrics.read(cx);
            let sheet = lyrics.sheet();
            (
                sheet.is_some_and(|sheet| sheet.has_translation()),
                sheet.is_some_and(|sheet| sheet.has_romanization()),
                sheet.is_some()
                    || matches!(lyrics.load().phase(), Phase::Loading | Phase::Failed(_)),
            )
        };
        let theme = cx.theme();
        let (dim, lit, usual) = (theme.ink(0.38), theme.text, theme.ink(0.72));
        let small = theme.text_small;
        let side = if self.compact { 14. } else { 15. };
        let mut parts = Vec::new();
        let toggled = |on: bool| if on { lit } else { dim };
        if has_translation {
            let on = choices.translation;
            let tip = if on {
                text::translation_hide()
            } else {
                text::translation_show()
            };
            let act = move |_: &mut Window, cx: &mut App| {
                change(cx, |lyrics| lyrics.translation = !on);
                Some(tip.into())
            };
            let key = Key {
                at: 0,
                id: "translation",
                tip: tip.into(),
                color: toggled(on),
            };
            parts.push(self.button(key, text::translation(), act, window, cx));
        }
        if has_romanization {
            let on = choices.romanization;
            let tip = if on {
                text::romanization_hide()
            } else {
                text::romanization_show()
            };
            let act = move |_: &mut Window, cx: &mut App| {
                change(cx, |lyrics| lyrics.romanization = !on);
                Some(tip.into())
            };
            let key = Key {
                at: 1,
                id: "romanization",
                tip: tip.into(),
                color: toggled(on),
            };
            parts.push(self.button(key, text::romanization(), act, window, cx));
        }
        if !parts.is_empty() && has_look {
            parts.push(rule(cx).into_any_element());
        }
        if has_look {
            let name = size_name(choices.size);
            let (next, next_name) = next_size(choices.size);
            let face = div()
                .flex()
                .items_center()
                .gap(px(3.))
                .child(
                    Icon::new(IconName::TextSize)
                        .size(px(side + 1.))
                        .color(usual),
                )
                .when(!self.compact, |face| {
                    face.child(div().text_size(small).child(name))
                });
            let act = move |_: &mut Window, cx: &mut App| {
                change(cx, |lyrics| lyrics.size = next);
                Some(text::size(next_name).into())
            };
            let tip = text::size_tip(name);
            let key = Key {
                at: 2,
                id: "size",
                tip: tip.into(),
                color: usual,
            };
            parts.push(self.button(key, face, act, window, cx));

            let (icon, name) = alignment(choices.alignment);
            let next = next_alignment(choices.alignment);
            let face = Icon::new(icon).size(px(side)).color(usual);
            let act = move |_: &mut Window, cx: &mut App| {
                change(cx, |lyrics| lyrics.alignment = next);
                Some(text::alignment(alignment(next).1).into())
            };
            let tip = text::alignment_tip(name);
            let key = Key {
                at: 3,
                id: "alignment",
                tip: tip.into(),
                color: usual,
            };
            parts.push(self.button(key, face, act, window, cx));
        }
        if !self.compact {
            if !parts.is_empty() {
                parts.push(rule(cx).into_any_element());
            }
            let face = Icon::new(IconName::Settings).size(px(side)).color(usual);
            let act = |_: &mut Window, cx: &mut App| {
                settings::open_at(Section::Player, "", cx);
                None
            };
            let key = Key {
                at: 4,
                id: "settings",
                tip: text::page_settings().into(),
                color: usual,
            };
            parts.push(self.button(key, face, act, window, cx));
        }

        let is_there = !parts.is_empty();
        let rise = Transition::new(RISE).easing(Easing::EaseOut);
        let near = self.near || self.focus.iter().any(|focus| focus.is_focused(window));
        let clear = gpui_base::transition("island-near", f32::from(near), rise, window, cx);
        let (height, inside) = if self.compact { (30., 2.) } else { (34., 3.) };
        let radius = px(height / 2.);
        let this = cx.entity().downgrade();
        let watch = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, (), window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if !phase.bubble() {
                        return;
                    }
                    let near = distance(bounds, event.position) <= NEAR;
                    let _ = this.update(cx, |this, cx| {
                        if this.near != near {
                            this.near = near;
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0();
        let island: Stateful<Div> = div()
            .id("island")
            .occlude()
            .relative()
            .h(px(height))
            .p(px(inside))
            .flex()
            .items_center()
            .text_size(cx.theme().text_body)
            .child(watch)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(clear)
                    .when(clear > 0., |ground| {
                        ground.child(Glass::large(radius).pane(cx))
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(1.))
                    .opacity(0.62 + 0.38 * clear)
                    .children(parts),
            );
        div().when(is_there, |place| place.child(island))
    }
}
