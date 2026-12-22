//! What the pointer does with a line that stands for the time of a track: near
//! it, it is told the time there; it takes hold of it, and seeks once it lets
//! go.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, ElementId, EntityId, FocusHandle, Hitbox, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Window, point,
};

use crate::{floating, format};

pub(crate) type SeekHandler = Rc<dyn Fn(f32, &mut Window, &mut App)>;

/// Where it is dragged to, from 0 to 1, by whatever shows the same progress.
pub(crate) type Dragged = Rc<Cell<Option<f32>>>;

/// What a moment of the track is called, for the tip that says its time.
pub(crate) type Naming = Rc<dyn Fn(Duration) -> Option<SharedString>>;

/// Where a line is, and which part of it is where.
pub(crate) trait Course: Clone + 'static {
    /// The part of it that is closest, from 0 to 1.
    fn fraction(&self, position: Point<Pixels>) -> f32;

    /// Where a tip points at it.
    fn point(&self, fraction: f32) -> Point<Pixels>;

    /// Whether a pointer over one of its areas is close enough.
    fn is_near(&self, _position: Point<Pixels>) -> bool {
        true
    }

    /// Whether it shows where along it the pointer is.
    const LIT: bool = false;
}

/// A level one, from the left end of `bounds` to the right.
#[derive(Clone)]
pub(crate) struct Straight {
    pub bounds: Bounds<Pixels>,
    /// How far below their upper edge tips point.
    pub tip: Pixels,
}

impl Course for Straight {
    fn fraction(&self, position: Point<Pixels>) -> f32 {
        let along = (position.x - self.bounds.left()).as_f32();
        (along / self.bounds.size.width.as_f32().max(1.)).clamp(0., 1.)
    }

    fn point(&self, fraction: f32) -> Point<Pixels> {
        let along = self.bounds.size.width * fraction;
        self.bounds.origin + point(along, self.tip)
    }
}

/// What is going on with a line, kept from one frame to the next.
#[derive(Clone, Default)]
pub(crate) struct Grip {
    /// Where along it the pointer is, while it is at it.
    pub near: Dragged,
    pub dragged: Dragged,
}

impl Grip {
    pub fn is_hot(&self) -> bool {
        self.near.get().is_some() || self.dragged.get().is_some()
    }
}

pub(crate) struct Scrub {
    pub grip: Grip,
    /// Drawn again whenever something changes.
    pub view: EntityId,
    /// Says the time where the pointer is.
    pub tip: Option<TimeTip>,
    /// Goes there with a press, for the keys to go on from it.
    pub focus: Option<FocusHandle>,
    pub on_seek: SeekHandler,
}

#[derive(Clone)]
pub(crate) struct TimeTip {
    pub id: ElementId,
    pub length: Duration,
    pub naming: Option<Naming>,
}

impl TimeTip {
    fn say(&self, fraction: f32, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let time = self.length.mul_f32(fraction);
        let text = match self.naming.as_ref().and_then(|naming| naming(time)) {
            Some(name) => format!("{}  {name}", format::clock(time)),
            None => format::clock(time),
        };
        floating::point_tip(&self.id, at, text.into(), window, cx);
    }
}

