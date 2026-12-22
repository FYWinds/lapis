//! How large the windows of the lyrics are and where they go. The desktop is
//! measured in physical pixels, everything inside a window in logical ones.

use gpui::{Bounds, Pixels, Point, Size, point, px, size};
use lapis_store::settings::{LyricDirection, LyricsPlace};
use windows::Win32::Foundation::{POINT, RECT};

use crate::desktop::window::{Edges, kept_within, size_of_rect, stretched};

pub const SMALLEST: u8 = 20;
pub const LARGEST: u8 = 72;
/// Around the text, across the lines and along them.
pub const PAD: f32 = 16.;
pub const INSET: f32 = 24.;
/// Between the text and the strip, and the strip and what opens from it.
const GAP: f32 = 8.;
/// From what is beside the text to the edges of the screen.
const MARGIN: f32 = 6.;
/// How large what opens from the strip may be.
const ROOM: Size<f32> = Size {
    width: 356.,
    height: 196.,
};
/// The strip's shadow reaches so far.
pub const SHADOW: f32 = 8.;
pub const STRIP: f32 = 40.;

/// Of the second line.
pub fn second_size(size: f32) -> f32 {
    (size * 0.56).max(14.)
}

pub const FIRST_HEIGHT: f32 = 1.36;
pub const SECOND_HEIGHT: f32 = 1.4;

/// Between the two lines.
pub fn between(size: f32) -> f32 {
    size * 0.12
}

/// How far the window reaches across the lines.
pub fn thickness(size: u8, has_second: bool) -> f32 {
    let size = f32::from(size);
    let second = if has_second {
        second_size(size) * SECOND_HEIGHT + between(size)
    } else {
        0.
    };
    (2. * PAD + size * FIRST_HEIGHT + second).round()
}

/// The largest text that a window of this thickness holds.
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

pub fn physical(length: f32, scale: f32) -> i32 {
    (length * scale).round() as i32
}

/// The window with the text. `place` is its middle, in physical pixels, and
/// its length along the lines, if anybody has moved it. Until then it stays
/// clear of `mini`, the mini player.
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

fn overlap(one: RECT, other: RECT) -> bool {
    one.left < other.right
        && other.left < one.right
        && one.top < other.bottom
        && other.top < one.bottom
}

/// What is left of the screen for text that nobody has moved yet: that beside
/// the mini player, if it is in the way.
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
    // Where there is no room on either side it lies over the text.
    [before, after]
        .into_iter()
        .find(|part| size_of_rect(*part).x >= physical(least, scale))
        .unwrap_or(work)
}

/// The place to remember for a window that is there.
pub fn place_of(rect: RECT, is_vertical: bool, scale: f32) -> LyricsPlace {
    let size = size_of_rect(rect);
    LyricsPlace {
        x: (rect.left + rect.right) as f32 / 2.,
        y: (rect.top + rect.bottom) as f32 / 2.,
        length: if is_vertical { size.y } else { size.x } as f32 / scale,
    }
}

/// The window after its `edges` were pulled so far from where it was at
/// `start`, and the size of the text that fits it then. Between two sizes the
/// window does not follow.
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
    // As far as the screen goes on that side, unless it was beyond already.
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
    // Whole pixels may have taken a part of one away.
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

/// The window beside the text. It has room for the strip in its middle and for
/// what opens from that on either side; what is not used is cut away.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tools {
    pub window: RECT,
    /// Of the text that these are on.
    pub side: Side,
    pub strip: Bounds<Pixels>,
    /// The part of the screen that is free, seen from the window.
    work: Bounds<Pixels>,
    text: Bounds<Pixels>,
}

impl Tools {
    /// `length` is that of the strip.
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

    /// Something in the place of the strip.
    pub fn instead(&self, size: Size<Pixels>) -> Bounds<Pixels> {
        within(
            beside(self.text, size, px(GAP), self.side),
            self.work,
            px(MARGIN),
        )
    }

    /// Something that belongs to a button of the strip: on the side away from
    /// the text, or on the other one if it is too large for that.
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

    /// A part of the window in physical pixels.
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
    fn the_thickness_of_the_window_gives_the_size_back() {
        for has_second in [false, true] {
            for size in SMALLEST..=LARGEST {
                assert_eq!(size_for(thickness(size, has_second), has_second), size);
            }
        }
        assert_eq!(size_for(0., true), SMALLEST);
        assert_eq!(size_for(900., true), LARGEST);
        // As in the design.
        assert_eq!(thickness(34, true), 109.);
    }

    #[test]
    fn it_begins_low_in_the_middle_or_upright_at_the_right() {
        let rect = text(None, None, 110., false, WORK, 1.5);
        assert_eq!((rect.left, rect.right), (695, 1865));
        assert_eq!((rect.top, rect.bottom), (1182, 1347));
        let rect = text(None, None, 110., true, WORK, 1.);
        assert_eq!((rect.right, rect.right - rect.left), (2532, 110));
        assert_eq!((rect.top, rect.bottom), (396, 996));
    }

