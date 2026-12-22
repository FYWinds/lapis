//! How things move. Every animation in the client takes its timing from here.
//!
//! Positions and sizes use springs, because a spring carries its velocity
//! over when the target changes mid-flight. A spring is given as a response
//! time and a damping ratio; the three named after SwiftUI's presets use the
//! parameters those presets are reported to have (duration 0.5 s with bounce
//! 0, 0.15 and 0.3; damping ratio is one minus bounce).
//!
//! Colours and opacity use timed transitions with cubic Bézier easing.

use std::time::{Duration, Instant};

use gpui::{App, ElementId, Window};
use gpui_base::{Easing, Sequence, Spring, Stagger, StaggerOrigin, Transition};

/// No overshoot. For large moves: pages, panels, the player bar.
pub fn smooth() -> Spring {
    Spring::new(Duration::from_millis(500))
}

/// A small overshoot. For selection indicators and things that land.
pub fn snappy() -> Spring {
    Spring::new(Duration::from_millis(500)).with_damping(0.85)
}

/// A visible bounce. For rare, playful moments.
pub fn bouncy() -> Spring {
    Spring::new(Duration::from_millis(500)).with_damping(0.7)
}

/// No overshoot and faster. For small controls: a switch thumb, a slider fill.
pub fn quick() -> Spring {
    Spring::new(Duration::from_millis(300))
}

/// For colour and opacity changes of controls.
pub fn fade() -> Transition {
    Transition::new(Duration::from_millis(180)).easing(Easing::EaseOut)
}

/// For content that appears: fast at first, then settling.
pub fn enter() -> Transition {
    Transition::new(Duration::from_millis(360)).easing(EMPHASIZED_OUT)
}

/// For content that leaves: shorter than entering.
pub fn exit() -> Transition {
    Transition::new(Duration::from_millis(200)).easing(Easing::EaseIn)
}

/// Decelerates hard; the curve commonly called ease-out-quint.
pub const EMPHASIZED_OUT: Easing = Easing::CubicBezier {
    x1: 0.22,
    y1: 1.,
    x2: 0.36,
    y2: 1.,
};

/// Progress from 0 to 1 of content that enters after `delay`. It plays once
/// for an id; give a new id to play it again.
pub fn entrance(
    id: impl Into<ElementId>,
    delay: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    Sequence::new(id.into(), 0.)
        .with_step(1., enter().delay(delay))
        .sample(window, cx)
        .into_value()
}

/// Delay of item `index` of `count` that enter one after another.
pub fn stagger(index: usize, count: usize) -> Duration {
    Stagger::new(Duration::from_millis(40), StaggerOrigin::First).delay(index, count)
}

/// Eased progress from 0 to 1 of something that began at `start`; asks for the
/// next frame until it is done. For state that knows when it changed; the
/// functions keyed by an id are for everything else.
pub fn since(
    start: Instant,
    length: Duration,
    easing: Easing,
    window: &mut Window,
    cx: &App,
) -> f32 {
    let elapsed = start.elapsed();
    if cx.reduce_motion() || elapsed >= length {
        return 1.;
    }
    window.request_animation_frame();
    easing.sample(elapsed.as_secs_f32() / length.as_secs_f32())
}
