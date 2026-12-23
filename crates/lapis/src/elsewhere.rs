//! Views of the application with other services than those: the first start shows
//! its pages with an example.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window,
};

use crate::services::Services;

/// The services of an example. They take the place of those of the application
/// while its views are worked on: made, told of something, or drawn.
///
/// What such a view leaves to be done later finds the services of the
/// application, so nothing may come of it but that it is drawn again.
#[derive(Clone)]
pub struct Elsewhere(Rc<Cell<Option<Services>>>);

impl Elsewhere {
    pub fn new(services: Services) -> Self {
        Self(Rc::new(Cell::new(Some(services))))
    }

    /// Changes their places.
    fn swap(&self, cx: &mut App) {
        let here = cx
            .has_global::<Services>()
            .then(|| cx.remove_global::<Services>());
        if let Some(there) = self.0.replace(here) {
            cx.set_global(there);
        }
    }

    /// Does something to the views. Whoever follows what that changes is told
    /// only after it: see [`Self::run`].
    fn with<R>(&self, cx: &mut App, work: impl FnOnce(&mut App) -> R) -> R {
        // It draws while something else is done here.
        if cx
            .try_global::<Services>()
            .is_some_and(Services::is_example)
        {
            return work(cx);
        }
        self.swap(cx);
        let result = work(cx);
        self.swap(cx);
        result
    }

    /// Does something to the views, with everything that comes of it at once.
    pub fn run<R>(&self, cx: &mut AsyncApp, work: impl FnOnce(&mut AsyncApp) -> R) -> R {
        // The end of each of these is when the others are told.
        cx.update(|cx| self.swap(cx));
        let result = work(cx);
        cx.update(|cx| self.swap(cx));
        result
    }

    /// Draws one of the views.
    pub fn draw(&self, view: impl IntoElement) -> impl IntoElement {
        Drawn {
            elsewhere: self.clone(),
            child: view.into_any_element(),
        }
    }
}

struct Drawn {
    elsewhere: Elsewhere,
    child: AnyElement,
}

impl Drawn {
    fn with<R>(&mut self, cx: &mut App, work: impl FnOnce(&mut AnyElement, &mut App) -> R) -> R {
        self.elsewhere.with(cx, |cx| work(&mut self.child, cx))
    }
}

impl Element for Drawn {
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
