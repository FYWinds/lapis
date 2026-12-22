//! What everything has in common that keeps the user inside of it until it is
//! closed: dialogs, and what lies over the whole application.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, ElementId, FocusHandle, Subscription, Window};
use gpui_base::Presence;

use crate::motion;

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) fn child_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

/// Where focus goes while a modal is open and where it returns afterwards.
struct Held {
    handle: FocusHandle,
    restore: Option<FocusHandle>,
    open: bool,
    _lost: Subscription,
}

/// The focus of the modal `id`. When it opens, focus goes to `first`, or else
/// to the modal itself, where the next Tab begins with its first control; when
/// it closes, focus goes back to where it was. What had the focus inside may go
/// away with a change of what it shows: then the modal has it again.
pub(crate) fn hold_focus(
    id: &ElementId,
    open: bool,
    first: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let state = window.use_keyed_state(child_id(id, "focus"), cx, |window, cx| {
        let lost = cx.on_focus_lost(window, |held: &mut Held, window, cx| {
            // Not if it was with something over this one, a dialog perhaps.
            let around = window.focus_lost_restore_target(cx);
            if let Some(around) = around.filter(|around| held.handle.contains(around, window)) {
                around.focus(window, cx);
            }
        });
        Held {
            handle: cx.focus_handle(),
            restore: None,
            open: false,
            _lost: lost,
        }
    });
    let (handle, was_open) = state.update(cx, |state, _| {
        let was_open = std::mem::replace(&mut state.open, open);
        (state.handle.clone(), was_open)
    });
    if open && !was_open {
        let restore = window.focused(cx);
        state.update(cx, |state, _| state.restore = restore);
        let target = first.unwrap_or_else(|| handle.clone());
        window.defer(cx, move |window, cx| target.focus(window, cx));
    } else if !open && was_open {
        let restore = state.update(cx, |state, _| state.restore.take());
        // Not from somebody who has taken it meanwhile.
        if handle.contains_focused(window, cx) {
            window.defer(cx, move |window, cx| match restore {
                Some(restore) => restore.focus(window, cx),
                None => window.blur(cx),
            });
        }
    }
    handle
}

/// How far a modal is there.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    pub opacity: f32,
    /// From 0 to 1 while it grows or comes up to its place.
    pub grown: f32,
}

/// `None` once a closed modal is gone.
pub(crate) fn shown(
    id: &ElementId,
    open: bool,
    grow: gpui_base::Transition,
    window: &mut Window,
    cx: &mut App,
) -> Option<Shown> {
    let (fade, grow) = if open {
        (motion::fade(), grow)
    } else {
        (motion::exit(), motion::exit())
    };
    let opacity = Presence::new(child_id(id, "opacity"), open)
        .transition(fade)
        .sample(window, cx);
    let grown = Presence::new(child_id(id, "grown"), open)
        .transition(grow)
        .sample(window, cx);
    (opacity.should_render() || grown.should_render()).then_some(Shown {
        opacity: opacity.progress,
        grown: grown.progress,
    })
}
