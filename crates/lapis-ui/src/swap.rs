//! Content that changes with the track. The old content leaves before the new
//! content appears, and after several quick changes only the last one is shown.

use std::time::{Duration, Instant};

use gpui::{App, ElementId, IntoElement, Pixels, RenderOnce, Window, div, prelude::*, px};
use gpui_base::Easing;

use crate::{Cover, CoverArt, motion};

const OUT: Duration = Duration::from_millis(120);
const IN: Duration = Duration::from_millis(360);
/// How far below its position the new content starts.
const RISE: f32 = 4.;

struct Change<T> {
    shown: T,
    /// The previous value, until it has faded out.
    leaving: Option<T>,
    since: Option<Instant>,
}

/// One frame of a change.
pub struct Swapped<T> {
    pub value: T,
    pub opacity: f32,
    pub below: Pixels,
}

/// Returns what to show for `value` at this moment.
pub fn swap<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    value: &T,
    window: &mut Window,
    cx: &mut App,
) -> Swapped<T> {
    let state = window.use_keyed_state(id, cx, |_, _| Change {
        shown: value.clone(),
        leaving: None,
        since: None,
    });
    let now = Instant::now();
    state.update(cx, |state, _| {
        if state.shown != *value {
            let before = std::mem::replace(&mut state.shown, value.clone());
            let is_leaving = state
                .since
                .is_some_and(|since| motion::elapsed(since, now) < OUT);
            if !is_leaving {
                state.leaving = Some(before);
                state.since = Some(now);
            }
        }
    });
    let (leaving, shown, since) = {
        let state = state.read(cx);
        (state.leaving.clone(), state.shown.clone(), state.since)
    };
    let still = |value| Swapped {
        value,
        opacity: 1.,
        below: px(0.),
    };
    let Some(since) = since.filter(|_| !cx.reduce_motion()) else {
        return still(shown);
    };
    let elapsed = motion::elapsed(since, now);
    if elapsed >= OUT + IN {
        return still(shown);
    }
    window.request_animation_frame();
    match leaving {
        Some(leaving) if elapsed < OUT => Swapped {
            value: leaving,
            opacity: 1. - elapsed.as_secs_f32() / OUT.as_secs_f32(),
            below: px(0.),
        },
        _ => {
            let part = elapsed.saturating_sub(OUT).as_secs_f32() / IN.as_secs_f32();
            let done = motion::EMPHASIZED_OUT.sample(part);
            Swapped {
                value: shown,
                opacity: done,
                below: px(RISE * (1. - done)),
            }
        }
    }
}

/// Draws `value` with `draw`. When it changes, the old value fades out and the
/// new one rises slightly into place.
pub fn swapped<T: Clone + PartialEq + 'static>(
    id: impl Into<ElementId>,
    value: &T,
    window: &mut Window,
    cx: &mut App,
    draw: impl FnOnce(T) -> gpui::Div,
) -> gpui::Div {
    let now = swap(id, value, window, cx);
    draw(now.value)
        .relative()
        .top(now.below)
        .opacity(now.opacity)
}

struct Exchange {
    under: CoverArt,
    over: CoverArt,
    since: Option<Instant>,
}

impl Exchange {
    fn turn_to(&mut self, art: CoverArt) {
        if self.over.is(&art) {
            // The same cover, maybe in a better size, needs no animation.
            self.over = art;
        } else if !matches!(art, CoverArt::Loading) {
            self.under = std::mem::replace(&mut self.over, art);
            self.since = Some(Instant::now());
        }
    }
}

/// A cover that fades into the next one once that has loaded.
#[derive(IntoElement)]
pub struct CoverSwap {
    id: ElementId,
    art: CoverArt,
    size: Pixels,
    radius: Pixels,
}

impl CoverSwap {
    pub fn new(id: impl Into<ElementId>, art: CoverArt, size: Pixels, radius: Pixels) -> Self {
        Self {
            id: id.into(),
            art,
            size,
            radius,
        }
    }
}

impl RenderOnce for CoverSwap {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id, cx, |_, _| Exchange {
            under: self.art.clone(),
            over: self.art.clone(),
            since: None,
        });
        state.update(cx, |state, _| state.turn_to(self.art));
        let (under, over, since) = {
            let state = state.read(cx);
            (state.under.clone(), state.over.clone(), state.since)
        };
        let done = since.map_or(1., |since| {
            motion::since(since, IN, Easing::EaseOut, window, cx)
        });
        div()
            .relative()
            .flex_none()
            .size(self.size)
            .when(done < 1., |cover| {
                cover.child(Cover::new(under, self.size).radius(self.radius))
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(done)
                    .child(Cover::new(over, self.size).radius(self.radius)),
            )
    }
}
