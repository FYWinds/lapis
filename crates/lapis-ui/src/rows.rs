//! A list of rows of one height inside a page that scrolls.

use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

use crate::{PageScroll, seen};

/// What the rows of a list are drawn into.
#[derive(Debug, Clone, Copy)]
pub struct RowsRoom {
    pub width: Pixels,
    /// The row the pointer is over, as far as the places of the rows tell;
    /// something else may lie on top.
    pub pointed: Option<usize>,
}

type Render = Box<dyn Fn(Range<usize>, RowsRoom, &mut Window, &mut App) -> Vec<AnyElement>>;
type Drift = Box<dyn Fn(usize) -> Pixels>;
type RenderHeading = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// Which rows have a heading before them, all of one height. What comes below
/// is pushed down by it.
#[derive(Debug, Clone, Default)]
pub struct Headings {
    /// In order.
    before: Rc<[usize]>,
    height: f32,
}

impl Headings {
    pub fn new(before: impl Into<Rc<[usize]>>, height: Pixels) -> Self {
        Self {
            before: before.into(),
            height: height.as_f32(),
        }
    }

    /// As high as they are drawn. Counted with any other height, the rows below
    /// would lie over each other or apart.
    pub(crate) fn fitted(&self, window: &Window) -> Self {
        Self {
            before: self.before.clone(),
            height: window.box_length(px(self.height)).as_f32(),
        }
    }

    /// Where a row begins, from the top of the list.
    pub(crate) fn top(&self, row: usize, height: f32) -> f32 {
        let above = self.before.partition_point(|&at| at <= row);
        row as f32 * height + above as f32 * self.height
    }

    /// How many of `count` rows begin above a place.
    pub(crate) fn rows_above(&self, y: f32, height: f32, count: usize) -> usize {
        // A float to usize cast saturates: what is above the list becomes 0.
        let most = ((y / height).ceil() as usize).min(count);
        if self.before.is_empty() {
            return most;
        }
        let (mut from, mut to) = (0, most);
        while from < to {
            let middle = from + (to - from) / 2;
            if self.top(middle, height) < y {
                from = middle + 1;
            } else {
                to = middle;
            }
        }
        to
    }

    fn total(&self) -> f32 {
        self.before.len() as f32 * self.height
    }
}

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
    drift: Option<(Pixels, Drift)>,
    headings: Option<(Headings, RenderHeading)>,
}

impl Rows {
    /// `render` builds the rows of a range.
    pub fn new<R: IntoElement>(
        id: impl Into<ElementId>,
        count: usize,
        height: Pixels,
        scroll: &PageScroll,
        render: impl Fn(Range<usize>, RowsRoom, &mut Window, &mut App) -> Vec<R> + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            count,
            height,
            head: px(0.),
            scroll: scroll.clone(),
            render: Box::new(move |range, room, window, cx| {
                render(range, room, window, cx)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect()
            }),
            drift: None,
            headings: None,
        }
    }

    /// Stands something before some of the rows; `draw` makes the heading at an
    /// index.
    pub fn headings(
        mut self,
        headings: Headings,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.headings = Some((headings, Box::new(draw)));
        self
    }

    /// How much of the page's top a head that sticks there covers.
    pub fn head(mut self, height: Pixels) -> Self {
        self.head = height;
        self
    }

    /// Draws every row so far from its place, for rows on their way there. None
    /// may be farther off than `farthest`.
    pub fn drifting(mut self, farthest: Pixels, by: impl Fn(usize) -> Pixels + 'static) -> Self {
        self.drift = Some((farthest, Box::new(by)));
        self
    }
}

