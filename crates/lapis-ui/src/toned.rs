//! Other colours for a part of a window.

use std::{borrow::BorrowMut, panic::Location};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Window,
};

use crate::Theme;

/// Has `work` find other colours than those of the application.
pub fn with_theme<C: BorrowMut<App>, R>(
    theme: &mut Theme,
    cx: &mut C,
    work: impl FnOnce(&mut C) -> R,
) -> R {
    std::mem::swap(cx.borrow_mut().global_mut::<Theme>(), theme);
    let result = work(cx);
    std::mem::swap(cx.borrow_mut().global_mut::<Theme>(), theme);
    result
}

/// Has everything inside of it take its colours from another theme. Menus and
/// tooltips that open from there keep those of the application.
pub struct Toned {
    /// Changes places with that of the application while the child is worked on.
    theme: Theme,
    child: AnyElement,
}

impl Toned {
    pub fn new(theme: Theme, child: impl IntoElement) -> Self {
        Self {
            theme,
            child: child.into_any_element(),
        }
    }

    fn with<R>(&mut self, cx: &mut App, work: impl FnOnce(&mut AnyElement, &mut App) -> R) -> R {
        with_theme(&mut self.theme, cx, |cx| work(&mut self.child, cx))
    }
}

impl Element for Toned {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = self.with(cx, |child, cx| child.request_layout(window, cx));
        (layout, ())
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
        self.with(cx, |child, cx| {
            child.prepaint(window, cx);
        });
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
        self.with(cx, |child, cx| child.paint(window, cx));
    }
}
