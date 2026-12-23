//! Clipboard access. When the client runs with fake data it uses its own
//! clipboard, so that tests do not overwrite the user's.

use gpui::{App, ClipboardItem, Div, Entity, Global, InteractiveElement};
use gpui_base::input::{Copy, Cut, InputBaseState, InputModeKind, Paste};

#[derive(Default)]
struct Pretended(Option<String>);

impl Global for Pretended {}

/// Switches to the internal clipboard and leaves the system one untouched.
pub fn pretend(cx: &mut App) {
    cx.set_global(Pretended::default());
}

pub fn write(text: impl Into<String>, cx: &mut App) {
    let text = text.into();
    if cx.has_global::<Pretended>() {
        cx.global_mut::<Pretended>().0 = Some(text);
    } else {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

pub fn read(cx: &App) -> Option<String> {
    match cx.try_global::<Pretended>() {
        Some(Pretended(text)) => text.clone(),
        None => cx.read_from_clipboard()?.text(),
    }
}

/// Makes an input inside `around` use this module for copy, cut and paste. By
/// default it uses the system clipboard directly.
pub fn serve<M: InputModeKind>(around: Div, state: &Entity<InputBaseState<M>>, cx: &App) -> Div {
    if !cx.has_global::<Pretended>() {
        return around;
    }
    let (copied, cut, pasted) = (state.clone(), state.clone(), state.clone());
    around
        .capture_action(move |_: &Copy, _, cx| {
            let text = copied.read(cx).selected_value();
            if !text.is_empty() {
                write(text, cx);
            }
            cx.stop_propagation();
        })
        .capture_action(move |_: &Cut, window, cx| {
            let text = cut.read(cx).selected_value();
            if !text.is_empty() {
                write(text, cx);
                cut.update(cx, |state, cx| state.replace("", window, cx));
            }
            cx.stop_propagation();
        })
        .capture_action(move |_: &Paste, window, cx| {
            if let Some(text) = read(cx) {
                pasted.update(cx, |state, cx| state.replace(text, window, cx));
            }
            cx.stop_propagation();
        })
}
