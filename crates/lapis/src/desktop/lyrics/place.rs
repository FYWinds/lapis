//! Size and position of the lyrics windows. Desktop coordinates are in physical
//! pixels, everything inside a window is in logical pixels.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use lapis_store::settings::{LyricDirection, LyricsPlace};
use windows::Win32::Foundation::{POINT, RECT};

use crate::desktop::geometry::{Edges, kept_within, overlap, physical, size_of_rect, stretched};

pub const SMALLEST: u8 = 20;
pub const LARGEST: u8 = 72;
/// Padding around the text, across the lines and along them.
pub const PAD: f32 = 16.;
pub const INSET: f32 = 24.;
/// Between the text and the strip, and between the strip and its panels.
const GAP: f32 = 8.;
/// Minimum distance of the strip and its panels from the screen edges.
const MARGIN: f32 = 6.;
/// Maximum size of a panel that opens from the strip.
const ROOM: Size<f32> = Size {
    width: 356.,
    height: 196.,
};
/// How far the shadow of the strip extends.
pub const SHADOW: f32 = 8.;
pub const STRIP: f32 = 40.;

/// Font size of the second line.
pub fn second_size(size: f32) -> f32 {
    (size * 0.56).max(14.)
}

pub const FIRST_HEIGHT: f32 = 1.36;
pub const SECOND_HEIGHT: f32 = 1.4;

/// Space between the two lines.
pub fn between(size: f32) -> f32 {
    size * 0.12
}

/// Size of the window across the lines.
pub fn thickness(size: u8, has_second: bool) -> f32 {
    let size = f32::from(size);
    let second = if has_second {
        second_size(size) * SECOND_HEIGHT + between(size)
    } else {
        0.
    };
    (2. * PAD + size * FIRST_HEIGHT + second).round()
}

/// The largest font size that fits into a window of this thickness.
pub fn size_for(wanted: f32, has_second: bool) -> u8 {
    (SMALLEST..=LARGEST)
        .rev()
        .find(|size| thickness(*size, has_second) <= wanted)
        .unwrap_or(SMALLEST)
}

pub fn shortest(is_vertical: bool) -> f32 {
    if is_vertical { 220. } else { 320. }
}

pub fn is_vertical(direction: LyricDirection) -> bool {
    direction == LyricDirection::Vertical
}

/// The rectangle of the lyrics window. `place` is its saved center in physical
/// pixels and its length along the lines, or `None` if the user has not moved
/// it. In that case it avoids `mini`, the mini player.
pub fn text(
    place: Option<&LyricsPlace>,
    mini: Option<RECT>,
    thickness: f32,
    is_vertical: bool,
    work: RECT,
    scale: f32,
) -> RECT {
    let mini = mini.filter(|mini| place.is_none() && overlap(*mini, work));
    let work = match mini {
        Some(mini) => beside_mini(mini, thickness, is_vertical, work, scale),
        None => work,
    };
    let area = size_of_rect(work);
    let length = place.map_or(if is_vertical { 600. } else { 780. }, |place| place.length);
    let whole = if is_vertical { area.y } else { area.x } as f32 / scale;
    let length = length
        .min(whole - 24.)
        .max(shortest(is_vertical).min(whole));
    let (length, thickness) = (physical(length, scale), physical(thickness, scale));
    let size = if is_vertical {
        POINT {
            x: thickness,
            y: length,
        }
    } else {
        POINT {
            x: length,
            y: thickness,
        }
    };
    let (left, top) = match place {
        Some(place) => (
            (place.x - size.x as f32 / 2.).round() as i32,
            (place.y - size.y as f32 / 2.).round() as i32,
        ),
        None if is_vertical => (
            work.right - physical(28., scale) - size.x,
            work.top + (area.y - size.y) / 2,
        ),
        None => (
            work.left + (area.x - size.x) / 2,
            work.bottom - physical(30., scale) - size.y,
        ),
    };
    let rect = RECT {
        left,
        top,
        right: left + size.x,
        bottom: top + size.y,
    };
    kept_within(rect, work)
}

/// The part of the screen for text that has not been moved yet: the area beside
/// the mini player if that is in the way, otherwise the whole work area.
fn beside_mini(mini: RECT, thickness: f32, is_vertical: bool, work: RECT, scale: f32) -> RECT {
    let area = size_of_rect(work);
    let in_the_way = if is_vertical {
        mini.right > work.right - physical(28. + thickness, scale)
    } else {
        let low = work.bottom - physical(30. + thickness + 56., scale);
        let middle = work.left + area.x / 2;
        let half = physical(780. / 2. + 12., scale);
        mini.bottom > low && mini.left < middle + half && mini.right > middle - half
    };
    if !in_the_way {
        return work;
    }
    let before = RECT {
        right: mini.left,
        ..work
    };
    let after = RECT {
        left: mini.right,
        ..work
    };
    let least = if is_vertical {
        thickness + 28.
    } else {
        shortest(is_vertical) + 24.
    };
    // Without enough room on either side, the two overlap.
    [before, after]
        .into_iter()
        .find(|part| size_of_rect(*part).x >= physical(least, scale))
        .unwrap_or(work)
}

