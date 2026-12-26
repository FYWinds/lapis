//! Clipboard access. When the client runs with fake data it uses its own
//! clipboard, so that tests do not overwrite the user's.

use gpui::{App, ClipboardItem, Div, Entity, Global, InteractiveElement};
use gpui_base::TextSelection;
use gpui_base::input::{Copy, Cut, InputBaseState, InputModeKind, Paste};
#[cfg(windows)]
use windows_sys::Win32::System::{
    DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard},
    Memory::{GlobalLock, GlobalSize, GlobalUnlock},
    Ole::CF_UNICODETEXT,
};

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
        None => read_text(cx),
    }
}

#[cfg(not(windows))]
fn read_text(cx: &App) -> Option<String> {
    cx.read_from_clipboard()?.text()
}

/// gpui would also read a picture that was copied with the text, which can take a
/// while.
#[cfg(windows)]
fn read_text(_: &App) -> Option<String> {
    struct Open;

    impl Drop for Open {
        fn drop(&mut self) {
            // SAFETY: only created while the clipboard is open.
            unsafe { CloseClipboard() };
        }
    }

    // SAFETY: the clipboard stays open while its memory is used, and the memory is
    // locked. Its size limits the search for the end of the text.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let _open = Open;
        let memory = GetClipboardData(CF_UNICODETEXT.into());
        let start = GlobalLock(memory).cast::<u16>();
        if start.is_null() {
            return None;
        }
        let text = std::slice::from_raw_parts(start, GlobalSize(memory) / size_of::<u16>());
        let end = text.iter().position(|unit| *unit == 0);
        let text = String::from_utf16_lossy(&text[..end.unwrap_or(text.len())]);
        GlobalUnlock(memory);
        Some(text)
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

/// The same as [`serve`] for selected text that is not in an input. Belongs on
/// the outermost element of a window.
pub fn serve_selection<E: InteractiveElement>(around: E, cx: &App) -> E {
    if !cx.has_global::<Pretended>() {
        return around;
    }
    around.on_action(|_: &Copy, window, cx| {
        let text = TextSelection::selected_text(window, cx);
        let text = text.trim();
        if !text.is_empty() {
            write(text, cx);
        }
    })
}
