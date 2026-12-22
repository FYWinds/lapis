use std::rc::Rc;

use gpui::{
    App, BoxShadow, ClickEvent, ElementId, IntoElement, MouseButton, RenderOnce, Window, black,
    div, point, prelude::*, px, rgb, white,
};
use gpui_base::{spring, transition};

use crate::{ActiveTheme, Icon, IconName, motion, tipped};

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The white round button on a picture that plays what it stands for. It gives
/// a little under the pointer.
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

    /// It comes and goes, rising a little when it comes.
    pub fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Comes and goes where it is.
    pub fn still(mut self) -> Self {
        self.rises = false;
        self
    }

    /// In the ink of the page, for where there is no picture under it.
    pub fn plain(mut self) -> Self {
        self.is_plain = true;
        self
    }

    /// What it would play does play, so it pauses that.
    pub fn playing(mut self, playing: bool) -> Self {
        self.playing = playing;
        self
    }
}

impl RenderOnce for PlayButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let shown = self.shown;
        let button_id = self.id;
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
            (IconName::PauseFilled, "暂停")
        } else {
            (IconName::PlayFilled, "播放")
        };
        let (size, on_play) = (self.size, self.on_play);
        let side = size * scale;
        let (over, press, lift, out) = (
            pressed.clone(),
            pressed.clone(),
            pressed.clone(),
            pressed.clone(),
        );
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
        div()
            .id(button_id.clone())
            .size(px(size))
            .mt(rise)
            .flex()
            .items_center()
            .justify_center()
            .opacity(there)
            .when(there <= 0., |button| button.invisible())
            .cursor_pointer()
            // The card under it is not what was pressed.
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
            .on_hover(move |hovered, _, cx| {
                over.update(cx, |state, cx| {
                    state.0 = *hovered;
                    cx.notify();
                });
            })
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                on_play(event, window, cx);
            })
            .child(tipped((button_id, "tip"), tip, face))
    }
}
