//! Drag and drop of list items.

use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    App, CursorStyle, DispatchPhase, IntoElement, MouseButton, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Window, canvas, prelude::*,
};

struct Held<T> {
    what: T,
    from: Point<Pixels>,
    now: Point<Pixels>,
    /// Whether the pointer has moved far enough for a drag instead of a click.
    moving: bool,
}

struct State<T> {
    held: Option<Held<T>>,
    /// Set when a drag ends, so that the click event that follows is ignored.
    spent: bool,
}

/// State of a drag in a list. Owned by the view that owns the list.
pub struct Carry<T>(Rc<RefCell<State<T>>>);

impl<T> Clone for Carry<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Default for Carry<T> {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(State {
            held: None,
            spent: false,
        })))
    }
}

/// The dragged item, where the drag started, and the current position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Carried<T> {
    pub what: T,
    pub from: Point<Pixels>,
    pub now: Point<Pixels>,
}

impl<T: Clone + 'static> Carry<T> {
    /// Call when the left button is pressed on `what`.
    pub fn press(&self, what: T, at: Point<Pixels>) {
        *self.0.borrow_mut() = State {
            held: Some(Held {
                what,
                from: at,
                now: at,
                moving: false,
            }),
            spent: false,
        };
    }

    pub fn carried(&self) -> Option<Carried<T>> {
        let state = self.0.borrow();
        let held = state.held.as_ref().filter(|held| held.moving)?;
        Some(Carried {
            what: held.what.clone(),
            from: held.from,
            now: held.now,
        })
    }

    /// Whether the current click only ends a drag and should be ignored.
    pub fn is_spent(&self) -> bool {
        self.0.borrow().spent
    }

    /// Returns an invisible element that tracks the pointer across the window.
    /// Place it anywhere in the list; its view is redrawn on every move. The
    /// drag starts once the pointer is `reach` away from where it was pressed.
    pub fn watch<F: Fn(Carried<T>, &mut Window, &mut App) + 'static>(
        &self,
        reach: Pixels,
        on_drop: F,
    ) -> impl IntoElement + use<T, F> {
        let state = self.0.clone();
        canvas(
            |_, _, _| {},
            move |_, _, window: &mut Window, _| {
                if state.borrow().held.as_ref().is_some_and(|held| held.moving) {
                    window.set_window_cursor_style(CursorStyle::ClosedHand);
                }
                let view = window.current_view();
                {
                    let state = state.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        let mut state = state.borrow_mut();
                        let Some(held) = &mut state.held else {
                            return;
                        };
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if event.pressed_button != Some(MouseButton::Left) {
                            // The button was released outside the window.
                            state.held = None;
                            cx.notify(view);
                            return;
                        }
                        held.now = event.position;
                        let away = event.position - held.from;
                        held.moving |= away.x.abs().max(away.y.abs()) >= reach;
                        if held.moving {
                            cx.notify(view);
                        }
                    });
                }
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                        return;
                    }
                    let held = {
                        let mut state = state.borrow_mut();
                        let held = state.held.take().filter(|held| held.moving);
                        state.spent = held.is_some();
                        held
                    };
                    if let Some(held) = held {
                        let carried = Carried {
                            what: held.what,
                            from: held.from,
                            now: event.position,
                        };
                        on_drop(carried, window, cx);
                        cx.notify(view);
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}
