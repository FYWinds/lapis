//! What is only still seen, and is as good as gone for the pointer.

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, Global, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Window,
};

/// Something on its way out. While `is_leaving`, the pointer goes through it to
/// whatever is behind, and nothing in it is hovered or pressed.
pub fn inert(child: impl IntoElement, is_leaving: bool) -> Inert {
    Inert {
        child: child.into_any_element(),
        is_leaving,
    }
}

pub struct Inert {
    child: AnyElement,
    is_leaving: bool,
}

/// What can be seen where something inert is laid out.
#[derive(Default)]
struct Seen(Option<Bounds<Pixels>>);

impl Global for Seen {}

/// What can be seen of the window where an element is laid out, for one that
/// only makes the part of it that shows. What `Window::content_mask` says there
/// is nothing at all inside of something inert.
pub fn seen(window: &Window, cx: &App) -> Bounds<Pixels> {
    let outside = cx.try_global::<Seen>().and_then(|seen| seen.0);
    outside.unwrap_or_else(|| window.content_mask().bounds)
}

/// Has [`seen`] say something else from now on, and says what it said before.
pub(crate) fn see(seen: Option<Bounds<Pixels>>, cx: &mut App) -> Option<Bounds<Pixels>> {
    std::mem::replace(&mut cx.default_global::<Seen>().0, seen)
}

impl Element for Inert {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.is_leaving {
            self.child.prepaint(window, cx);
            return;
        }
        // Where the pointer can reach something is cut to the mask of this
        // phase, and what is drawn to that of the next one.
        let outside = seen(window, cx);
        let before = see(Some(outside), cx);
        let nothing = ContentMask {
            bounds: Bounds::default(),
        };
        window.with_content_mask(Some(nothing), |window| self.child.prepaint(window, cx));
        see(before, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use gpui::{
        Context, InteractiveElement, Modifiers, MouseButton, ParentElement, Render, Styled,
        TestAppContext, VisualTestContext, div, point, px,
    };

    use super::*;

    /// A page, and a layer with a button that covers all of it.
    struct Covered {
        is_leaving: bool,
        pressed: Rc<RefCell<Vec<&'static str>>>,
        shown: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    }

    impl Render for Covered {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let presses = |name: &'static str| {
                let pressed = self.pressed.clone();
                move |_: &gpui::MouseDownEvent, _: &mut Window, _: &mut App| {
                    pressed.borrow_mut().push(name);
                }
            };
            let shown = self.shown.clone();
            let button = div()
                .size_full()
                .on_mouse_down(MouseButton::Left, presses("button"))
                .child(gpui::canvas(
                    move |_, window, cx| shown.borrow_mut().push(seen(window, cx)),
                    |_, (), _, _| {},
                ));
            let layer = div().absolute().inset_0().occlude().child(button);
            div()
                .size_full()
                .child(
                    div()
                        .size_full()
                        .on_mouse_down(MouseButton::Left, presses("page")),
                )
                .child(inert(layer, self.is_leaving))
        }
    }

    #[gpui::test]
    fn a_press_goes_through_what_is_leaving(cx: &mut TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, _| Covered {
            is_leaving: false,
            pressed: Rc::default(),
            shown: Rc::default(),
        });
        let press = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            let at = point(px(40.), px(40.));
            cx.simulate_mouse_move(at, None, Modifiers::default());
            cx.simulate_click(at, Modifiers::default());
            view.update(cx, |this, _| this.pressed.take())
        };
        assert_eq!(press(cx), ["button"]);
        view.update(cx, |this, cx| {
            this.is_leaving = true;
            this.shown.take();
            cx.notify();
        });
        assert_eq!(press(cx), ["page"]);
        // What it shows of itself is what it was before.
        let whole = cx.update(|window, _| window.viewport_size());
        let shown = view.update(cx, |this, _| this.shown.take());
        assert!(!shown.is_empty());
        assert!(shown.iter().all(|seen| seen.size == whole), "{shown:?}");
    }
}
