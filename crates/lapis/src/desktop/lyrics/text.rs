//! The window of the floating lyrics: the two lines, the background that appears
//! behind them, and the resize edges.

use std::time::Duration;

use gpui::{
    App, Context, DispatchPhase, Effect, Entity, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Render, Size, Subscription, Task, Window, canvas,
    div, prelude::*, px, with_effect,
};
use gpui_base::{Easing, Transition, transition};
use lapis_ui::motion;

use super::{
    DesktopLyrics,
    hover::Shown,
    ink::{Ground, Ink},
    lines::{Frame, Halo, Lines, Next, ShowsLines},
    place::{self, INSET},
};
use crate::desktop::geometry::Edges;
use crate::seams;
use crate::services::services;

pub const REST: Duration = Duration::from_millis(400);
const APPEAR: Duration = Duration::from_millis(150);
/// The smallest factor by which a line that is too long is scaled down.
const SHRUNK: f32 = 0.8;
const RADIUS: f32 = 16.;
/// Width of the resize areas at the edges and at the corners.
const EDGE: f32 = 8.;
const CORNER: f32 = 14.;

pub struct TextView {
    desk: Entity<DesktopLyrics>,
    lines: Lines,
    /// The resize edges under the pointer.
    pointed: Edges,
    waking: Task<()>,
    _watching: ([Subscription; 2], [Subscription; 3]),
}

impl ShowsLines for TextView {
    fn lines(&mut self) -> &mut Lines {
        &mut self.lines
    }

    fn is_seen(&self, cx: &App) -> bool {
        self.desk.read(cx).is_visible()
    }
}

impl TextView {
    pub fn new(desk: &Entity<DesktopLyrics>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let own = [
            cx.observe(desk, |this, _, cx| {
                this.lines.outdate();
                cx.notify();
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                let scale = window.scale_factor();
                this.desk.update(cx, |desk, cx| desk.set_scale(scale, cx));
                cx.notify();
            }),
        ];
        Self {
            desk: desk.clone(),
            lines: Lines::new(cx),
            pointed: Edges::default(),
            waking: Task::ready(()),
            _watching: (own, Self::watch(cx)),
        }
    }

    fn edges_at(at: Point<Pixels>, window: &Window) -> Edges {
        let Size { width, height } = window.viewport_size();
        let near = |reach: f32| Edges {
            left: at.x < px(reach),
            top: at.y < px(reach),
            right: at.x >= width - px(reach),
            bottom: at.y >= height - px(reach),
        };
        let corner = near(CORNER);
        if (corner.left || corner.right) && (corner.top || corner.bottom) {
            corner
        } else {
            near(EDGE)
        }
    }

    fn listen(&self, window: &mut Window, cx: &mut Context<Self>) {
        let desk = self.desk.clone();
        let this = cx.weak_entity();
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                let edges = Self::edges_at(event.position, window);
                desk.update(cx, |desk, cx| desk.press(edges, event.position, cx));
            }
        });
        let desk = self.desk.clone();
        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble {
                let is_held = event.pressed_button == Some(MouseButton::Left);
                desk.update(cx, |desk, cx| desk.drag(event.position, is_held, cx));
                let _ = this.update(cx, |this, cx| {
                    let edges = Self::edges_at(event.position, window);
                    if std::mem::replace(&mut this.pointed, edges) != edges {
                        cx.notify();
                    }
                });
            }
        });
        let desk = self.desk.clone();
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                desk.update(cx, |desk, cx| desk.release(cx));
            }
        });
    }
}

impl Render for TextView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (is_visible, has_ground, look) = {
            let desk = self.desk.read(cx);
            (
                desk.is_visible(),
                desk.shown() == Shown::Controls,
                desk.look().clone(),
            )
        };
        let is_vertical = place::is_vertical(look.direction);
        let whole = transition("whole", f32::from(is_visible), motion::fade(), window, cx);
        let appear = Transition::new(motion::paced(APPEAR)).easing(Easing::EaseOut);
        let ground = transition("ground", f32::from(has_ground), appear, window, cx);
        let rests = !services(cx).playback.read(cx).is_playing();
        let rest = Transition::new(motion::paced(REST)).easing(Easing::EaseOut);
        let rest = transition("rest", f32::from(rests), rest, window, cx);

        let ink = |cover: Option<&_>| Ink::new(look.color, cover);
        self.lines.mix(look.color, ink, window, cx);
        let size = f32::from(look.size);
        let frame = Frame {
            area: window.viewport_size(),
            first: size,
            second: place::second_size(size),
            gap: place::between(size),
            inset: INSET,
            shrinks: SHRUNK,
            is_vertical,
            alignment: look.alignment,
        };
        let next = (self.lines).step(frame, look.second_line, is_visible, window, cx);
        self.waking = next.wake(cx);
        if next == Next::Frame && whole > 0. {
            window.request_animation_frame();
        }
        seams::count_frame(window, cx);

        let halo = if look.outline {
            Halo::OutlineAndShadow
        } else {
            Halo::Shadow
        };
        let view = cx.entity();
        let text = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |_, hitbox, window, cx| {
                view.update(cx, |this, cx| {
                    if has_ground {
                        window.set_cursor_style(this.pointed.cursor(), &hitbox);
                    }
                    this.lines.paint(Point::default(), halo, rest, window, cx);
                    this.listen(window, cx);
                });
            },
        );
        let colors = Ground::under(self.lines.ink());
        let grip = |start: bool| {
            let (long, thin) = (px(26.), px(3.));
            let grip = div().absolute().rounded(px(2.)).bg(colors.ink(0.4));
            if is_vertical {
                let grip = grip
                    .w(long)
                    .h(thin)
                    .left(gpui::relative(0.5))
                    .ml(-long / 2.);
                if start { grip.top_0() } else { grip.bottom_0() }
            } else {
                let grip = grip.w(thin).h(long).top(gpui::relative(0.5)).mt(-long / 2.);
                if start { grip.left_0() } else { grip.right_0() }
            }
        };
        let content = div()
            .relative()
            .size_full()
            .when(ground > 0., |window| {
                window
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(RADIUS))
                            .border_1()
                            .border_color(colors.ink(0.14))
                            .bg(colors.color)
                            .opacity(ground),
                    )
                    .children([true, false].map(|start| grip(start).opacity(ground)))
            })
            .child(text.absolute().inset_0().size_full());
        with_effect(content, Effect::new().opacity(whole))
    }
}