impl Scrub {
    /// Follows the pointer until the next frame. It begins in `areas`, and goes
    /// on anywhere. Only while painting.
    pub fn listen<C: Course>(self, course: C, areas: Rc<[Hitbox]>, window: &mut Window) {
        for area in areas.iter() {
            window.set_cursor_style(CursorStyle::PointingHand, area);
        }
        let Self {
            grip: Grip { near, dragged },
            view,
            tip,
            focus,
            on_seek,
        } = self;
        let near_at = {
            let course = course.clone();
            move |position: Point<Pixels>, window: &Window| {
                let is_near = areas.iter().any(|area| area.is_hovered(window));
                (is_near && course.is_near(position)).then(|| course.fraction(position))
            }
        };
        let say = {
            let course = course.clone();
            move |fraction: Option<f32>, window: &mut Window, cx: &mut App| match (&tip, fraction) {
                (Some(tip), Some(fraction)) => {
                    tip.say(fraction, course.point(fraction), window, cx);
                }
                (Some(_), None) => floating::hide_tip(window, cx),
                (None, _) => {}
            }
        };
        {
            let (near, dragged) = (near.clone(), dragged.clone());
            let (near_at, say, course) = (near_at.clone(), say.clone(), course.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let before = (near.get(), dragged.get());
                let is_held = event.pressed_button == Some(MouseButton::Left);
                // Without the button it was let go outside of the window.
                dragged
                    .set((before.1.filter(|_| is_held)).map(|_| course.fraction(event.position)));
                near.set(near_at(event.position, window));
                let now = (near.get(), dragged.get());
                if now == before {
                    return;
                }
                say(now.1.or(now.0), window, cx);
                let is_seen = C::LIT || now.0.is_some() != before.0.is_some();
                if is_seen || now.1 != before.1 {
                    cx.notify(view);
                }
            });
        }
        {
            let (near, dragged) = (near.clone(), dragged.clone());
            let (near_at, say) = (near_at.clone(), say.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                    return;
                }
                let Some(fraction) = near_at(event.position, window) else {
                    return;
                };
                if let Some(focus) = &focus {
                    window.focus(focus, cx);
                }
                near.set(Some(fraction));
                dragged.set(Some(fraction));
                say(Some(fraction), window, cx);
                cx.stop_propagation();
                cx.notify(view);
            });
        }
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                return;
            }
            let Some(fraction) = dragged.take() else {
                return;
            };
            near.set(near_at(event.position, window));
            if near.get().is_none() {
                say(None, window, cx);
            }
            on_seek(fraction, window, cx);
            cx.notify(view);
        });
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, IntoElement, Modifiers, Render, TestAppContext, div, prelude::*, px};

    use super::*;
    use crate::{ChapterLine, Looks, Part, Progress, SeekBar, SeekEdge};

    const LENGTH: Duration = Duration::from_secs(100);

    #[derive(Clone, Copy, Debug)]
    enum Kind {
        Bar,
        Edge,
        Chapters,
    }

    struct Page {
        kind: Kind,
        sought: Rc<RefCell<Vec<f32>>>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let sought = self.sought.clone();
            let progress = Progress {
                length: LENGTH,
                ..Progress::default()
            };
            let bar = || {
                let sought = sought.clone();
                SeekBar::new("bar", progress, move |to, _, _| {
                    sought.borrow_mut().push(to)
                })
            };
            let line = match self.kind {
                Kind::Bar => bar().into_any_element(),
                Kind::Edge => SeekEdge::new(bar(), px(4.)).into_any_element(),
                Kind::Chapters => {
                    let parts = [Part {
                        at: Duration::ZERO,
                        name: "".into(),
                    }];
                    ChapterLine::new(
                        "line",
                        Duration::ZERO,
                        LENGTH,
                        parts.into(),
                        move |to, _, _| {
                            sought.borrow_mut().push(to.as_secs_f32() / 100.);
                        },
                    )
                    .into_any_element()
                }
            };
            div().relative().w(px(200.)).h(px(20.)).child(line)
        }
    }

    #[gpui::test]
    fn it_seeks_where_it_is_let_go_and_not_outside_of_the_window(cx: &mut TestAppContext) {
        cx.update(|cx| crate::init(cx, Looks::default()));
        for kind in [Kind::Bar, Kind::Edge, Kind::Chapters] {
            let sought = Rc::<RefCell<Vec<f32>>>::default();
            let (_, cx) = cx.add_window_view(|_, _| Page {
                kind,
                sought: sought.clone(),
            });
            let (from, to) = (point(px(20.), px(14.)), point(px(100.), px(300.)));
            let (left, none) = (MouseButton::Left, Modifiers::default());
            cx.run_until_parked();
            for leaves in [false, true] {
                cx.simulate_mouse_move(from, None, none);
                cx.simulate_mouse_down(from, left, none);
                cx.run_until_parked();
                cx.simulate_mouse_move(to, left, none);
                cx.run_until_parked();
                if leaves {
                    cx.simulate_mouse_move(to, None, none);
                    cx.run_until_parked();
                }
                cx.simulate_mouse_up(to, left, none);
                cx.run_until_parked();
            }
            assert_eq!(*sought.borrow(), [0.5], "{kind:?}");
        }
    }
}
