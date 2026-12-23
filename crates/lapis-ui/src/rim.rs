//! The playback progress as light along the rim of the player bar: from its
//! left corner along the top edge and around the right corner. Pointing at the
//! rim shows a handle; clicking it or dragging along it seeks.

use std::f32::consts::{FRAC_PI_2, PI};
use std::panic::Location;
use std::rc::Rc;

use gpui::{
    App, Bounds, Element, ElementId, EntityId, GlobalElementId, Hitbox, HitboxBehavior,
    InspectorElementId, IntoElement, LayoutId, LightTrail, Pixels, Point, Position, RenderOnce,
    Style, Window, point, px, size,
};
use gpui_base::{spring, transition};

use crate::scrub::{Course, Grip, Naming, Scrub, SeekHandler, TimeTip};
use crate::seek_bar::Progress;
use crate::theme::mix;
use crate::{ActiveTheme, motion};

/// Width of the line, and radius of its head, while the pointer is elsewhere.
const WIDTH: f32 = 2.;
const HEAD: f32 = 2.2;
/// How much is added to each while the pointer is at the line.
const WIDER: f32 = 1.25;
const HANDLE: f32 = 3.1;
/// Distance from the line within which the pointer can grab it.
const REACH: f32 = 9.;
/// How active the light is with the pointer at it, and while it is dragged.
const NEAR: f32 = 1.;
const HELD: f32 = 1.7;

/// The line along the rim of a bar placed at the origin, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    left: f32,
    top: f32,
    right: f32,
    radius: f32,
}

impl Line {
    fn new(width: f32, corner: f32) -> Self {
        let inset = LightTrail::inset(px(WIDTH)).as_f32();
        Self {
            left: inset,
            top: inset,
            right: width - inset,
            radius: corner - inset,
        }
    }

    fn quarter(self) -> f32 {
        PI * self.radius / 2.
    }

    fn straight(self) -> f32 {
        self.right - self.left - 2. * self.radius
    }

    fn length(self) -> f32 {
        2. * self.quarter() + self.straight()
    }

    /// The point at a distance of `along` from the start of the line.
    fn at(self, along: f32) -> (f32, f32) {
        let (r, quarter) = (self.radius, self.quarter());
        let around = |x: f32, angle: f32| (x + r * angle.cos(), self.top + r + r * angle.sin());
        if along < quarter {
            around(self.left + r, PI + along / r)
        } else if along < quarter + self.straight() {
            (self.left + r + along - quarter, self.top)
        } else {
            let rest = along - quarter - self.straight();
            around(self.right - r, -FRAC_PI_2 + rest / r)
        }
    }

    /// Distance from the start of the line to its point nearest to `x`, `y`.
    fn project(self, x: f32, y: f32) -> f32 {
        let (r, quarter) = (self.radius, self.quarter());
        let low = y - self.top - r;
        if x < self.left + r {
            if low >= 0. {
                return 0.;
            }
            let angle = low.atan2(x - self.left - r) + PI;
            (angle * r).clamp(0., quarter)
        } else if x > self.right - r {
            if low >= 0. {
                return self.length();
            }
            let angle = low.atan2(x - self.right + r) + FRAC_PI_2;
            quarter + self.straight() + (angle * r).clamp(0., quarter)
        } else {
            quarter + x - self.left - r
        }
    }

    /// Whether the pointer is close enough to grab the line.
    fn is_near(self, x: f32, y: f32) -> bool {
        let (px, py) = self.at(self.project(x, y));
        (x - px).hypot(y - py) <= REACH
    }
}

/// Pointer input for the light. Mount it in the `relative` player bar: it covers
/// the bar, but only reacts at the rim. [`Self::light`] goes into the bar's
/// glass.
#[derive(IntoElement)]
pub struct ProgressRim {
    id: ElementId,
    progress: Progress,
    grip: Grip,
    corner: Pixels,
    naming: Option<Naming>,
    on_seek: SeekHandler,
}

impl ProgressRim {
    /// `on_seek` is called once, when the user releases the handle.
    pub fn new(
        id: impl Into<ElementId>,
        progress: Progress,
        grip: Grip,
        corner: Pixels,
        on_seek: impl Fn(f32, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            progress,
            grip,
            corner,
            naming: None,
            on_seek: Rc::new(on_seek),
        }
    }

    pub fn naming(mut self, naming: Option<Naming>) -> Self {
        self.naming = naming;
        self
    }

