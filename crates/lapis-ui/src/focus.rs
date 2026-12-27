//! The keyboard focus ring, which looks the same on every control: a line
//! around the control with a small gap. Focusing with the pointer does not show
//! it.
//!
//! The focused control also takes priority for plain keys. The application may
//! bind space or an arrow key to an action. A control that uses the key itself
//! sets one of the key contexts defined here to override that.

use gpui::{
    App, Div, ElementId, FocusHandle, KeyBinding, NoAction, Pixels, Window, prelude::*, px,
};

use crate::ActiveTheme;

/// Gap between the control and the ring.
const GAP: f32 = 1.;
const WIDTH: f32 = 2.;

/// A control that is activated with space and enter.
pub const PRESSED: &str = "Pressed";
/// A control that also uses the arrow keys.
pub const STEERED: &str = "Steered";
/// A menu, which handles all the keys that may be bound elsewhere.
pub(crate) const MENU: &str = "Menu";
/// The context gpui-base sets on text fields.
pub const INPUT: &str = "Input";
/// The contexts of all controls that are activated with space. All of them can
/// be activated with enter as well. The last one is set by gpui-base.
pub const SPACE: [&str; 4] = [PRESSED, STEERED, MENU, "Select"];

/// Prevents plain keys of the focused control from triggering bindings of the
/// application. Those bindings need a context of their own, because one without
/// a context counts as the innermost.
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

/// The focus handle of the control `id`, kept as long as the control is drawn.
pub fn focus_of(id: &ElementId, window: &mut Window, cx: &mut App) -> FocusHandle {
    window
        .use_keyed_state((id.clone(), "focus"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone()
}

/// Whether the control is focused and the last input came from the keyboard.
pub(crate) fn is_reached(focus: &FocusHandle, window: &Window) -> bool {
    focus.is_focused(window) && window.last_input_was_keyboard()
}

/// The focus ring of a control, or `None` if it was not focused from the
/// keyboard. Add it as a child of the control, which must be `relative` and
/// must not clip its content.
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