/// The place to save for a window with this rectangle.
pub fn place_of(rect: RECT, is_vertical: bool, scale: f32) -> LyricsPlace {
    let size = size_of_rect(rect);
    LyricsPlace {
        x: (rect.left + rect.right) as f32 / 2.,
        y: (rect.top + rect.bottom) as f32 / 2.,
        length: if is_vertical { size.y } else { size.x } as f32 / scale,
    }
}

/// The window after `edges` were dragged by `way` from its rectangle at `start`,
/// and the font size that fits it. Across the lines, the window only changes in
/// steps of whole font sizes.
pub fn pulled(
    edges: Edges,
    (start, way): (RECT, POINT),
    has_second: bool,
    is_vertical: bool,
    work: RECT,
    scale: f32,
) -> (RECT, u8) {
    let turned = |along: i32, across: i32| {
        let (x, y) = if is_vertical {
            (across, along)
        } else {
            (along, across)
        };
        POINT { x, y }
    };
    let across = |size: u8| physical(thickness(size, has_second), scale);
    let area = size_of_rect(work);
    let shortest = physical(shortest(is_vertical), scale);
    let longest = if is_vertical { area.y } else { area.x } - physical(12., scale);
    let least = turned(shortest, across(SMALLEST));
    let most = turned(longest, across(LARGEST));
    // Stop at the screen edge on that side, but not below the smallest size.
    let room = POINT {
        x: if edges.left {
            start.right - work.left
        } else {
            work.right - start.left
        },
        y: if edges.top {
            start.bottom - work.top
        } else {
            work.bottom - start.top
        },
    };
    let most = POINT {
        x: most.x.min(room.x).max(least.x),
        y: most.y.min(room.y).max(least.y),
    };
    let mut rect = stretched(edges, start, way, least, most);
    let thick = size_of_rect(rect);
    let thick = if is_vertical { thick.x } else { thick.y } as f32 / scale;
    // Rounding to whole pixels may have lost a fraction of a pixel.
    let size = size_for(thick + 0.5, has_second);
    let thick = across(size);
    match (is_vertical, edges.left, edges.top) {
        (true, true, _) => rect.left = rect.right - thick,
        (true, false, _) => rect.right = rect.left + thick,
        (false, _, true) => rect.top = rect.bottom - thick,
        (false, _, false) => rect.bottom = rect.top + thick,
    }
    (rect, size)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Side {
    #[default]
    Above,
    Below,
    Left,
    Right,
}

/// The window beside the text. It has the strip in its middle and room for a
/// panel on either side of it. The unused parts are cut off.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tools {
    pub window: RECT,
    /// The side of the text that the strip is on.
    pub side: Side,
    pub strip: Bounds<Pixels>,
    /// The work area of the screen, relative to the window.
    work: Bounds<Pixels>,
    text: Bounds<Pixels>,
}

impl Tools {
    /// `length` is the length of the strip.
    pub fn beside(text: RECT, length: f32, is_vertical: bool, work: RECT, scale: f32) -> Self {
        let to_logical = |rect: RECT, from: POINT| {
            let size = size_of_rect(rect);
            let logical = |length: i32| px(length as f32 / scale);
            Bounds::new(
                point(logical(rect.left - from.x), logical(rect.top - from.y)),
                gpui::size(logical(size.x), logical(size.y)),
            )
        };
        let zero = POINT::default();
        let (from_text, from_work) = (to_logical(text, zero), to_logical(work, zero));
        let side = if is_vertical {
            // Towards the middle of the screen, where there is more room.
            if from_text.center().x > from_work.center().x {
                Side::Left
            } else {
                Side::Right
            }
        } else if from_text.top() - px(GAP + STRIP) < from_work.top() + px(MARGIN) {
            Side::Below
        } else {
            Side::Above
        };
        let wanted = if is_vertical {
            size(px(STRIP), px(length))
        } else {
            size(px(length), px(STRIP))
        };
        let strip = beside(from_text, wanted, px(GAP), side);
        let strip = within(strip, from_work, px(MARGIN));
        let around = if is_vertical {
            size(px(ROOM.width + 2. * GAP), px(GAP + 2. * STRIP))
        } else {
            size(px(ROOM.width / 2.), px(ROOM.height + 2. * GAP))
        };
        let window = Bounds::new(
            strip.origin - point(around.width, around.height),
            strip.size + size(around.width * 2., around.height * 2.),
        );
        let at = window.origin.map(|at| physical(at.as_f32(), scale));
        let size = window
            .size
            .map(|length| (length.as_f32() * scale).ceil() as i32);
        let window = RECT {
            left: at.x,
            top: at.y,
            right: at.x + size.width,
            bottom: at.y + size.height,
        };
        let origin = POINT { x: at.x, y: at.y };
        let moved = point(px(at.x as f32 / scale), px(at.y as f32 / scale));
        Self {
            window,
            side,
            strip: Bounds::new(strip.origin - moved, strip.size),
            work: to_logical(work, origin),
            text: to_logical(text, origin),
        }
    }