    /// Returns the light for this frame. It is stronger under the pointer, more
    /// so while it is dragged, and dimmer while playback is paused.
    pub fn light(
        &self,
        is_playing: bool,
        opacity: f32,
        window: &mut Window,
        cx: &mut App,
    ) -> LightTrail {
        let (near, dragged) = (self.grip.near.get(), self.grip.dragged.get());
        let awake = match (near, dragged) {
            (_, Some(_)) => HELD,
            (Some(_), None) => NEAR,
            (None, None) => 0.,
        };
        let awake = spring(
            (self.id.clone(), "awake"),
            awake,
            motion::snappy(),
            window,
            cx,
        )
        .max(0.);
        let sounds = transition(
            (self.id.clone(), "sounds"),
            f32::from(is_playing),
            motion::enter(),
            window,
            cx,
        );
        let bright = motion::mix(0.4, 1., sounds.max(awake.min(1.)));
        let theme = cx.theme();
        let look = &theme.glass.trail;
        let white = |amount| mix(theme.accent, gpui::white(), amount);
        LightTrail {
            at: dragged.unwrap_or(self.progress.fraction()),
            rate: match dragged {
                Some(_) => 0.,
                None => self.progress.rate(),
            },
            color: white(look.white),
            tip: white(look.tip),
            fade: px(40.),
            groove: look.groove,
            opacity: opacity * motion::mix(0.7, 1., bright),
            width: px(WIDTH + WIDER * awake),
            head: px(HEAD + HANDLE * awake),
            halo: px(2.3 + 0.4 * awake),
            halo_opacity: look.halo * bright * (1. + 0.8 * awake),
            reach: size(px(84. * (1. + 0.2 * awake)), px(42.)),
            glow: (look.glow * bright * (1. + 0.4 * awake)).min(1.),
            lift: look.lift,
            ceiling: look.ceiling,
            shade: look.shade,
            mark: near.filter(|_| dragged.is_none()),
        }
    }
}

impl RenderOnce for ProgressRim {
    fn render(self, window: &mut Window, _cx: &mut App) -> impl IntoElement {
        RimElement {
            id: self.id,
            progress: self.progress,
            grip: self.grip,
            naming: self.naming,
            corner: self.corner.as_f32(),
            view: window.current_view(),
            on_seek: self.on_seek,
        }
    }
}

struct RimElement {
    id: ElementId,
    progress: Progress,
    grip: Grip,
    naming: Option<Naming>,
    corner: f32,
    view: EntityId,
    on_seek: SeekHandler,
}

/// Maps pointer positions to the line of a bar.
#[derive(Clone, Copy)]
struct Rim {
    line: Line,
    origin: Point<Pixels>,
}

impl Rim {
    fn local(&self, position: Point<Pixels>) -> (f32, f32) {
        let local = position - self.origin;
        (local.x.as_f32(), local.y.as_f32())
    }
}

impl Course for Rim {
    const LIT: bool = true;

    fn fraction(&self, position: Point<Pixels>) -> f32 {
        let (x, y) = self.local(position);
        self.line.project(x, y) / self.line.length()
    }

    fn is_near(&self, position: Point<Pixels>) -> bool {
        let (x, y) = self.local(position);
        self.line.is_near(x, y)
    }

    fn point(&self, fraction: f32) -> Point<Pixels> {
        let (x, y) = self.line.at(fraction * self.line.length());
        self.origin + point(px(x), px(y - 4.))
    }
}

impl Element for RimElement {
    type RequestLayoutState = ();
    type PrepaintState = Vec<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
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
            position: Position::Absolute,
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
        _cx: &mut App,
    ) -> Vec<Hitbox> {
        // Half of the reach lies over the page. Elements there must not react
        // to the pointer, but scrolling still has to work.
        let reach = px(REACH);
        let corner = px(self.corner);
        let top = Bounds::new(
            bounds.origin - point(px(0.), reach),
            size(bounds.size.width, reach * 2.),
        );
        let side =
            |x: Pixels| Bounds::new(point(x - reach, bounds.top()), size(reach * 2., corner));
        [top, side(bounds.left()), side(bounds.right())]
            .map(|area| window.insert_hitbox(area, HitboxBehavior::BlockMouseExceptScroll))
            .into()
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut (),
        areas: &mut Vec<Hitbox>,
        window: &mut Window,
        _cx: &mut App,
    ) {
        let rim = Rim {
            line: Line::new(bounds.size.width.as_f32(), self.corner),
            origin: bounds.origin,
        };
        let scrub = Scrub {
            grip: self.grip.clone(),
            view: self.view,
            tip: Some(TimeTip {
                id: self.id.clone(),
                length: self.progress.length,
                naming: self.naming.clone(),
            }),
            focus: None,
            on_seek: self.on_seek.clone(),
        };
        scrub.listen(rim, areas.drain(..).collect(), window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_point_of_the_line_projects_onto_itself() {
        let line = Line::new(1164., 20.);
        let (corner, whole) = (line.quarter() / 2., line.length());
        for along in [0., corner, whole / 2., whole - corner, whole] {
            let (x, y) = line.at(along);
            assert!((line.project(x, y) - along).abs() < 0.05, "{along}");
        }
    }
}
