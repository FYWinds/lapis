//! A list of rows with the same height, inside a scrolling page.

use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, IntoElement, LayoutId, Pixels, Style, Window, point, px, relative, size,
};

use crate::{PageScroll, seen};

/// Layout information for the function that builds the rows of a list.
#[derive(Debug, Clone, Copy)]
pub struct RowsRoom {
    pub width: Pixels,
    /// The row under the pointer, judging only by the positions of the rows;
    /// something else may cover it.
    pub pointed: Option<usize>,
}

type Render = Box<dyn Fn(Range<usize>, RowsRoom, &mut Window, &mut App) -> Vec<AnyElement>>;
type Drift = Box<dyn Fn(usize) -> Pixels>;
type RenderHeading = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

/// Which rows have a heading before them, all of the same height. A heading
/// pushes down the rows below it.
#[derive(Debug, Clone, Default)]
pub struct Headings {
    /// Row indices in ascending order.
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

    /// Adjusts the height to that at which the headings are drawn. With any
    /// other height, the rows below would overlap or leave gaps.
    pub(crate) fn fitted(&self, window: &Window) -> Self {
        Self {
            before: self.before.clone(),
            height: window.box_length(px(self.height)).as_f32(),
        }
    }

    /// Top edge of a row, measured from the top of the list.
    pub(crate) fn top(&self, row: usize, height: f32) -> f32 {
        let above = self.before.partition_point(|&at| at <= row);
        row as f32 * height + above as f32 * self.height
    }

    /// How many of `count` rows begin above `y`.
    pub(crate) fn rows_above(&self, y: f32, height: f32, count: usize) -> usize {
        // A float to usize cast saturates: positions above the list become 0.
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

/// Takes up the space of all its rows but draws only the visible ones, so ten
/// thousand rows scroll as fast as ten.
///
/// Unlike `uniform_list`, it does not scroll by itself. It is part of the page
/// around it, which can have content above and below the list that scrolls with
/// it.
pub struct Rows {
    id: ElementId,
    count: usize,
    height: Pixels,
    /// Height of the list's head, which sticks above the rows.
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

    /// Adds headings before some of the rows; `draw` builds the heading at an
    /// index.
    pub fn headings(
        mut self,
        headings: Headings,
        draw: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        self.headings = Some((headings, Box::new(draw)));
        self
    }

    /// Height of a head that sticks to the top of the page and covers rows there.
    pub fn head(mut self, height: Pixels) -> Self {
        self.head = height;
        self
    }

    /// Draws every row at an offset from its place, for rows that are moving
    /// there. No offset may be larger than `farthest`.
    pub fn drifting(mut self, farthest: Pixels, by: impl Fn(usize) -> Pixels + 'static) -> Self {
        self.drift = Some((farthest, Box::new(by)));
        self
    }
}

/// Returns the rows that are at least partly between `from` and `to`, both
/// measured from the top of the first row.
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
    // Rows that begin a whole row height above `from` are out of sight.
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
            // The page itself moves in the next frame.
            window.request_animation_frame();
        }
        // Far down a long list the position loses precision. Snapped to device
        // pixels, all rows move together and their edges stay sharp.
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
                // The pointer may be on the heading below this row.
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

/// The head of a list, which sticks below the top bar while the rows scroll
/// under it. Put it into the `relative` parent of the rows, after them.
pub(crate) struct StickyHead {
    top: Pixels,
    height: Pixels,
    render: Option<RenderHead>,
    scroll: PageScroll,
}

impl StickyHead {
    /// `render` receives whether the head is stuck, and its width.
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
        // As large as the whole list, which limits how far the head can move.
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

    #[test]
    fn a_row_is_drawn_while_a_part_of_it_is_in_view() {
        let between = |from: f32, to: f32, headings: &Headings| {
            rows_between(px(from), px(to), px(40.), 14, headings)
        };
        let none = Headings::default();
        assert_eq!(between(39., 401., &none), 0..11);
        assert_eq!(between(40., 400., &none), 1..10);
        assert!(between(-500., -10., &none).is_empty());
        assert!(between(600., 900., &none).is_empty());

        let headings = Headings::new([0, 8], px(44.));
        assert_eq!(between(0., 45., &headings), 0..1);
        // Only the second heading is in view.
        assert!(between(364., 408., &headings).is_empty());
        assert_eq!(between(363., 409., &headings), 7..9);
        assert_eq!(between(600., 9_000., &headings), 12..14);
    }
}
