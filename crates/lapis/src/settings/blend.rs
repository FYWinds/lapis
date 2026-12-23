//! Animates several numbers at the same time.

use std::time::{Duration, Instant};

use gpui::{App, Window};
use lapis_ui::motion;

#[derive(Clone, Copy)]
pub struct Blend<const N: usize> {
    from: [f32; N],
    to: [f32; N],
    since: Instant,
    takes: Duration,
}

impl<const N: usize> Blend<N> {
    pub fn new(at: [f32; N], takes: Duration) -> Self {
        Self {
            from: at,
            to: at,
            since: Instant::now(),
            takes,
        }
    }

    /// Starts animating to `to` from the current values.
    pub fn go(&mut self, to: [f32; N], cx: &App) {
        if to != self.to {
            self.from = self.now(cx);
            self.to = to;
            self.since = Instant::now();
        }
    }

    /// Changes the values without an animation.
    pub fn jump(&mut self, to: [f32; N]) {
        self.from = to;
        self.to = to;
    }

    fn progress(&self, cx: &App) -> f32 {
        if cx.reduce_motion() || self.from == self.to {
            return 1.;
        }
        let gone = self.since.elapsed().as_secs_f32() / motion::paced(self.takes).as_secs_f32();
        gone.min(1.)
    }

    fn at(&self, progress: f32) -> [f32; N] {
        let done = motion::EMPHASIZED_OUT.sample(progress);
        std::array::from_fn(|index| {
            let (from, to) = (self.from[index], self.to[index]);
            from + (to - from) * done
        })
    }

    pub fn now(&self, cx: &App) -> [f32; N] {
        self.at(self.progress(cx))
    }

    /// Like [`Self::now`], for use while drawing: requests another frame while
    /// the animation is running.
    pub fn sample(&self, window: &Window, cx: &App) -> [f32; N] {
        let progress = self.progress(cx);
        if progress < 1. {
            window.request_animation_frame();
        }
        self.at(progress)
    }
}
