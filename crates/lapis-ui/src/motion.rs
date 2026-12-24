//! Animation timing. Every animation in the client takes its timing from here.
//!
//! Positions and sizes use springs, because a spring keeps its velocity when
//! the target changes mid-animation. A spring is given as a response time and
//! a damping ratio; the three named after SwiftUI's presets use the parameters
//! those presets are reported to have (duration 0.5 s with bounce 0, 0.15 and
//! 0.3; damping ratio is one minus bounce).
//!
//! Colors and opacity use timed transitions with cubic Bézier easing.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use gpui::{App, ElementId, Window};
use gpui_base::{Easing, Sequence, Spring, Stagger, StaggerOrigin, Transition};

/// Factor by which all animations are slowed down.
static PACE: AtomicU32 = AtomicU32::new(1);

/// Slows down all animations that take their timing from here, to inspect them.
#[cfg(feature = "devtools")]
pub fn set_pace(times: u32) {
    PACE.store(times.max(1), Ordering::Relaxed);
}

pub(crate) fn pace() -> f32 {
    PACE.load(Ordering::Relaxed) as f32
}

/// Time since something began, adjusted for the pace of animations.
pub(crate) fn elapsed(since: Instant, now: Instant) -> Duration {
    now.saturating_duration_since(since).div_f32(pace())
}

/// How long an animation of this length takes at the current pace, for code
/// that waits for it.
pub fn paced(length: Duration) -> Duration {
    length * PACE.load(Ordering::Relaxed)
}

/// Interpolates linearly between `from` and `to`.
pub fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

/// Progress of `at` from 0 to 1 between `from` and `to`, eased at both ends.
/// `from` may be larger than `to`.
pub fn smoothstep(from: f32, to: f32, at: f32) -> f32 {
    let part = ((at - from) / (to - from)).clamp(0., 1.);
    part * part * (3. - 2. * part)
}

/// Seconds since something began, adjusted for the pace of animations.
pub fn passed(since: Instant) -> f32 {
    elapsed(since, Instant::now()).as_secs_f32()
}

/// Progress of a fade-in from 0 to 1. Also runs with reduced motion.
pub fn faded(since: Instant, length: Duration, window: &mut Window) -> f32 {
    let part = passed(since) / length.as_secs_f32();
    if part < 1. {
        window.request_animation_frame();
    }
    part.min(1.)
}

fn millis(length: u64) -> Duration {
    paced(Duration::from_millis(length))
}

/// No overshoot. For large moves: pages, panels, the player bar.
pub fn smooth() -> Spring {
    Spring::new(millis(500))
}

/// A small overshoot. For selection indicators and elements that settle into
/// place.
pub fn snappy() -> Spring {
    Spring::new(millis(500)).with_damping(0.85)
}

/// A visible bounce. Use sparingly, for playful details.
pub fn bouncy() -> Spring {
    Spring::new(millis(500)).with_damping(0.7)
}

/// No overshoot and faster. For small controls: a switch thumb, a slider fill.
pub fn quick() -> Spring {
    Spring::new(millis(300))
}

/// For color and opacity changes of controls.
pub fn fade() -> Transition {
    Transition::new(millis(180)).easing(Easing::EaseOut)
}

/// For content that appears: fast at first, then settling.
pub fn enter() -> Transition {
    Transition::new(millis(360)).easing(EMPHASIZED_OUT)
}

/// For content that leaves: shorter than entering.
pub fn exit() -> Transition {
    Transition::new(millis(200)).easing(Easing::EaseIn)
}

/// For a dialog that grows to its size.
pub fn grow() -> Transition {
    Transition::new(millis(300)).easing(EMPHASIZED_OUT)
}

/// Decelerates hard; the curve commonly called ease-out-quint.
pub const EMPHASIZED_OUT: Easing = Easing::CubicBezier {
    x1: 0.22,
    y1: 1.,
    x2: 0.36,
    y2: 1.,
};

/// Progress from 0 to 1 of content that enters after `delay`. Plays once per
/// id; use a new id to play it again.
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

/// Delay of item `index` of `count` items that enter one after another.
pub fn stagger(index: usize, count: usize) -> Duration {
    Stagger::new(millis(40), StaggerOrigin::First).delay(index, count)
}

/// Eased progress from 0 to 1 of an animation that began at `start`; requests
/// frames until it is done. For state that records when it changed; use the
/// functions keyed by an id for everything else.
pub fn since(
    start: Instant,
    length: Duration,
    easing: Easing,
    window: &mut Window,
    cx: &App,
) -> f32 {
    let elapsed = start.elapsed().div_f32(pace());
    if cx.reduce_motion() || elapsed >= length {
        return 1.;
    }
    window.request_animation_frame();
    easing.sample(elapsed.as_secs_f32() / length.as_secs_f32())
}

/// Scale of an element that pops at `start`, such as the heart after liking a
/// song: smaller, larger, and back to `1`.
pub fn pop(start: Instant, window: &mut Window, cx: &App) -> f32 {
    let done = since(
        start,
        Duration::from_millis(320),
        Easing::Linear,
        window,
        cx,
    );
    let part = |from: f32, to: f32, at: f32| from + (to - from) * Easing::EaseOut.sample(at);
    if done < 0.5 {
        part(0.82, 1.16, done * 2.)
    } else {
        part(1.16, 1., done * 2. - 1.)
    }
}
