//! The clipboard. A run with made-up data has one of its own, as nobody wants
//! to lose what is in theirs to a test.

use gpui::{App, ClipboardItem, Div, Entity, Global, InteractiveElement};
use gpui_base::input::{Copy, Cut, InputBaseState, InputModeKind, Paste};

#[derive(Default)]
struct Pretended(Option<String>);

impl Global for Pretended {}

/// From now on nothing here touches the clipboard of the system.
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

/// Has an input inside of `around` copy to and paste from here. By itself it
/// only knows the clipboard of the system.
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
