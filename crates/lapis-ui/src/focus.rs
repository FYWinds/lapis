//! What being focused from the keyboard looks like, the same on everything:
//! a line around the control, a little apart from it. The pointer never
//! brings it out.
//!
//! Focus also decides who a plain key belongs to. The application may bind
//! space or an arrow to something of its own; a control that has a use for the
//! key itself names one of the contexts here and keeps it.

use gpui::{
    App, Div, ElementId, FocusHandle, KeyBinding, NoAction, Pixels, Window, prelude::*, px,
};

use crate::ActiveTheme;

/// Between the control and the line around it.
const GAP: f32 = 1.;
const WIDTH: f32 = 2.;

/// Something that is pressed with space and enter.
pub const PRESSED: &str = "Pressed";
/// Something the arrows move about in as well.
pub const STEERED: &str = "Steered";
/// A menu, which takes every key there is a use for.
pub(crate) const MENU: &str = "Menu";
/// The context gpui-base gives to text fields.
pub const INPUT: &str = "Input";

/// Keeps the plain keys of the focused control from what the application has
/// bound them to outside of it. That has to be bound in a context of its own:
/// one without any counts as the innermost.
pub(crate) fn init(cx: &mut App) {
    let keys: [(&str, &[&str]); 4] = [
        (PRESSED, &["space", "enter"]),
        (STEERED, &["space", "enter", "left", "right", "up", "down"]),
        (
            MENU,
            &[
                "space",
                "enter",
                "escape",
                "left",
                "right",
                "up",
                "down",
                "home",
                "end",
                "delete",
                "backspace",
            ],
        ),
        (INPUT, &["space", "shift-space"]),
    ];
    for (context, keys) in keys {
        cx.bind_keys(
            keys.iter()
                .map(|key| KeyBinding::new(key, NoAction {}, Some(context))),
        );
    }
}

/// The focus of the control `id`, kept for as long as it is drawn.
pub fn focus_of(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state((id.clone(), "focus"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
}

/// Whether that is where the user is, and came to with the keys.
pub(crate) fn is_reached(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The line around a control that has this focus, if it came there from the
/// keyboard. Put it into the control, which has to be `relative` and may not
/// clip what it holds.
pub fn focus_ring(focus: &FocusHandle, radius: Pixels, window: &Window, cx: &App) -> Option<Div> {
    is_reached(focus, window).then(|| {
        gpui::div()
            .absolute()
            .inset(px(-GAP - WIDTH))
            .rounded(radius + px(GAP + WIDTH))
            .border(px(WIDTH))
            .border_color(cx.theme().accent)
    })
}
