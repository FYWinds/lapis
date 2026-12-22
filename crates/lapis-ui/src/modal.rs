//! What everything has in common that keeps the user inside of it until it is
//! closed: dialogs, and what lies over the whole application.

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

/// What a closed modal goes away in: `children` lie in it as they do in the
/// `gpui_base::Dialog` of an open one, under the same names, so that they are
/// the same ones. But it takes neither the pointer nor the keys.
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

    /// An overlay, and how often what is in it was made.
    struct Counts {
        is_open: bool,
        made: Rc<RefCell<usize>>,
    }

    impl Render for Counts {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let made = self.made.clone();
            Overlay::new("modal", self.is_open, "Leave?").content(move |_, _| {
                *made.borrow_mut() += 1;
                div()
            })
        }
    }

    #[gpui::test]
    fn nothing_is_made_for_an_overlay_nobody_sees(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        let (view, cx) = cx.add_window_view(|_, _| Counts {
            is_open: false,
            made: Rc::default(),
        });
        let mut made_while = |is_open: bool| {
            view.update(cx, |this, cx| {
                this.is_open = is_open;
                cx.notify();
            });
            // It comes and goes.
            for _ in 0..2 {
                cx.executor().advance_clock(Duration::from_secs(1));
                cx.run_until_parked();
            }
            view.update(cx, |this, cx| {
                *this.made.borrow_mut() = 0;
                cx.notify();
            });
            cx.run_until_parked();
            view.update(cx, |this, _| *this.made.borrow())
        };
        assert_eq!(made_while(false), 0);
        assert!(made_while(true) > 0);
        assert_eq!(made_while(false), 0);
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
            // The first press closes the modal, and is for nothing else.
            for expected in [0, 1, 2] {
                // Until it has come, it has nowhere to go from.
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
