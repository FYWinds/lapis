//! Shared behavior of modal elements: dialogs, and overlays that cover the
//! whole application.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, Subscription, Window, anchored, deferred, div, point,
    prelude::*, px,
};
use gpui_base::Presence;

use crate::inert::inert;
use crate::motion;

pub(crate) type Handler = Rc<dyn Fn(&mut Window, &mut App)>;

pub(crate) fn child_id(id: &ElementId, name: &'static str) -> ElementId {
    ElementId::NamedChild(Arc::new(id.clone()), name.into())
}

/// The focus of a modal, and where it returns when the modal closes.
struct Held {
    handle: FocusHandle,
    restore: Option<FocusHandle>,
    open: bool,
    _lost: Subscription,
}

/// Manages the focus of the modal `id`. When it opens, focus moves to `first`,
/// or to the modal itself, from where the next Tab reaches its first control.
/// When it closes, focus returns to where it was. If the focused element inside
/// disappears while it is open, the modal takes the focus back.
pub(crate) fn hold_focus(
    id: &ElementId,
    open: bool,
    first: Option<FocusHandle>,
    window: &mut Window,
    cx: &mut App,
) -> FocusHandle {
    let state = window.use_keyed_state(child_id(id, "focus"), cx, |window, cx| {
        let lost = cx.on_focus_lost(window, |held: &mut Held, window, cx| {
            // Not if the focus was in something above this one, like a dialog.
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
        // Not if something else has taken the focus in the meantime.
        if handle.contains_focused(window, cx) {
            window.defer(cx, move |window, cx| match restore {
                Some(restore) => restore.focus(window, cx),
                None => window.blur(cx),
            });
        }
    }
    handle
}

/// Container for a modal that is closing. `children` are laid out as in the
/// `gpui_base::Dialog` of an open modal and under the same ids, so they keep
/// their state. It takes neither pointer nor keyboard input.
pub(crate) fn parting(
    children: impl IntoIterator<Item = AnyElement>,
    window: &Window,
) -> AnyElement {
    let viewport = window.viewport_size();
    let host = div()
        .id(("dialog-host", 0_usize))
        .absolute()
        .top_0()
        .left_0()
        .w(viewport.width)
        .h(viewport.height)
        .flex()
        .items_center()
        .justify_center()
        .children(children);
    let host = anchored().position(point(px(0.), px(0.))).child(host);
    deferred(inert(host, true))
        .with_priority(10)
        .into_any_element()
}

/// Animation progress of a modal that opens or closes.
#[derive(Clone, Copy)]
pub(crate) struct Shown {
    pub opacity: f32,
    /// From 0 to 1 while it scales up or moves into place.
    pub grown: f32,
}

/// Returns `None` once a closed modal has disappeared.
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

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::time::Duration;

    use gpui::{Context, Modifiers, MouseButton, Render, SharedString, TestAppContext};

    use super::*;
    use crate::{Dialog, Looks, Overlay};

    /// A page behind a dialog or an overlay.
    struct Behind {
        is_overlay: bool,
        is_open: bool,
        pressed: Rc<RefCell<usize>>,
    }

    impl Render for Behind {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let pressed = self.pressed.clone();
            let this = cx.weak_entity();
            let close = move |_: &mut Window, cx: &mut App| {
                let _ = this.update(cx, |this, cx| {
                    this.is_open = false;
                    cx.notify();
                });
            };
            let title = SharedString::new_static("Leave?");
            let modal = if self.is_overlay {
                Overlay::new("modal", self.is_open, title)
                    .on_close(close)
                    .into_any_element()
            } else {
                Dialog::new("modal", self.is_open)
                    .title(title)
                    .on_close(close)
                    .into_any_element()
            };
            let page = div()
                .size_full()
                .on_mouse_down(MouseButton::Left, move |_, _, _| *pressed.borrow_mut() += 1);
            div().size_full().child(page).child(modal)
        }
    }

    #[gpui::test]
    fn a_press_while_a_modal_leaves_is_for_what_is_behind(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        for is_overlay in [false, true] {
            let (view, cx) = cx.add_window_view(|_, _| Behind {
                is_overlay,
                is_open: true,
                pressed: Rc::default(),
            });
            // The first press only closes the modal.
            for expected in [0, 1, 2] {
                // The modal has to appear before it can animate out.
                cx.executor()
                    .advance_clock(Duration::from_secs(u64::from(expected == 0)));
                cx.run_until_parked();
                let at = point(px(10.), px(200.));
                cx.simulate_mouse_move(at, None, Modifiers::default());
                cx.simulate_click(at, Modifiers::default());
                let (pressed, is_open) =
                    view.update(cx, |this, _| (*this.pressed.borrow(), this.is_open));
                assert_eq!((pressed, is_open), (expected, false), "{is_overlay}");
            }
        }
    }
}