    /// Bounds for something that is shown in place of the strip.
    pub fn instead(&self, size: Size<Pixels>) -> Bounds<Pixels> {
        within(
            beside(self.text, size, px(GAP), self.side),
            self.work,
            px(MARGIN),
        )
    }

    /// Bounds for the panel or tooltip of a button on the strip: on the side
    /// away from the text, or on the other side if it does not fit there.
    pub fn beyond(&self, button: Bounds<Pixels>, size: Size<Pixels>, gap: f32) -> Bounds<Pixels> {
        let along = |side| {
            let mut bounds = beside(self.strip, size, px(gap), side);
            if matches!(side, Side::Above | Side::Below) {
                bounds.origin.x = button.center().x - size.width / 2.;
            } else {
                bounds.origin.y = button.center().y - size.height / 2.;
            }
            bounds
        };
        let away = along(self.side);
        let free = self.work.dilate(px(-MARGIN));
        let fits = match self.side {
            Side::Above => away.top() >= free.top(),
            Side::Below => away.bottom() <= free.bottom(),
            Side::Left => away.left() >= free.left(),
            Side::Right => away.right() <= free.right(),
        };
        let bounds = if fits {
            away
        } else {
            along(match self.side {
                Side::Above => Side::Below,
                Side::Below => Side::Above,
                Side::Left => Side::Right,
                Side::Right => Side::Left,
            })
        };
        within(bounds, self.work, px(MARGIN))
    }

    /// Converts bounds in the window to physical pixels, rounded outwards.
    pub fn part(&self, bounds: Bounds<Pixels>, scale: f32) -> RECT {
        let low = |at: Pixels| (at.as_f32() * scale).floor() as i32;
        let high = |at: Pixels| (at.as_f32() * scale).ceil() as i32;
        RECT {
            left: low(bounds.left()),
            top: low(bounds.top()),
            right: high(bounds.right()),
            bottom: high(bounds.bottom()),
        }
    }
}

fn beside(of: Bounds<Pixels>, size: Size<Pixels>, gap: Pixels, side: Side) -> Bounds<Pixels> {
    let middle: Point<Pixels> = of.center() - point(size.width / 2., size.height / 2.);
    let origin = match side {
        Side::Above => point(middle.x, of.top() - gap - size.height),
        Side::Below => point(middle.x, of.bottom() + gap),
        Side::Left => point(of.left() - gap - size.width, middle.y),
        Side::Right => point(of.right() + gap, middle.y),
    };
    Bounds::new(origin, size)
}

fn within(bounds: Bounds<Pixels>, work: Bounds<Pixels>, margin: Pixels) -> Bounds<Pixels> {
    let free = work.dilate(-margin);
    let size = bounds.size;
    let origin = point(
        bounds
            .left()
            .min(free.right() - size.width)
            .max(free.left()),
        bounds
            .top()
            .min(free.bottom() - size.height)
            .max(free.top()),
    );
    Bounds::new(origin, size)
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

    #[test]
    fn it_is_where_it_was_left_unless_that_screen_is_gone() {
        let place = |x, y, length| LyricsPlace { x, y, length };
        let there = place(1000., 500., 600.);
        for is_vertical in [false, true] {
            let rect = text(Some(&there), None, 110., is_vertical, WORK, 1.);
            assert_eq!(place_of(rect, is_vertical, 1.), there);
        }
        let gone = place(5000., -900., 3000.);
        let rect = text(Some(&gone), None, 110., false, WORK, 1.);
        assert!(rect.left >= WORK.left && rect.right <= WORK.right);
        assert!(rect.top >= WORK.top && rect.bottom <= WORK.bottom);
    }

    #[test]
    fn what_opens_from_the_strip_is_on_the_screen_and_in_the_window() {
        let (side, panel) = (size(px(32.), px(40.)), size(px(340.), px(170.)));
        // Short text in either top corner, with just enough room for the strip
        // above it.
        for left in [0, 2220] {
            let text = RECT {
                left,
                top: 60,
                right: left + 340,
                bottom: 170,
            };
            let tools = Tools::beside(text, 336., false, WORK, 1.);
            let last = tools.strip.bottom_right() - point(side.width, side.height);
            for button in [tools.strip.origin, last] {
                let bounds = tools.beyond(Bounds::new(button, side), panel, 8.);
                let RECT {
                    left,
                    top,
                    right,
                    bottom,
                } = tools.part(bounds, 1.);
                let window = tools.window;
                let whole = size_of_rect(window);
                assert!(left >= 0 && top >= 0 && right <= whole.x && bottom <= whole.y);
                assert!(window.left + left >= WORK.left && window.top + top >= WORK.top);
                assert!(window.left + right <= WORK.right);
                assert!(window.top + bottom <= WORK.bottom);
            }
        }
    }
}
