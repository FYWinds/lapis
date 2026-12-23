//! Where something that opens goes.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Size, canvas, point, prelude::*, px};

/// Distance everything keeps from the edges of the window.
pub(crate) const WINDOW_MARGIN: f32 = 8.;
/// Between a panel and what it stands clear of.
const GAP: f32 = 8.;
/// Between a menu and its submenu.
const SUBMENU_GAP: f32 = 4.;
/// A panel is not made lower than this to stay clear of its trigger.
const LEAST_HEIGHT: f32 = 160.;

/// A part of the window that what opens from inside it stays clear of, such
/// as the player bar: panels opened from its buttons float over the whole bar
/// and not over the button. Put [`Self::measure`] into that part, and hand
/// the region to the menus and popovers in it.
#[derive(Clone, Default)]
pub struct FloatRegion(Rc<Cell<Bounds<Pixels>>>);

impl FloatRegion {
    pub fn new() -> Self {
        Self::default()
    }

    /// Where it was drawn last, in the window.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    /// An invisible child that fills its `relative` parent and remembers where
    /// that is.
    pub fn measure(&self) -> impl IntoElement + use<> {
        let bounds = self.0.clone();
        canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
            .absolute()
            .inset_0()
            .size_full()
    }
}

/// For a window that shows only a part of itself, with nothing behind that
/// but what other programs show: where in it something may open, and where
/// something has. Glass needs something to be made of, so what opens there is
/// solid.
#[derive(Clone, Default)]
pub struct FloatRoom(Rc<RefCell<RoomState>>);

#[derive(Default)]
struct RoomState {
    area: Bounds<Pixels>,
    taken: Vec<Bounds<Pixels>>,
}

impl FloatRoom {
    pub fn new() -> Self {
        Self::default()
    }

    /// Call before the layer is rendered.
    pub fn set_area(&self, area: Bounds<Pixels>) {
        self.0.borrow_mut().area = area;
    }

    /// Known when everything has been laid out.
    pub fn taken(&self) -> Vec<Bounds<Pixels>> {
        self.0.borrow().taken.clone()
    }

    /// Begins to collect what is taken anew.
    pub(super) fn clear(&self) {
        self.0.borrow_mut().taken.clear();
    }

    pub(super) fn take(&self, bounds: Bounds<Pixels>) {
        self.0.borrow_mut().taken.push(bounds);
    }

    pub(super) fn area(&self) -> Bounds<Pixels> {
        self.0.borrow().area
    }
}

/// On which side of its trigger something opens, if there is room.
#[derive(Clone, Default)]
pub(crate) struct Side {
    pub above: bool,
    pub clear: Option<FloatRegion>,
}

/// Where a floating panel belongs.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Anchoring {
    /// Its corner at the pointer, for a context menu.
    Pointer(Point<Pixels>),
    /// Centred on `trigger`, clear of `clear`.
    Trigger {
        trigger: Bounds<Pixels>,
        clear: Bounds<Pixels>,
        above: bool,
    },
    /// Next to a menu, level with the item that the submenu is of: as wide as
    /// the menu and as high as the item.
    Beside(Bounds<Pixels>),
}

impl Anchoring {
    /// Beside `trigger`, on this side of it.
    pub fn beside(trigger: Bounds<Pixels>, side: &Side) -> Self {
        Self::Trigger {
            trigger,
            clear: side.clear.as_ref().map_or(trigger, FloatRegion::bounds),
            above: side.above,
        }
    }

    /// How high a panel can be here without covering what it was opened from.
    pub(super) fn most_height(self, area: Bounds<Pixels>) -> Pixels {
        let whole = area.size.height - px(WINDOW_MARGIN * 2.);
        let Self::Trigger { clear, .. } = self else {
            return whole;
        };
        let beyond = px(GAP + WINDOW_MARGIN);
        let over = clear.top() - area.top() - beyond;
        let under = area.bottom() - clear.bottom() - beyond;
        over.max(under).max(px(LEAST_HEIGHT)).min(whole)
    }

