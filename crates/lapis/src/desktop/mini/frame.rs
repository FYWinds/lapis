//! Sizes of the mini player card in each shape, the position of the cover on
//! it, and the resulting positions on the desktop.
//!
//! The window always has the size of the largest card. The card is anchored to
//! the window corner that is nearest to a corner of the screen, so it can grow
//! without moving or resizing the window.

use lapis_store::settings::{MiniView, Remembered};
use lapis_ui::motion::mix;
use windows::Win32::Foundation::{POINT, RECT};

use super::super::geometry::{Edges, kept_within, physical, size_of_rect};

/// Space around the card for its shadow.
pub const MARGIN: f32 = 44.;
/// Maximum width and height of a card in any shape.
const LARGEST: Size = (600., 760.);
/// Size of the whole window.
pub const ROOM: Size = (LARGEST.0 + 2. * MARGIN, LARGEST.1 + 2. * MARGIN);
/// Distance from the screen edges until the user moves the card.
const AWAY: f32 = 28.;
/// The card stays at least this much smaller than the work area.
const LEFT_OVER: f32 = 24.;

/// Vertical layout of the tall card: the top of the cover, and the space above
/// and below the lyrics.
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

    /// The size the user last chose.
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

    /// The smallest and the largest size.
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

/// The layout of the card's content. When it changes, the old content fades out
/// while the new content fades in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    pub shape: Shape,
    /// The cover also takes up the space of the lyrics.
    pub is_large: bool,
}

/// Position and size of the cover on the card.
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
                // The title and status go below it.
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

    /// Interpolates towards `to`. `part` is the progress, from 0 to 1.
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

/// The window corner that the card is anchored to, and the card's offset from
/// its normal position there.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Slot {
    pub right: bool,
    pub bottom: bool,
    pub offset: Size,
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

impl Slot {
    /// The corner that lets a card at this position grow into the screen.
    pub fn nearest(card: RECT, work: RECT) -> Self {
        Self {
            right: card.left + card.right > work.left + work.right,
            bottom: card.top + card.bottom > work.top + work.bottom,
            offset: (0., 0.),
        }
    }

    /// The corner that stays in place while the card is resized by `edges`.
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

    /// The position of a card of this size in the window.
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

    /// The rectangle of the card in the window, in physical pixels.
    pub fn part(self, size: Size, scale: f32) -> RECT {
        let (left, top) = self.card(size);
        let (size, all) = (physical_size(size, scale), physical_size(ROOM, scale));
        let margin = physical(MARGIN, scale);
        // Measured from the anchored edge, otherwise rounding would move it.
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

    /// The window rectangle that puts the card at `card`, without an offset.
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

    /// The offset of a card at `now` from one at `to`, measured at the anchored
    /// corner.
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

/// Limits a size to the space on the screen.
pub fn fitted((width, height): Size, work: RECT, scale: f32) -> Size {
    let room = size_of_rect(work);
    (
        width.min(room.x as f32 / scale - LEFT_OVER),
        height.min(room.y as f32 / scale - LEFT_OVER),
    )
}

/// Where the card goes if the user has not moved it yet.
pub fn first_place(size: Size, work: RECT, scale: f32) -> RECT {
    let (size, away) = (physical_size(size, scale), physical(AWAY, scale));
    rect(work.right - away - size.x, work.top + away, size)
}

/// The card's rectangle after a change of its size. It grows from the corner
/// nearest to a screen corner, or to both sides if it is centered horizontally.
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

/// The size of a card that is resized by dragging `edges`. `start` is its
/// rectangle at the beginning, `way` how far the pointer has moved since.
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
    // Stop at the screen edge in the direction of the drag.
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

    #[test]
    fn a_card_is_where_it_was_left_whichever_corner_it_hangs_in() {
        // At this scale, the sides of the card do not fall on whole pixels.
        let (scale, size) = (1.5, (301., 571.));
        let card = rect(907, 411, physical_size(size, scale));
        for far in [false, true] {
            let slot = Slot {
                right: far,
                bottom: far,
                offset: (0., 0.),
            };
            let (window, part) = (slot.window(card, scale), slot.part(size, scale));
            let (left, top) = (window.left + part.left, window.top + part.top);
            assert_eq!(rect(left, top, size_of_rect(part)), card, "{slot:?}");
        }
    }

    #[test]
    fn it_grows_no_further_than_the_screen() {
        let work = rect(0, 0, POINT { x: 2560, y: 1392 });
        // Halfway down the screen, there is not enough room below the card.
        let card = rect(0, 640, POINT { x: 558, y: 90 });
        let grown = resized(card, (460., 760.), work, 1.5);
        assert!(grown.top >= work.top && grown.bottom <= work.bottom);
    }
}
