//! Rectangles on the desktop, in physical pixels.

use gpui::CursorStyle;
use windows::Win32::Foundation::{POINT, RECT};

/// So many physical pixels are as long as this.
pub fn physical(length: f32, scale: f32) -> i32 {
    (length * scale).round() as i32
}

pub fn contains(rect: RECT, at: POINT) -> bool {
    (rect.left..rect.right).contains(&at.x) && (rect.top..rect.bottom).contains(&at.y)
}

pub fn size_of_rect(rect: RECT) -> POINT {
    POINT {
        x: rect.right - rect.left,
        y: rect.bottom - rect.top,
    }
}

/// The same rectangle, moved into the work area as far as it fits.
pub fn kept_within(rect: RECT, work: RECT) -> RECT {
    let size = size_of_rect(rect);
    let left = (rect.left).clamp(work.left, (work.right - size.x).max(work.left));
    let top = (rect.top).clamp(work.top, (work.bottom - size.y).max(work.top));
    RECT {
        left,
        top,
        right: left + size.x,
        bottom: top + size.y,
    }
}

pub fn overlap(one: RECT, other: RECT) -> bool {
    one.left < other.right
        && other.left < one.right
        && one.top < other.bottom
        && other.top < one.bottom
}

/// So far around a rectangle.
pub fn around(it: RECT, by: i32) -> RECT {
    RECT {
        left: it.left - by,
        top: it.top - by,
        right: it.right + by,
        bottom: it.bottom + by,
    }
}

/// What holds both of them.
pub fn union(one: RECT, other: RECT) -> RECT {
    RECT {
        left: one.left.min(other.left),
        top: one.top.min(other.top),
        right: one.right.max(other.right),
        bottom: one.bottom.max(other.bottom),
    }
}

/// The edges that a hand has hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

impl Edges {
    pub fn cursor(self) -> CursorStyle {
        match (self.left || self.right, self.top || self.bottom) {
            (false, false) => CursorStyle::Arrow,
            (true, false) => CursorStyle::ResizeLeftRight,
            (false, true) => CursorStyle::ResizeUpDown,
            _ if self.left == self.top => CursorStyle::ResizeUpLeftDownRight,
            _ => CursorStyle::ResizeUpRightDownLeft,
        }
    }
}

/// `start` with those edges moved by `way`, between two sizes. The opposite
/// ones stay where they are.
pub fn stretched(edges: Edges, start: RECT, way: POINT, least: POINT, most: POINT) -> RECT {
    let size = size_of_rect(start);
    let mut rect = start;
    if edges.right {
        rect.right = start.left + (size.x + way.x).clamp(least.x, most.x);
    } else if edges.left {
        rect.left = start.right - (size.x - way.x).clamp(least.x, most.x);
    }
    if edges.bottom {
        rect.bottom = start.top + (size.y + way.y).clamp(least.y, most.y);
    } else if edges.top {
        rect.top = start.bottom - (size.y - way.y).clamp(least.y, most.y);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 800,
    };
    const START: RECT = RECT {
        left: 100,
        top: 100,
        right: 400,
        bottom: 200,
    };

    #[test]
    fn stretching_leaves_the_opposite_edges() {
        let (least, most) = (POINT { x: 200, y: 50 }, POINT { x: 500, y: 150 });
        let corner = Edges {
            left: true,
            bottom: true,
            ..Edges::default()
        };
        let stretch = |x, y| {
            let rect = stretched(corner, START, POINT { x, y }, least, most);
            assert_eq!((rect.right, rect.top), (START.right, START.top));
            (rect.left, rect.bottom)
        };
        assert_eq!(stretch(-50, 20), (50, 220));
        assert_eq!(stretch(900, 900), (200, 250));
        assert_eq!(stretch(-900, -900), (-100, 150));
    }

    #[test]
    fn a_window_from_a_screen_that_is_gone_comes_back() {
        let gone = RECT {
            left: 2500,
            top: -300,
            right: 2800,
            bottom: -200,
        };
        let kept = kept_within(gone, WORK);
        assert_eq!((kept.left, kept.top), (700, 0));
        // What is too large begins where the screen does.
        let large = RECT {
            left: 50,
            top: 50,
            right: 1450,
            bottom: 150,
        };
        assert_eq!(kept_within(large, WORK).left, 0);
    }
}