    /// The same, seen from another point.
    pub(super) fn moved(self, by: Point<Pixels>) -> Self {
        let moved = |bounds: Bounds<Pixels>| Bounds::new(bounds.origin + by, bounds.size);
        match self {
            Self::Pointer(at) => Self::Pointer(at + by),
            Self::Trigger {
                trigger,
                clear,
                above,
            } => Self::Trigger {
                trigger: moved(trigger),
                clear: moved(clear),
                above,
            },
            Self::Beside(item) => Self::Beside(moved(item)),
        }
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct Placed {
    pub origin: Point<Pixels>,
    /// The point that stays where it is while the panel grows, from its origin.
    pub seed: Point<Pixels>,
}

pub(super) fn place(
    anchoring: Anchoring,
    panel: Size<Pixels>,
    radius: Pixels,
    window: Size<Pixels>,
) -> Placed {
    let margin = px(WINDOW_MARGIN);
    // The start wins where the panel is larger than the window.
    let within =
        |value: Pixels, length: Pixels, room: Pixels| value.min(room - length - margin).max(margin);
    match anchoring {
        Anchoring::Pointer(at) => {
            let fits = at.x + panel.width <= window.width - margin;
            let x = if fits {
                at.x
            } else {
                (at.x - panel.width).max(margin)
            };
            let up = at.y + panel.height > window.height - margin;
            let y = if up {
                (at.y - panel.height).max(margin)
            } else {
                at.y
            };
            let origin = point(x, y);
            Placed {
                origin,
                seed: point(at.x - x, (at.y - y).clamp(px(0.), panel.height)),
            }
        }
        Anchoring::Trigger {
            trigger,
            clear,
            above,
        } => {
            let middle = trigger.center().x;
            let x = within(middle - panel.width / 2., panel.width, window.width);
            let over = clear.top() - px(GAP) - panel.height;
            let under = clear.bottom() + px(GAP);
            let fits_under = under + panel.height <= window.height - margin;
            let above = if above {
                over >= margin || !fits_under
            } else {
                !fits_under
            };
            let y = if above { over.max(margin) } else { under };
            Placed {
                origin: point(x, y),
                seed: point(
                    (middle - x).min(panel.width - radius).max(radius),
                    if above { panel.height } else { px(0.) },
                ),
            }
        }
        Anchoring::Beside(item) => {
            let right = item.right() + px(SUBMENU_GAP);
            let left = item.left() - px(SUBMENU_GAP) - panel.width;
            let fits = right + panel.width <= window.width - margin
                || left < margin && window.width - item.right() >= item.left();
            let x = within(if fits { right } else { left }, panel.width, window.width);
            let y = within(item.top() - px(5.), panel.height, window.height);
            Placed {
                origin: point(x, y),
                seed: point(if fits { px(0.) } else { panel.width }, px(20.)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn what_opens_is_inside_the_window_and_not_on_what_opened_it() {
        let window = rect(0., 0., 1000., 700.);
        let inside = rect(8., 8., 984., 684.);
        // As high as it is told to be at most, and lower.
        let check = |anchoring: Anchoring, clear: Option<Bounds<Pixels>>| {
            for height in [px(100.), anchoring.most_height(window)] {
                let panel = size(px(200.), height);
                let origin = place(anchoring, panel, px(12.), window.size).origin;
                let placed = Bounds::new(origin, panel);
                assert_eq!(placed.intersect(&inside), placed, "{anchoring:?}");
                let is_clear = clear.is_none_or(|clear| !placed.intersects(&clear));
                assert!(is_clear, "{anchoring:?}: {placed:?}");
            }
        };
        for x in [10., 480., 950.] {
            for y in [10., 330., 650.] {
                let trigger = rect(x, y, 32., 32.);
                check(Anchoring::Pointer(trigger.center()), None);
                check(Anchoring::Beside(trigger), Some(trigger));
                // The button alone, and the bar it is in.
                for clear in [trigger, rect(8., y, 984., 32.)] {
                    for above in [false, true] {
                        let anchoring = Anchoring::Trigger {
                            trigger,
                            clear,
                            above,
                        };
                        check(anchoring, Some(clear));
                    }
                }
            }
        }
    }
}
