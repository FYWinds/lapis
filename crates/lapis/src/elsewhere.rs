//! Runs views of the application with a different set of services. The
//! onboarding uses this to show real pages with example data.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AsyncApp, Bounds, Element, ElementId, GlobalElementId, InspectorElementId,
    IntoElement, LayoutId, Pixels, Window,
};

use crate::services::Services;

/// The services of an example. They replace the services of the application
/// while the example's views are created, updated or drawn.
///
/// Tasks that such a view starts run later, with the services of the
/// application, so they must not do more than redraw the view.
#[derive(Clone)]
pub struct Elsewhere(Rc<Cell<Option<Services>>>);

impl Elsewhere {
    pub fn new(services: Services) -> Self {
        Self(Rc::new(Cell::new(Some(services))))
    }

    /// Exchanges the current services with the stored ones.
    fn swap(&self, cx: &mut App) {
        let here = cx
            .has_global::<Services>()
            .then(|| cx.remove_global::<Services>());
        if let Some(there) = self.0.replace(here) {
            cx.set_global(there);
        }
    }

    /// Runs `work` on the views. Observers are only notified afterwards, with the
    /// services of the application; see [`Self::run`].
    fn with<R>(&self, cx: &mut App, work: impl FnOnce(&mut App) -> R) -> R {
        // Already swapped if a view is drawn during `run`.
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

    /// Runs `work` on the views, including the observers it triggers.
    pub fn run<R>(&self, cx: &mut AsyncApp, work: impl FnOnce(&mut AsyncApp) -> R) -> R {
        // Observers are notified at the end of each `update`.
        cx.update(|cx| self.swap(cx));
        let result = work(cx);
        cx.update(|cx| self.swap(cx));
        result
    }

    /// Wraps a view so that it is drawn with the services of the example.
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
