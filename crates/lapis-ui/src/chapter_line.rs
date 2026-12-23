//! The progress line on an episode page. It is divided at the timestamps in the
//! episode's description and shows the name of the current chapter. Unlike the
//! player's seek bar, it also works for an episode that is not playing.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, ElementId, HitboxBehavior, IntoElement, KeyDownEvent, RenderOnce, SharedString, Window,
    canvas, div, prelude::*, px, relative,
};
use gpui_base::transition;

use crate::focus::{STEERED, focus_of, focus_ring};
use crate::metrics::centering;
use crate::scrub::{Grip, Scrub, Straight, TimeTip};
use crate::text::parts as text;
use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta, format, motion};

static META: ComponentMeta = component_meta!("ChapterLine");

const HEIGHT: f32 = 20.;
/// Gap between two chapters.
const CUT: f32 = 3.;
const THUMB: f32 = 14.;
/// How far an arrow key seeks.
const STEP: Duration = Duration::from_secs(15);

type SeekHandler = Rc<dyn Fn(Duration, &mut Window, &mut App)>;

/// A chapter of an episode: its start time, and its name, which may be empty.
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
    /// Sorted by time; the first starts at zero.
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

    /// Playback speed, used to compute the remaining time.
    pub fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// Set if the episode was played to the end and is not playing now.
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
        let grip = window.use_keyed_state(self.id.clone(), cx, |_, _| Grip::default());
        let grip = grip.read(cx).clone();
        let focus = focus_of(&self.id, window, cx);
        let ring = focus_ring(&focus, px(4.), window, cx);
        let is_held = grip.is_hot() || ring.is_some();
        let hot = transition(
            (self.id.clone(), "hot"),
            f32::from(is_held),
            motion::fade(),
            window,
            cx,
        );
        let length = self.length;
        let at = (grip.dragged.get()).map_or(self.at, |fraction| length.mul_f32(fraction));
        let now = part_of(at, length);
        let theme = cx.theme();

        let thick = 4. + 2. * hot;
        let above = centering(px(HEIGHT), px(thick), window);
        let segments = self.parts.iter().enumerate().map(|(index, part)| {
            let next = self.parts.get(index + 1).map(|next| next.at);
            let (from, to) = (
                part_of(part.at, length),
                part_of(next.unwrap_or(length), length),
            );
            let filled = ((now - from) / (to - from).max(f32::EPSILON)).clamp(0., 1.);
            div()
                .absolute()
                .top(above)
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
                .top(centering(px(HEIGHT), px(THUMB), window))
                .left(relative(now))
                .ml(-window.box_length(px(THUMB)) / 2.)
                .size(px(THUMB))
                .rounded_full()
                .bg(theme.thumb)
                .shadow(theme.shadow_thumb())
                .opacity(hot)
        });
        let (parts, sought) = (self.parts.clone(), self.on_seek.clone());
        let scrub = Scrub {
            grip,
            view: window.current_view(),
            tip: Some(TimeTip {
                id: self.id.clone(),
                length,
                naming: Some(Rc::new(move |at| {
                    let name = &parts[part_at(&parts, at)].name;
                    (!name.is_empty()).then(|| name.clone())
                })),
            }),
            focus: Some(focus.clone()),
            // Seeking to the very end would skip to the next episode.
            on_seek: Rc::new(move |to, window, cx| {
                sought(length.mul_f32(to.min(0.9995)), window, cx);
            }),
        };
        // The key can be pressed again before the next render updates `at`.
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
                    move |bounds, area, window, _| {
                        let tip = px(6.);
                        scrub.listen(Straight { bounds, tip }, [area].into(), window);
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(ring);

        // No chapter name until the episode has been started.
        let name = (!at.is_zero()).then(|| self.parts[part_at(&self.parts, at)].name.clone());
        let rest = if self.finished {
            format!("{} · {}", text::heard_to_end(), format::clock(length))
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
