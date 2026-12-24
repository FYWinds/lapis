use std::time::Instant;

use crate::motion;

/// A clock for animations that run during playback. It slows down and speeds up
/// gradually when playback stops and starts.
#[derive(Debug, Clone, Copy)]
pub struct Coast {
    /// How quickly the speed approaches its target, per second.
    rate: f32,
    /// Time in seconds and speed at `since`.
    at: f32,
    from: f32,
    to: f32,
    since: Instant,
}

impl Coast {
    /// Starts at `at` seconds, so that several animations can be out of step.
    pub fn new(at: f32, rate: f32, runs: bool) -> Self {
        let speed = f32::from(runs);
        Self {
            rate,
            at,
            from: speed,
            to: speed,
            since: Instant::now(),
        }
    }

    fn elapsed(&self) -> f32 {
        motion::elapsed(self.since, Instant::now()).as_secs_f32()
    }

    pub fn run(&mut self, runs: bool) {
        let to = f32::from(runs);
        if self.to != to {
            (self.at, self.from) = (self.time(), self.speed());
            (self.to, self.since) = (to, Instant::now());
        }
    }

    pub fn time(&self) -> f32 {
        let elapsed = self.elapsed();
        let caught_up = (1. - (-self.rate * elapsed).exp()) / self.rate;
        self.at + self.to * elapsed + (self.from - self.to) * caught_up
    }

    /// Animation seconds per real second.
    pub fn speed(&self) -> f32 {
        let left = (self.from - self.to) * (-self.rate * self.elapsed()).exp();
        if left.abs() < 0.004 {
            self.to
        } else {
            self.to + left
        }
    }

    pub fn is_turning(&self) -> bool {
        self.speed() != self.to
    }

    pub fn is_still(&self) -> bool {
        self.speed() == 0.
    }
}
