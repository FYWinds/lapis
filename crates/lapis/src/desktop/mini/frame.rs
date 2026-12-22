//! How large the card of the mini player is in each of its shapes, where the
//! cover is on it, and where all of that is on the desktop.
//!
//! The window is always as large as the largest card needs. The card hangs in
//! that one of its corners which is nearest to a corner of the screen, so it
//! can grow without the window being touched.

use lapis_store::settings::{MiniView, Remembered};
use windows::Win32::Foundation::{POINT, RECT};

use super::super::window::{Edges, kept_within, size_of_rect};

/// Around the card, for its shadow.
pub const MARGIN: f32 = 44.;
/// The largest card there is.
const LARGEST: Size = (600., 760.);
/// The whole window.
pub const ROOM: Size = (LARGEST.0 + 2. * MARGIN, LARGEST.1 + 2. * MARGIN);
/// From the edges of the screen, before anybody moves it.
const AWAY: f32 = 28.;
/// So much of the screen the card leaves at least.
const LEFT_OVER: f32 = 24.;

/// Above and below what stands in the middle of the tall card.
pub const HEAD: f32 = 48.;
pub const LYRICS_TOP: f32 = 112.;
pub const FOOT: f32 = 118.;

/// Width and height in logical pixels.
pub type Size = (f32, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    Bar,
    Cover,
    Tall,
}

impl Shape {
    pub fn of(view: MiniView) -> Self {
        match view {
            MiniView::Bar => Self::Bar,
            MiniView::Cover => Self::Cover,
            MiniView::Lyrics | MiniView::Queue => Self::Tall,
        }
    }

    /// As the user left it.
    pub fn size(self, remembered: &Remembered) -> Size {
        match self {
            Self::Bar => (remembered.mini_bar_width, 60.),
            Self::Cover => (remembered.mini_cover_size, remembered.mini_cover_size),
            Self::Tall => (remembered.mini_tall_width, remembered.mini_tall_height),
        }
    }

    pub fn remember(self, (width, height): Size, remembered: &mut Remembered) {
        match self {
            Self::Bar => remembered.mini_bar_width = width,
            Self::Cover => remembered.mini_cover_size = width,
            Self::Tall => {
                (remembered.mini_tall_width, remembered.mini_tall_height) = (width, height);
            }
        }
    }

    /// The smallest and the largest.
    fn limits(self) -> (Size, Size) {
        match self {
            Self::Bar => ((320., 60.), (600., 60.)),
            Self::Cover => ((220., 220.), (460., 460.)),
            Self::Tall => ((280., 420.), LARGEST_TALL),
        }
    }

    pub fn radius(self) -> f32 {
        match self {
            Self::Bar => 20.,
            Self::Cover | Self::Tall => 18.,
        }
    }
}

const LARGEST_TALL: Size = (460., 760.);

/// What is laid out on the card. Between two of them the old one fades while
/// the new one comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub shape: Shape,
    /// The cover has the place of the lyrics as well.
    pub is_large: bool,
}

/// Where the cover is on the card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Square {
    pub left: f32,
    pub top: f32,
    pub side: f32,
    pub radius: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub size: Size,
    pub radius: f32,
    pub cover: Square,
}

fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

impl Frame {
    pub fn new(layout: Layout, size: Size) -> Self {
        let (width, height) = size;
        let square = |left: f32, top: f32, side: f32, radius: f32| Square {
            left,
            top,
            side,
            radius,
        };
        let cover = match layout.shape {
            Shape::Bar => square(8., 8., 44., 12.),
            Shape::Cover => square(0., 0., width, 18.),
            Shape::Tall if !layout.is_large => square(16., HEAD, 56., 10.),
            Shape::Tall => {
                // Name and state stand below it.
                let room = height - HEAD - 122.;
                let side = (width - 56.).min(room - 104.).clamp(120., 400.).round();
                let above = ((room - side - 100.) / 2.).round().max(0.);
                square(((width - side) / 2.).round(), HEAD + above, side, 12.)
            }
        };
        Self {
            size,
            radius: layout.shape.radius(),
            cover,
        }
    }

    /// Part of the way to another one.
    pub fn mix(self, to: Self, part: f32) -> Self {
        let at = |from: f32, to: f32| mix(from, to, part);
        Self {
            size: (at(self.size.0, to.size.0), at(self.size.1, to.size.1)),
            radius: at(self.radius, to.radius),
            cover: Square {
                left: at(self.cover.left, to.cover.left),
                top: at(self.cover.top, to.cover.top),
                side: at(self.cover.side, to.cover.side),
                radius: at(self.cover.radius, to.cover.radius),
            },
        }
    }
}

/// The corner of the window that the card hangs in, and how far it is from its
/// place there.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Slot {
    pub right: bool,
    pub bottom: bool,
    pub offset: Size,
}

fn physical(length: f32, scale: f32) -> i32 {
    (length * scale).round() as i32
}

