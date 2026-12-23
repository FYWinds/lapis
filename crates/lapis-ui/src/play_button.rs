use std::rc::Rc;

use gpui::{
    App, BoxShadow, ClickEvent, ElementId, IntoElement, MouseButton, RenderOnce, Window, black,
    div, point, prelude::*, px, rgb, white,
};
use gpui_base::{spring, transition};

use crate::focus::{focus_of, is_reached};
use crate::press::{ClickHandler, Manner};
use crate::text::parts as text;
use crate::{ActiveTheme, Icon, IconName, motion};

/// The round white play button on a picture. It grows slightly under the
/// pointer and shrinks when pressed.
#[derive(IntoElement)]
pub struct PlayButton {
    id: ElementId,
    size: f32,
    shown: bool,
    rises: bool,
    is_plain: bool,
    playing: bool,
    on_play: ClickHandler,
}

impl PlayButton {
    pub fn new(
        id: impl Into<ElementId>,
        size: f32,
        on_play: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            size,
            shown: true,
            rises: true,
            is_plain: false,
            playing: false,
            on_play: Rc::new(on_play),
        }
    }

    /// Fades in and out, rising a little as it appears.
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Appears and disappears without moving.
    pub fn still(mut self) -> Self {
        self.rises = false;
        self
    }

    /// Uses the text color of the page, for places without a picture below.
    pub fn plain(mut self) -> Self {
        self.is_plain = true;
        self
    }

    /// Set while its item is playing: the button then pauses playback.
    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }
}

impl RenderOnce for PlayButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let button_id = self.id;
        let focus = focus_of(&button_id, window, cx);
        let shown = self.shown || is_reached(&focus, window);
        let pressed =
            window.use_keyed_state((button_id.clone(), "pressed"), cx, |_, _| (false, false));
        let (hovered, down) = *pressed.read(cx);
        let there = transition(
            (button_id.clone(), "there"),
            f32::from(shown),
            motion::fade(),
            window,
            cx,
        );
        let rise = spring(
            (button_id.clone(), "rise"),
            px(if shown || !self.rises { 0. } else { 6. }),
            motion::quick(),
            window,
            cx,
        );
        let scale = match (hovered && shown, down) {
            (true, true) => 0.96,
            (true, false) => 1.06,
            _ => 1.,
        };
        let scale = spring(
            (button_id.clone(), "scale"),
            scale,
            motion::quick(),
            window,
            cx,
        );
        let (icon, tip) = if self.playing {
            (IconName::PauseFilled, text::pause())
        } else {
            (IconName::PlayFilled, text::play())
        };
        let (size, on_play) = (self.size, self.on_play);
        let side = size * scale;
        let (press, lift, out) = (pressed.clone(), pressed.clone(), pressed.clone());
        let theme = cx.theme();
        let (ground, ink, scale, side) = if self.is_plain {
            let ground = theme.ink(if hovered { 0.18 } else { 0.1 });
            (ground, theme.text, 1., size * scale.min(1.))
        } else {
            (white(), rgb(0x18181c).into(), scale, side)
        };
        let shadow = (!self.is_plain).then(|| BoxShadow {
            color: black().opacity(0.35),
            offset: point(px(0.), px(4.)),
            blur_radius: px(14.),
            spread_radius: px(0.),
            inset: false,
        });
        let face = div()
            .size(px(side))
            .rounded_full()
            .bg(ground)
            .shadow(shadow.into_iter().collect())
            .flex()
            .items_center()
            .justify_center()
            .child(
                Icon::new(icon)
                    .size(px((size * 0.45).round() * scale))
                    .color(ink),
            );
        let button = gpui_base::Button::new(button_id.clone())
            .size(px(size))
            .mt(rise)
            .accessibility_label(tip)
            // Not `invisible`, which would make it unreachable by keyboard.
            .opacity(there)
            .cursor_pointer()
            // Keeps the press from reaching the card below.
            .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                cx.stop_propagation();
                press.update(cx, |state, cx| {
                    state.1 = true;
                    cx.notify();
                });
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                lift.update(cx, |state, cx| {
                    state.1 = false;
                    cx.notify();
                });
            })
            .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
                if out.read(cx).1 {
                    out.update(cx, |state, cx| {
                        state.1 = false;
                        cx.notify();
                    });
                }
            })
            .child(face);
        let manner = Manner {
            tooltip: Some(tip.into()),
            focus: Some(focus),
            on_hover: Some(Rc::new(move |hovered, _, cx| {
                pressed.update(cx, |state, cx| {
                    state.0 = hovered;
                    cx.notify();
                });
            })),
            ..Manner::of(move |event, window, cx| {
                if !shown {
                    return;
                }
                cx.stop_propagation();
                on_play(event, window, cx);
            })
        };
        manner.apply(&button_id, button, None, px(size / 2.), window, cx)
    }
}
