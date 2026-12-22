//! The progress of one episode on its page: a line cut where its introduction
//! names a time, and what is heard there. Unlike the bar of the player it is
//! there for an episode that does not play as well.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, ElementId, EntityId, FocusHandle, Hitbox,
    HitboxBehavior, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, RenderOnce, SharedString, Window, canvas, div, point, prelude::*,
    px, relative,
};
use gpui_base::transition;

use crate::focus::{STEERED, focus_of, focus_ring};
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, floating, format, motion};

static META: ComponentMeta = component_meta!("ChapterLine");

const HEIGHT: f32 = 20.;
/// Between two parts.
const CUT: f32 = 3.;
const THUMB: f32 = 14.;
/// What an arrow key moves by.
const STEP: Duration = Duration::from_secs(15);

type SeekHandler = Rc<dyn Fn(Duration, &mut Window, &mut App)>;
type Drag = Rc<Cell<Option<f32>>>;

/// A part of an episode: where it begins, and its name if it has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub at: Duration,
    pub name: SharedString,
}

#[derive(IntoElement)]
pub struct ChapterLine {
    id: ElementId,
    at: Duration,
    length: Duration,
    /// In order; the first begins at zero.
    parts: Rc<[Part]>,
    speed: f32,
    finished: bool,
    on_seek: SeekHandler,
    usage: ComponentUse,
}

impl ChapterLine {
    #[track_caller]
    pub fn new(
        id: impl Into<ElementId>,
        at: Duration,
        length: Duration,
        parts: Rc<[Part]>,
        on_seek: impl Fn(Duration, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            at: at.min(length),
            length,
            parts,
            speed: 1.,
            finished: false,
            on_seek: Rc::new(on_seek),
            usage: ComponentUse::new(&META),
        }
    }

    /// How fast it plays, which decides how long the rest takes.
    pub fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// It was heard to its end, and does not play now.
    pub fn finished(mut self, finished: bool) -> Self {
        self.finished = finished;
        self
    }
}

fn part_at(parts: &[Part], at: Duration) -> usize {
    parts
        .partition_point(|part| part.at <= at)
        .saturating_sub(1)
}

fn part_of(at: Duration, length: Duration) -> f32 {
    if length.is_zero() {
        0.
    } else {
        (at.as_secs_f32() / length.as_secs_f32()).clamp(0., 1.)
    }
}

impl RenderOnce for ChapterLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (near, drag) = window
            .use_keyed_state(self.id.clone(), cx, |_, _| {
                (Rc::new(Cell::new(false)), Drag::default())
            })
            .read(cx)
            .clone();
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, px(4.), window, cx);
        let is_held = near.get() || drag.get().is_some() || ring.is_some();
        let hot = transition(
            (self.id.clone(), "hot"),
            if is_held { 1. } else { 0. },
            motion::fade(),
            window,
            cx,
        );
        let length = self.length;
        let at = drag
            .get()
            .map_or(self.at, |fraction| length.mul_f32(fraction));
        let now = part_of(at, length);
        let theme = cx.theme();

        let thick = 4. + 2. * hot;
        let segments = self.parts.iter().enumerate().map(|(index, part)| {
            let next = self.parts.get(index + 1).map(|next| next.at);
            let (from, to) = (
                part_of(part.at, length),
                part_of(next.unwrap_or(length), length),
            );
            let filled = ((now - from) / (to - from).max(f32::EPSILON)).clamp(0., 1.);
            div()
                .absolute()
                .top(px((HEIGHT - thick) / 2.))
                .left(relative(from))
                .w(relative(to - from))
                .h(px(thick))
                .when(next.is_some(), |part| part.pr(px(CUT)))
                .child(
                    div()
                        .size_full()
                        .rounded(px(2.))
                        .overflow_hidden()
                        .bg(theme.track)
                        .child(div().h_full().w(relative(filled)).bg(theme.accent)),
                )
        });
        let thumb = (hot > 0.).then(|| {
            div()
                .absolute()
                .top(px((HEIGHT - THUMB) / 2.))
                .left(relative(now))
                .ml(px(-THUMB / 2.))
                .size(px(THUMB))
                .rounded_full()
                .bg(theme.thumb)
                .shadow(theme.shadow_thumb())
                .opacity(hot)
        });
        let pointer = Pointer {
            id: self.id.clone(),
            length,
            parts: self.parts.clone(),
            near,
            drag,
            view: window.current_view(),
            on_seek: self.on_seek.clone(),
            focus: focus.clone(),
        };
        // Two presses may come before it is drawn again.
        let (on_seek, from) = (self.on_seek, Cell::new(self.at));
        let line = div()
            .id(self.id)
            .relative()
            .w_full()
            .h(px(HEIGHT))
            .key_context(STEERED)
            .track_focus(&focus.tab_stop(true))
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                let last = length.saturating_sub(Duration::from_secs(1));
                let to = match event.keystroke.key.as_str() {
                    "left" => from.get().saturating_sub(STEP),
                    "right" => (from.get() + STEP).min(last),
                    _ => return,
                };
                cx.stop_propagation();
                from.set(to);
                on_seek(to, window, cx);
            })
            .children(segments)
            .children(thumb)
            .child(
                canvas(
                    |bounds, window, _| {
                        window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll)
                    },
                    move |bounds, area, window, _| pointer.listen(bounds, area, window),
                )
                .absolute()
                .inset_0(),
            )
            .children(ring);

        // Nobody is in the first part before it was begun.
        let name = (!at.is_zero()).then(|| self.parts[part_at(&self.parts, at)].name.clone());
        let rest = if self.finished {
            format!("听完了 · {}", format::clock(length))
        } else {
            let rest = length.saturating_sub(at).div_f32(self.speed);
            format!("−{}", format::clock(rest))
        };
        let words = div()
            .flex()
            .gap(px(10.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .font_features(format::tabular())
            .whitespace_nowrap()
            .child(format::clock(at))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_secondary)
                    .children(name),
            )
            .child(rest);
        self.usage
            .tag(div().w_full().flex().flex_col().child(line).child(words))
    }
}