pub fn physical_size((width, height): Size, scale: f32) -> POINT {
    POINT {
        x: physical(width, scale),
        y: physical(height, scale),
    }
}

fn rect(left: i32, top: i32, size: POINT) -> RECT {
    RECT {
        left,
        top,
        right: left + size.x,
        bottom: top + size.y,
    }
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

pub fn union(one: RECT, other: RECT) -> RECT {
    RECT {
        left: one.left.min(other.left),
        top: one.top.min(other.top),
        right: one.right.max(other.right),
        bottom: one.bottom.max(other.bottom),
    }
}

impl Slot {
    /// For a card there: it grows into the screen.
    pub fn nearest(card: RECT, work: RECT) -> Self {
        Self {
            right: card.left + card.right > work.left + work.right,
            bottom: card.top + card.bottom > work.top + work.bottom,
            offset: (0., 0.),
        }
    }

    /// For a card that is stretched by these edges: the others stay.
    pub fn opposite(edges: Edges) -> Self {
        Self {
            right: edges.left,
            bottom: edges.top,
            offset: (0., 0.),
        }
    }

    pub fn is_in_corner_of(self, other: Self) -> bool {
        (self.right, self.bottom) == (other.right, other.bottom)
    }

    /// Where a card of this size is in the window.
    pub fn card(self, (width, height): Size) -> (f32, f32) {
        let at = |far: bool, length: f32, room: f32, offset: f32| {
            let near = if far { room - MARGIN - length } else { MARGIN };
            near + offset
        };
        (
            at(self.right, width, ROOM.0, self.offset.0),
            at(self.bottom, height, ROOM.1, self.offset.1),
        )
    }

    /// The same in physical pixels of the window.
    pub fn part(self, size: Size, scale: f32) -> RECT {
        let (left, top) = self.card(size);
        let (size, all) = (physical_size(size, scale), physical_size(ROOM, scale));
        let margin = physical(MARGIN, scale);
        // From the edge it hangs on, or rounding would move it.
        let left = if self.right {
            all.x - margin - size.x + physical(self.offset.0, scale)
        } else {
            physical(left, scale)
        };
        let top = if self.bottom {
            all.y - margin - size.y + physical(self.offset.1, scale)
        } else {
            physical(top, scale)
        };
        rect(left, top, size)
    }

    /// Where the window has to be for a card there, without an offset.
    pub fn window(self, card: RECT, scale: f32) -> RECT {
        let (size, margin) = (physical_size(ROOM, scale), physical(MARGIN, scale));
        let left = if self.right {
            card.right + margin - size.x
        } else {
            card.left - margin
        };
        let top = if self.bottom {
            card.bottom + margin - size.y
        } else {
            card.top - margin
        };
        rect(left, top, size)
    }

    /// How far a card that is at `now` is from one at `to`, seen from the
    /// corner it hangs in.
    pub fn away(self, now: RECT, to: RECT, scale: f32) -> Size {
        let x = if self.right {
            now.right - to.right
        } else {
            now.left - to.left
        };
        let y = if self.bottom {
            now.bottom - to.bottom
        } else {
            now.top - to.top
        };
        (x as f32 / scale, y as f32 / scale)
    }
}

pub fn overlap(one: RECT, other: RECT) -> bool {
    one.left < other.right
        && other.left < one.right
        && one.top < other.bottom
        && other.top < one.bottom
}

/// The size that is wanted, as far as the screen has the room.
pub fn fitted((width, height): Size, work: RECT, scale: f32) -> Size {
    let room = size_of_rect(work);
    (
        width.min(room.x as f32 / scale - LEFT_OVER),
        height.min(room.y as f32 / scale - LEFT_OVER),
    )
}

/// Where the card is before anybody has moved it.
pub fn first_place(size: Size, work: RECT, scale: f32) -> RECT {
    let (size, away) = (physical_size(size, scale), physical(AWAY, scale));
    rect(work.right - away - size.x, work.top + away, size)
}

/// Where a card goes that changes its size: from the corner nearest to one of
/// the screen's, or to both sides if it stands in the middle.
pub fn resized(card: RECT, size: Size, work: RECT, scale: f32) -> RECT {
    let new = physical_size(size, scale);
    let corner = Slot::nearest(card, work);
    let middle = (card.left + card.right - work.left - work.right).abs() / 2;
    let left = if middle < physical(2., scale) {
        (card.left + card.right - new.x) / 2
    } else if corner.right {
        card.right - new.x
    } else {
        card.left
    };
    let top = if corner.bottom {
        card.bottom - new.y
    } else {
        card.top
    };
    kept_within(rect(left, top, new), work)
}

/// The size of a card that is stretched: how it was, and how far the pointer
/// has gone since, which holds these edges.
pub fn stretched(
    shape: Shape,
    edges: Edges,
    start: RECT,
    way: POINT,
    work: RECT,
    scale: f32,
) -> Size {
    let (least, most) = shape.limits();
    let old = size_of_rect(start);
    let (width, height) = (old.x as f32 / scale, old.y as f32 / scale);
    let (x, y) = (way.x as f32 / scale, way.y as f32 / scale);
    let more = |low: bool, high: bool, by: f32| match (low, high) {
        (true, _) => Some(-by),
        (_, true) => Some(by),
        _ => None,
    };
    let (wider, higher) = (
        more(edges.left, edges.right, x),
        more(edges.top, edges.bottom, y),
    );
    // Up to the edge of the screen it is stretched towards.
    let room = |low: bool, from: i32, to: i32, start: i32, end: i32| {
        let room = if low { to - start } else { end - from };
        room as f32 / scale
    };
    let room = (
        room(edges.left, start.left, start.right, work.left, work.right),
        room(edges.top, start.top, start.bottom, work.top, work.bottom),
    );
    let within =
        |value: f32, least: f32, most: f32, room: f32| value.min(most.min(room)).max(least).round();
    if shape == Shape::Cover {
        let by = wider.into_iter().chain(higher).reduce(f32::max);
        let side = width + by.unwrap_or(0.);
        let side = within(side, least.0, most.0, room.0.min(room.1));
        return (side, side);
    }
    (
        within(width + wider.unwrap_or(0.), least.0, most.0, room.0),
        within(height + higher.unwrap_or(0.), least.1, most.1, room.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 2560,
        bottom: 1392,
    };

    fn at(left: i32, top: i32, width: i32, height: i32) -> RECT {
        rect(
            left,
            top,
            POINT {
                x: width,
                y: height,
            },
        )
    }

    #[test]
    fn a_card_is_where_its_window_says_at_every_scale() {
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            for (right, bottom) in [(false, false), (false, true), (true, false), (true, true)] {
                let slot = Slot {
                    right,
                    bottom,
                    offset: (0., 0.),
                };
                for size in [(372., 60.), (301., 301.), (333., 571.)] {
                    let wanted = physical_size(size, scale);
                    let card = at(907, 411, wanted.x, wanted.y);
                    let window = slot.window(card, scale);
                    let part = slot.part(size, scale);
                    let seen = at(
                        window.left + part.left,
                        window.top + part.top,
                        size_of_rect(part).x,
                        size_of_rect(part).y,
                    );
                    assert_eq!(seen, card, "{slot:?} {size:?} at {scale}");
                }
            }
        }
    }

    #[test]
    fn it_grows_from_the_nearest_corner_and_stays_on_the_screen() {
        // Below on the right: that corner stays.
        let low = at(1900, 1200, 558, 90);
        let grown = resized(low, (320., 520.), WORK, 1.5);
        assert_eq!((grown.right, grown.bottom), (low.right, low.bottom));
        // In the middle: to both sides.
        let middle = at(1001, 100, 558, 90);
        let grown = resized(middle, (320., 520.), WORK, 1.5);
        assert_eq!((grown.left, grown.right), (1040, 1520));
        // Half way down there is not enough room below.
        let half = at(0, 640, 558, 90);
        let grown = resized(half, (460., 760.), WORK, 1.5);
        assert_eq!((grown.top, grown.bottom), (252, 1392));
    }

    #[test]
    fn stretching_keeps_to_the_limits_and_the_cover_square() {
        let right = Edges {
            right: true,
            ..Edges::default()
        };
        let corner = Edges {
            left: true,
            top: true,
            ..Edges::default()
        };
        let way = |x: i32, y: i32| POINT { x, y };
        let bar = at(100, 100, 558, 90);
        let size = |way| stretched(Shape::Bar, right, bar, way, WORK, 1.5);
        assert_eq!(size(way(30, 500)), (392., 60.));
        assert_eq!(size(way(3000, 0)), (600., 60.));
        assert_eq!(size(way(-3000, 0)), (320., 60.));
        // Whichever way it is pulled further.
        let cover = at(900, 600, 450, 450);
        let size = |way| stretched(Shape::Cover, corner, cover, way, WORK, 1.5);
        assert_eq!(size(way(-15, -60)), (340., 340.));
        // Not beyond the edge of the screen.
        let near = at(2560 - 480 - 60, 100, 480, 780);
        let tall = stretched(Shape::Tall, right, near, way(900, 0), WORK, 1.5);
        assert_eq!(tall, (360., 520.));
    }

    #[test]
    fn a_large_cover_leaves_room_for_the_words() {
        let layout = Layout {
            shape: Shape::Tall,
            is_large: true,
        };
        for size in [(280., 420.), (320., 520.), (460., 760.)] {
            let Square { top, side, .. } = Frame::new(layout, size).cover;
            assert!(
                top >= HEAD && top + side + 94. <= size.1 - FOOT + 4.,
                "{size:?}"
            );
        }
    }
}
