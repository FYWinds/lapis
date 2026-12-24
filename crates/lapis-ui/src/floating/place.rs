//! Placement of floating elements.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gpui::{Bounds, Pixels, Point, Size, canvas, point, prelude::*, px};

/// Minimum distance between a float and the edges of the window.
pub(crate) const WINDOW_MARGIN: f32 = 8.;
/// Gap between a panel and the area it must not cover.
const GAP: f32 = 8.;
/// Gap between a menu and its submenu.
const SUBMENU_GAP: f32 = 4.;
/// The height of a panel is not reduced below this to keep its trigger visible.
const LEAST_HEIGHT: f32 = 160.;

/// A part of the window that floats opened from inside it must not cover, such
/// as the player bar: panels opened from its buttons appear above the whole
/// bar, not just above the button. Add [`Self::measure`] to that part, and pass
/// the region to its menus and popovers.
#[derive(Clone, Default)]
pub struct FloatRegion(Rc<Cell<Bounds<Pixels>>>);

impl FloatRegion {
    pub fn new() -> Self {
        Self::default()
    }

    /// Its bounds in the window when it was last drawn.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.0.get()
    }

    /// An invisible child that fills its `relative` parent and records its
    /// bounds.
    pub fn measure(&self) -> impl IntoElement + use<> {
        let bounds = self.0.clone();
        canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {})
            .absolute()
            .inset_0()
            .size_full()
    }
}

/// For a window that is mostly transparent, with only other programs behind it.
/// Holds the area in which floats may open, and the areas they occupy. Glass
/// has no content to blur there, so these floats have a solid background.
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

    /// The areas covered by floats. Only valid after layout.
    pub fn taken(&self) -> Vec<Bounds<Pixels>> {
        self.0.borrow().taken.clone()
    }

    /// Resets the covered areas at the start of a frame.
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

/// The preferred side of the trigger, used if there is enough space.
#[derive(Clone, Default)]
pub(crate) struct Side {
    pub above: bool,
    pub clear: Option<FloatRegion>,
}

/// What a floating panel is positioned against.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Anchoring {
    /// A corner at the pointer, for a context menu.
    Pointer(Point<Pixels>),
    /// Centered on `trigger`, without covering `clear`.
    Trigger {
        trigger: Bounds<Pixels>,
        clear: Bounds<Pixels>,
        above: bool,
    },
    /// Next to a menu and level with the submenu's item. The bounds have the
    /// width of the menu and the height of the item.
    Beside(Bounds<Pixels>),
}

impl Anchoring {
    /// Above or below `trigger`, as given by `side`.
    pub fn beside(trigger: Bounds<Pixels>, side: &Side) -> Self {
        Self::Trigger {
            trigger,
            clear: side.clear.as_ref().map_or(trigger, FloatRegion::bounds),
            above: side.above,
        }
    }

    /// Maximum height of a panel that does not cover its trigger.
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

    /// The same anchoring, shifted by `by`.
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
    /// The fixed point of the panel's scale animation, relative to `origin`.
    pub seed: Point<Pixels>,
}

pub(super) fn place(
    anchoring: Anchoring,
    panel: Size<Pixels>,
    radius: Pixels,
    window: Size<Pixels>,
) -> Placed {
    let margin = px(WINDOW_MARGIN);
    // If the panel is larger than the window, align it with the start.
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
        // The maximum height, and a smaller one.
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
                // Only the button, and the whole bar it is in.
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
