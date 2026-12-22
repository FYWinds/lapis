//! A list of rows of one height inside a page that scrolls.

use std::ops::Range;
use std::panic::Location;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

use crate::PageScroll;

type Render = Box<dyn Fn(Range<usize>, Pixels, &mut Window, &mut App) -> Vec<AnyElement>>;

/// Takes the room of all its rows and draws only those one can see, so ten
/// thousand scroll like ten.
///
/// Unlike `uniform_list` it does not scroll by itself. It belongs to the page
/// around it, which can have a header above it and more below it that scroll
/// along.
pub struct Rows {
    id: ElementId,
    count: usize,
    height: Pixels,
    /// Between the top of the list and its first row.
    head: Pixels,
    scroll: PageScroll,
    render: Render,
}

impl Rows {
    /// `render` builds the rows of a range; it is also given how wide they are.
    pub fn new<R: IntoElement>(
        id: impl Into<ElementId>,
        count: usize,
        height: Pixels,
        scroll: &PageScroll,
        render: impl Fn(Range<usize>, Pixels, &mut Window, &mut App) -> Vec<R> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            height,
            head: px(0.),
            scroll: scroll.clone(),
            render: Box::new(move |range, width, window, cx| {
                render(range, width, window, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect()
            }),
        }
    }

    /// How much of the page's top a head that sticks there covers.
    pub fn head(mut self, height: Pixels) -> Self {
        self.head = height;
        self
    }
}

/// The rows of which some part lies between `from` and `to`, both measured
/// from the first row's top.
pub(crate) fn rows_between(from: Pixels, to: Pixels, row: Pixels, count: usize) -> Range<usize> {
    if row <= px(0.) || to <= from {
        return 0..0;
    }
    // A float to usize cast saturates: what is above the list becomes 0.
    let end = ((to / row).ceil() as usize).min(count);
    let start = ((from / row).floor() as usize).min(end);
    start..end
}

impl Element for Rows {
    type RequestLayoutState = ();
    type PrepaintState = Vec<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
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
        let mut style = Style {
            flex_shrink: 0.,
            ..Style::default()
        };
        style.size.width = relative(1.).into();
        style.size.height = (self.height * self.count as f32).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        // Far down a long list the position has lost its last digits. Rounded
        // to device pixels all rows move together, and their edges stay sharp.
        let top = window.pixel_snap(bounds.top());
        self.scroll
            .note_rows(top, self.head, self.height, self.count);
        let mask = window.content_mask().bounds;
        let range = rows_between(
            mask.top() - top,
            mask.bottom() - top,
            self.height,
            self.count,
        );
        let first = range.start;
        let available = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(self.height),
        );
        let mut rows = (self.render)(range, bounds.size.width, window, cx);
        for (index, row) in rows.iter_mut().enumerate() {
            let y = top + self.height * (first + index) as f32;
            row.layout_as_root(available, window, cx);
            row.prepaint_at(point(bounds.left(), y), window, cx);
        }
        rows
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        rows: &mut Vec<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        for row in rows {
            row.paint(window, cx);
        }
    }
}

type RenderHead = Box<dyn FnOnce(bool, Pixels, &mut Window, &mut App) -> AnyElement>;

/// The head of a list, which stays under the top bar while its rows pass
/// below it. Put it into the `relative` parent of the rows, after them.
pub(crate) struct StickyHead {
    top: Pixels,
    height: Pixels,
    render: Option<RenderHead>,
    scroll: PageScroll,
}

impl StickyHead {
    /// `render` is told whether the head has left its place, and its width.
    pub fn new(
        top: Pixels,
        height: Pixels,
        scroll: &PageScroll,
        render: impl FnOnce(bool, Pixels, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            top,
            height,
            render: Some(Box::new(render)),
            scroll: scroll.clone(),
        }
    }
}

impl Element for StickyHead {
    type RequestLayoutState = ();
    type PrepaintState = Option<AnyElement>;

    fn id(&self) -> Option<ElementId> {
        Some("sticky-head".into())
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
        // As large as the whole list, which is how far the head may go.
        let mut style = Style {
            position: gpui::Position::Absolute,
            ..Style::default()
        };
        style.inset = gpui::Edges::all(px(0.).into());
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let line = window.content_mask().bounds.top() + self.top;
        let lowest = (bounds.bottom() - self.height).max(bounds.top());
        let y = window.pixel_snap(line.min(lowest).max(bounds.top()));
        let stuck = bounds.top() < line - px(1.);
        self.scroll.note_stuck(stuck);
        let mut head = self.render.take()?(stuck, bounds.size.width, window, cx);
        let available = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(self.height),
        );
        head.layout_as_root(available, window, cx);
        head.prepaint_at(point(bounds.left(), y), window, cx);
        Some(head)
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        head: &mut Option<AnyElement>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(head) = head {
            head.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn between(from: f32, to: f32, count: usize) -> Range<usize> {
        rows_between(px(from), px(to), px(56.), count)
    }

    #[test]
    fn rows_partly_in_view_count() {
        assert_eq!(between(0., 560., 100), 0..10);
        assert_eq!(between(55., 561., 100), 0..11);
        assert_eq!(between(56., 560., 100), 1..10);
    }

    #[test]
    fn a_view_above_or_below_the_list_has_no_rows() {
        assert!(between(-500., -10., 100).is_empty());
        assert!(between(5600., 6000., 100).is_empty());
        assert_eq!(between(-100., 60., 100), 0..2);
        assert!(between(0., 500., 0).is_empty());
    }
}
