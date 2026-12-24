//! Rectangles on the desktop, in physical pixels.

use gpui::CursorStyle;
use windows::Win32::Foundation::{POINT, RECT};

/// Converts a logical length to physical pixels.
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

/// Moves a rectangle into the work area as far as it fits.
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

/// Expands a rectangle by `by` on all sides.
pub fn around(it: RECT, by: i32) -> RECT {
    RECT {
        left: it.left - by,
        top: it.top - by,
        right: it.right + by,
        bottom: it.bottom + by,
    }
}

/// The smallest rectangle that contains both.
pub fn union(one: RECT, other: RECT) -> RECT {
    RECT {
        left: one.left.min(other.left),
        top: one.top.min(other.top),
        right: one.right.max(other.right),
        bottom: one.bottom.max(other.bottom),
    }
}

/// The edges being dragged.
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

/// Moves the given edges of `start` by `way`, keeping the size between `least`
/// and `most`. The opposite edges stay in place.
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