/// What the pointer does on the line.
struct Pointer {
    id: ElementId,
    length: Duration,
    parts: Rc<[Part]>,
    near: Rc<Cell<bool>>,
    drag: Drag,
    view: EntityId,
    on_seek: SeekHandler,
    focus: FocusHandle,
}

impl Pointer {
    fn listen(self, bounds: Bounds<Pixels>, area: Hitbox, window: &mut Window) {
        window.set_cursor_style(CursorStyle::PointingHand, &area);
        let Self {
            id,
            length,
            parts,
            near,
            drag,
            view,
            on_seek,
            focus,
        } = self;
        let place = move |position: Point<Pixels>| {
            let width = bounds.size.width.as_f32().max(1.);
            ((position.x - bounds.left()).as_f32() / width).clamp(0., 0.9995)
        };
        let say = Rc::new(move |fraction: f32, window: &mut Window, cx: &mut App| {
            let time = length.mul_f32(fraction);
            let at = point(
                bounds.left() + bounds.size.width * fraction,
                bounds.top() + px(6.),
            );
            let name = &parts[part_at(&parts, time)].name;
            let text = if name.is_empty() {
                format::clock(time)
            } else {
                format!("{}  {name}", format::clock(time))
            };
            floating::point_tip(&id, at, text.into(), window, cx);
        });
        {
            let (near, drag, say, area) = (near.clone(), drag.clone(), say.clone(), area.clone());
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let is_near = area.is_hovered(window);
                let was_near = near.replace(is_near);
                let is_dragged = drag.get().is_some();
                if is_dragged {
                    drag.set(Some(place(event.position)));
                }
                if is_near || is_dragged {
                    say(place(event.position), window, cx);
                } else if was_near {
                    floating::hide_tip(window, cx);
                }
                if is_dragged || is_near != was_near {
                    cx.notify(view);
                }
            });
        }
        {
            let drag = drag.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && area.is_hovered(window)
                {
                    let fraction = place(event.position);
                    // The keys go on from here.
                    window.focus(&focus, cx);
                    drag.set(Some(fraction));
                    say(fraction, window, cx);
                    cx.stop_propagation();
                    cx.notify(view);
                }
            });
        }
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                return;
            }
            if let Some(fraction) = drag.take() {
                if !near.get() {
                    floating::hide_tip(window, cx);
                }
                on_seek(length.mul_f32(fraction), window, cx);
                cx.notify(view);
            }
        });
    }
}
