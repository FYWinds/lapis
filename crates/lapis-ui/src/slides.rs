//! Rows of a list, or cards in columns, that glide to their new positions when
//! the user changes them. Scrolling, resizing and any other change moves them at
//! once.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Element, ElementId, GlobalElementId, InspectorElementId, IntoElement,
    LayoutId, Pixels, Point, Window, canvas, div, point, prelude::*, px,
};

use crate::motion;

const GLIDE: Duration = Duration::from_millis(300);
const ENTER: Duration = Duration::from_millis(360);
/// How far below its position a new row starts.
const RISE: f32 = 4.;

#[derive(Default)]
struct State {
    /// Origin of the list, which moves when it is scrolled.
    origin: Point<Pixels>,
    /// Visible position of every row, relative to the origin.
    places: HashMap<ElementId, Point<Pixels>>,
    /// The positions when the user changed something, and the time of that.
    before: Option<(HashMap<ElementId, Point<Pixels>>, Instant)>,
}

/// Tracks the positions of the rows of one list. The owner of the list keeps it.
#[derive(Clone, Default)]
pub struct Slides(Rc<RefCell<State>>);

impl Slides {
    /// Call this when the user changes the list, before the change is drawn.
    pub fn begin(&self) {
        let mut state = self.0.borrow_mut();
        state.before = Some((state.places.clone(), Instant::now()));
    }

    /// Has to be placed above all rows, inside the scrolling content.
    pub fn top(&self) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            move |bounds: Bounds<Pixels>, _, _| {
                let mut state = state.borrow_mut();
                state.origin = bounds.origin;
                // Forgets rows that no longer exist.
                state.places.clear();
            },
            |_, _, _, _| {},
        )
        .h(px(0.))
        .w_full()
    }

    /// A row, shifted from its position by `aside`.
    pub fn row(
        &self,
        id: ElementId,
        aside: Pixels,
        child: AnyElement,
        window: &mut Window,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let since = {
            let state = self.0.borrow();
            let before = state.before.as_ref();
            before.and_then(|(before, since)| (!before.contains_key(&id)).then_some(*since))
        };
        let entered = since.map_or(1., |since| {
            motion::since(since, ENTER, motion::EMPHASIZED_OUT, window, cx)
        });
        Row {
            id,
            state: self.0.clone(),
            aside: aside + px(RISE) * (1. - entered),
            entering: entered < 1.,
            child: div()
                .w_full()
                .opacity(entered)
                .child(child)
                .into_any_element(),
        }
    }
}

struct Row {
    id: ElementId,
    state: Rc<RefCell<State>>,
    aside: Pixels,
    entering: bool,
    child: AnyElement,
}

impl Element for Row {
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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let aside = {
            let mut state = self.state.borrow_mut();
            let place = bounds.origin - state.origin;
            let mut aside = point(px(0.), self.aside);
            if self.aside == px(0.)
                && !self.entering
                && let Some((before, since)) = &state.before
                && let Some(&before) = before.get(&self.id)
            {
                let done = motion::since(*since, GLIDE, motion::EMPHASIZED_OUT, window, cx);
                aside = (before - place) * (1. - done);
            }
            state.places.insert(self.id.clone(), place + aside);
            aside
        };
        window.with_element_offset(aside, |window| {
            self.child.prepaint(window, cx);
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
        self.child.paint(window, cx);
    }
}