    #[test]
    fn it_begins_beside_the_mini_player() {
        let mini = |left, top, width, height| {
            Some(RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            })
        };
        // At the upper right, where that opens: upright text goes to its left.
        let rect = text(None, mini(2160, 28, 372, 56), 110., true, WORK, 1.);
        assert_eq!((rect.right, rect.top), (2132, 396));
        let rect = text(None, mini(2160, 28, 372, 56), 110., false, WORK, 1.);
        assert_eq!((rect.left, rect.right), (890, 1670));
        // Low and near the middle, lines are shorter as well.
        let rect = text(None, mini(1500, 1000, 320, 380), 110., false, WORK, 1.);
        assert_eq!((rect.left, rect.right), (360, 1140));
        let rect = text(None, mini(1300, 1000, 320, 380), 110., false, WORK, 2.);
        assert_eq!((rect.left, rect.right), (24, 1276));
        // Before the middle, and with no room but behind it.
        let rect = text(None, mini(1000, 1000, 320, 380), 110., false, WORK, 1.);
        assert_eq!((rect.left, rect.right), (110, 890));
        let rect = text(None, mini(300, 1000, 1200, 380), 110., false, WORK, 1.);
        assert_eq!((rect.left, rect.right), (1640, 2420));
        // Out of the way, on another screen, or moved by hand before.
        for mini in [mini(28, 300, 320, 380), mini(2700, 28, 372, 56)] {
            let rect = text(None, mini, 110., true, WORK, 1.);
            assert_eq!(rect.right, 2532);
        }
        let place = LyricsPlace {
            x: 2400.,
            y: 600.,
            length: 600.,
        };
        let rect = text(Some(&place), mini(2160, 28, 372, 900), 110., true, WORK, 1.);
        assert_eq!(place_of(rect, true, 1.), place);
    }

    #[test]
    fn a_place_is_kept_while_the_text_grows() {
        let place = LyricsPlace {
            x: 1000.,
            y: 500.,
            length: 600.,
        };
        for thick in [80., 110., 200.] {
            let rect = text(Some(&place), None, thick, false, WORK, 1.);
            assert_eq!(place_of(rect, false, 1.), place);
        }
        // From a larger screen that is gone.
        let place = LyricsPlace {
            x: 5000.,
            y: -900.,
            length: 3000.,
        };
        let rect = text(Some(&place), None, 110., false, WORK, 1.);
        assert_eq!((rect.left, rect.right, rect.top), (24, 2560, 0));
    }

    #[test]
    fn pulling_across_the_lines_goes_from_size_to_size() {
        let scale = 1.25;
        let start = text(None, None, thickness(34, true), false, WORK, scale);
        let pull = |edges, x, y| pulled(edges, (start, POINT { x, y }), true, false, WORK, scale);
        let bottom = Edges {
            bottom: true,
            ..Edges::default()
        };
        assert_eq!(pull(bottom, 0, 0), (start, 34));
        let (rect, size) = pull(bottom, 0, 30);
        assert_eq!((rect.top, size), (start.top, 44));
        assert_eq!(size_of_rect(rect).y, physical(thickness(44, true), scale));
        let corner = Edges {
            left: true,
            top: true,
            ..Edges::default()
        };
        let (rect, size) = pull(corner, 5000, 5000);
        assert_eq!((rect.right, rect.bottom), (start.right, start.bottom));
        assert_eq!((size, size_of_rect(rect).x), (SMALLEST, 400));
        // Out to where the screen ends and no further.
        let (rect, _) = pull(corner, -5000, 0);
        assert_eq!((rect.left, rect.right), (0, start.right));
        let (rect, size) = pull(bottom, 0, 5000);
        assert!(rect.bottom <= WORK.bottom && size > 34, "{size}");
    }

    fn tools(text: RECT, is_vertical: bool) -> Tools {
        Tools::beside(text, 336., is_vertical, WORK, 1.)
    }

    fn on_desktop(tools: &Tools, bounds: Bounds<Pixels>) -> RECT {
        let part = tools.part(bounds, 1.);
        let (x, y) = (tools.window.left, tools.window.top);
        RECT {
            left: part.left + x,
            top: part.top + y,
            right: part.right + x,
            bottom: part.bottom + y,
        }
    }

    #[test]
    fn the_strip_goes_where_there_is_room() {
        let low = RECT {
            left: 1000,
            top: 1200,
            right: 1780,
            bottom: 1310,
        };
        let above = tools(low, false);
        assert_eq!(above.side, Side::Above);
        let strip = on_desktop(&above, above.strip);
        assert_eq!((strip.left, strip.top, strip.bottom), (1222, 1152, 1192));

        let high = RECT {
            top: 20,
            bottom: 130,
            ..low
        };
        let below = tools(high, false);
        assert_eq!(below.side, Side::Below);
        assert_eq!(on_desktop(&below, below.strip).top, 138);

        let right = RECT {
            left: 2422,
            top: 396,
            right: 2532,
            bottom: 996,
        };
        let upright = tools(right, true);
        assert_eq!(upright.side, Side::Left);
        assert_eq!(on_desktop(&upright, upright.strip).right, 2414);
    }

    #[test]
    fn what_opens_from_the_strip_stays_on_the_screen_and_in_the_window() {
        let panel = size(px(340.), px(170.));
        for (left, top) in [(0, 0), (1780, 60), (1780, 1282), (900, 700)] {
            let text = RECT {
                left,
                top,
                right: left + 780,
                bottom: top + 110,
            };
            let tools = tools(text, false);
            let (first, last) = (tools.strip.origin, tools.strip.bottom_right());
            for corner in [first, last - point(px(32.), px(40.))] {
                let button = Bounds::new(corner, size(px(32.), px(40.)));
                let bounds = tools.beyond(button, panel, 8.);
                let on_desktop = on_desktop(&tools, bounds);
                assert_eq!(kept_within(on_desktop, WORK), on_desktop);
                let whole = size_of_rect(tools.window);
                let whole = size(px(whole.x as f32), px(whole.y as f32));
                let window = Bounds::new(Point::default(), whole);
                assert_eq!(bounds.intersect(&window), bounds, "{text:?}");
                assert!(!bounds.intersects(&tools.strip));
            }
        }
    }
}
