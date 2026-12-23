//! Elements that are still visible but no longer react to the pointer.

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, Global, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Window,
};

/// Wraps an element that is being removed. While `is_leaving` is set, pointer
/// events pass through to whatever is behind it, and nothing in it is hovered or
/// pressed.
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

/// The visible area inside the inert element that is being laid out.
#[derive(Default)]
struct Seen(Option<Bounds<Pixels>>);

impl Global for Seen {}

/// The visible part of the window at the current element, for elements that only
/// render what is visible. Use this instead of `Window::content_mask`, which is
/// empty inside an inert element.
pub fn seen(window: &Window, cx: &App) -> Bounds<Pixels> {
    let outside = cx.try_global::<Seen>().and_then(|seen| seen.0);
    outside.unwrap_or_else(|| window.content_mask().bounds)
}

/// Overrides the result of [`seen`] and returns the previous override.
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
        // Hit testing uses the content mask of this phase, and drawing uses that
        // of the paint phase.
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