/// The rows of which some part lies between `from` and `to`, both measured
/// from the first row's top.
fn rows_between(
    from: Pixels,
    to: Pixels,
    row: Pixels,
    count: usize,
    headings: &Headings,
) -> Range<usize> {
    if row <= px(0.) || to <= from {
        return 0..0;
    }
    let row = row.as_f32();
    let end = headings.rows_above(to.as_f32(), row, count);
    // What begins a whole row above is out of sight.
    let gone = from.as_f32() - row;
    let mut start = headings.rows_above(gone, row, count).min(end);
    while start < end && headings.top(start, row) <= gone {
        start += 1;
    }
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
        let headings = self.headings.as_ref();
        let headings = headings.map_or(0., |(headings, _)| headings.fitted(window).total());
        let rows = window.box_length(self.height) * self.count as f32;
        style.size.height = (rows + px(headings)).into();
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
        let pitch = window.box_length(self.height);
        let headings = match &self.headings {
            Some((headings, _)) => headings.fitted(window),
            None => Headings::default(),
        };
        let moved = self
            .scroll
            .note_rows(bounds, self.head, pitch, self.count, &headings);
        if moved != px(0.) || self.scroll.is_seeking() {
            // The page itself follows in the next frame.
            window.request_animation_frame();
        }
        // Far down a long list the position has lost its last digits. Rounded
        // to device pixels all rows move together, and their edges stay sharp.
        let top = window.pixel_snap(bounds.top() - moved);
        let mask = seen(window, cx);
        let farthest = self
            .drift
            .as_ref()
            .map_or(px(0.), |(farthest, _)| *farthest);
        let range = rows_between(
            mask.top() - top - farthest,
            mask.bottom() - top + farthest,
            pitch,
            self.count,
            &headings,
        );
        let height = pitch.as_f32();
        let first = range.start;
        let available = size(
            AvailableSpace::Definite(bounds.size.width),
            AvailableSpace::Definite(pitch),
        );
        let mut drawn = Vec::with_capacity(range.len());
        let mouse = window.mouse_position();
        let inside = mouse.x >= bounds.left() && mouse.x < bounds.right() && mouse.y >= top;
        let pointed = inside
            .then(|| {
                let y = (mouse.y - top).as_f32();
                let row = headings.rows_above(y, height, self.count).checked_sub(1)?;
                // Below it may be the heading of the next one.
                (y < headings.top(row, height) + height).then_some(row)
            })
            .flatten()
            .filter(|row| range.contains(row));
        let room = RowsRoom {
            width: bounds.size.width,
            pointed,
        };
        let rows = (self.render)(range, room, window, cx);
        for (index, mut row) in rows.into_iter().enumerate() {
            let index = first + index;
            let drift = self.drift.as_ref().map_or(px(0.), |(_, by)| by(index));
            let y = top + px(headings.top(index, height)) + drift;
            row.layout_as_root(available, window, cx);
            row.prepaint_at(point(bounds.left(), y), window, cx);
            drawn.push(row);
        }
        if let Some((_, draw)) = &self.headings {
            let tall = px(headings.height);
            let available = size(
                AvailableSpace::Definite(bounds.size.width),
                AvailableSpace::Definite(tall),
            );
            for (which, &row) in headings.before.iter().enumerate() {
                let y = top + px(headings.top(row, height)) - tall;
                if y >= mask.bottom() || y + tall <= mask.top() {
                    continue;
                }
                let mut heading = draw(which, window, cx);
                heading.layout_as_root(available, window, cx);
                heading.prepaint_at(point(bounds.left(), y), window, cx);
                drawn.push(heading);
            }
        }
        drawn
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
        let line = seen(window, cx).top() + self.top;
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
        rows_between(px(from), px(to), px(56.), count, &Headings::default())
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

    #[test]
    fn headings_push_down_what_comes_after_them() {
        let headings = Headings::new([0, 8], px(44.));
        assert_eq!(headings.top(0, 40.), 44.);
        assert_eq!(headings.top(7, 40.), 324.);
        assert_eq!(headings.top(8, 40.), 408.);
        let between = |from, to| rows_between(px(from), px(to), px(40.), 14, &headings);
        assert_eq!(between(0., 44.), 0..0);
        assert_eq!(between(0., 45.), 0..1);
        // Only the second heading is in view.
        assert!(between(364., 408.).is_empty());
        assert_eq!(between(363., 409.), 7..9);
        assert_eq!(between(600., 9_000.), 12..14);
    }
}
