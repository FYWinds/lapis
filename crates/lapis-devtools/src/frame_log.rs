//! Measures how evenly the main window draws frames during motion.

use std::time::{Duration, Instant};

use gpui::{
    App, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformInput, ScrollDelta, ScrollEvent, Size, Window, point, px,
};

use crate::DevTools;

/// A gap this long ends a run of frames, because nothing was moving.
const PAUSE: Duration = Duration::from_millis(250);
/// Runs with fewer gaps are too short to count as motion and are not reported.
const LEAST: usize = 3;

/// Duration of each part of an exercise.
const PART: Duration = Duration::from_secs(4);

/// Scrolls the page of the main window with the wheel and then with the scroll
/// bar, like a user would. Pages that are slow to draw show up in the log.
pub(crate) fn exercise(cx: &mut App) {
    let Some(window) = cx.global::<DevTools>().main_window else {
        return;
    };
    cx.spawn(async move |cx| {
        for part in [wheel as Part, drag] {
            let begin = window.update(cx, |_, window, _| {
                step(part, Instant::now(), None, window);
            });
            if begin.is_err() {
                return;
            }
            // Long enough to separate the two parts in the log.
            cx.background_executor().timer(PART + PAUSE * 6).await;
        }
    })
    .detach();
}

/// Continues a part of the exercise in the next frame. Input sent by a timer
/// would not arrive often enough to keep every frame busy.
fn step(part: Part, start: Instant, before: Option<f32>, window: &mut Window) {
    window.on_next_frame(move |window, cx| {
        let now = (start.elapsed().as_secs_f32() / PART.as_secs_f32()).min(1.);
        for event in part(before, now, window.viewport_size()) {
            window.dispatch_event(event, cx);
        }
        if now < 1. {
            step(part, start, Some(now), window);
        } else {
            // End the run here, so that later frames and the gap before them
            // are not counted as part of the exercise.
            cx.global_mut::<DevTools>().frames.finish();
        }
    });
}

/// Returns the input that moves a part of the exercise from the previous
/// progress to the current one, both from 0 to 1. The first call has no
/// previous progress.
type Part = fn(Option<f32>, f32, Size<Pixels>) -> Vec<PlatformInput>;

fn wheel(before: Option<f32>, now: f32, size: Size<Pixels>) -> Vec<PlatformInput> {
    // About 30 notches per second, which is fast scrolling by hand.
    let lines = 90. * PART.as_secs_f32() * (now - before.unwrap_or(now));
    vec![PlatformInput::Scroll(ScrollEvent {
        position: point(size.width / 2., size.height / 2.),
        delta: ScrollDelta::Lines(point(0., -lines)),
        ..ScrollEvent::default()
    })]
}

/// Down along the right edge and back up, twice.
fn drag(before: Option<f32>, now: f32, size: Size<Pixels>) -> Vec<PlatformInput> {
    let (top, bottom) = (px(80.), size.height - px(100.));
    let way = 1. - ((now * 4.) % 2. - 1.).abs();
    let position = point(size.width - px(4.), top + (bottom - top) * way);
    let button = MouseButton::Left;
    let modifiers = Modifiers::default();
    let moved = PlatformInput::MouseMove(MouseMoveEvent {
        position,
        pressed_button: before.map(|_| button),
        modifiers,
    });
    if before.is_none() {
        let down = MouseDownEvent {
            button,
            position,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        vec![moved, PlatformInput::MouseDown(down)]
    } else if now >= 1. {
        let up = MouseUpEvent {
            button,
            position,
            modifiers,
            click_count: 1,
        };
        vec![moved, PlatformInput::MouseUp(up)]
    } else {
        vec![moved]
    }
}

#[derive(Default)]
pub(crate) struct FrameLog {
    last: Option<Instant>,
    gaps: Vec<Duration>,
}

impl FrameLog {
    /// Records the start of a frame. If the previous run has ended, prints its
    /// statistics.
    pub(crate) fn frame(&mut self) {
        let now = Instant::now();
        let gap = self.last.replace(now).map(|last| now - last);
        match gap {
            Some(gap) if gap < PAUSE => self.gaps.push(gap),
            _ => self.finish(),
        }
    }

    fn finish(&mut self) {
        if self.gaps.len() >= LEAST {
            self.gaps.sort_unstable();
            let millis = |part: f32| {
                let last = self.gaps.len() - 1;
                self.gaps[(last as f32 * part) as usize].as_secs_f32() * 1_000.
            };
            let longest: Vec<_> = self
                .gaps
                .iter()
                .rev()
                .take(4)
                .map(|gap| format!("{:.1}", gap.as_secs_f32() * 1_000.))
                .collect();
            println!(
                "lapis dev: {} frames, median {:.1} ms, 95 % {:.1} ms, longest {} ms",
                self.gaps.len(),
                millis(0.5),
                millis(0.95),
                longest.join(", "),
            );
        }
        self.gaps.clear();
    }
}
