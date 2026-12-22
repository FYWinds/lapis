use std::time::Instant;

use crate::motion;

/// A clock for what moves by itself while something plays: it takes a while to
/// come to a stop, and to get going again.
#[derive(Debug, Clone, Copy)]
pub struct Coast {
    /// How fast it takes to a new speed, per second.
    rate: f32,
    /// Where it was at `since`, in seconds, and how fast it went.
    at: f32,
    from: f32,
    to: f32,
    since: Instant,
}

impl Coast {
    /// Starts at `at` seconds, for things that should not all begin alike.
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

    /// Seconds in a second.
    pub fn speed(&self) -> f32 {
        let left = (self.from - self.to) * (-self.rate * self.elapsed()).exp();
        if left.abs() < 0.004 {
            self.to
        } else {
            self.to + left
        }
    }

    /// Whether its speed is still changing.
    pub fn is_turning(&self) -> bool {
        self.speed() != self.to
    }

    pub fn is_still(&self) -> bool {
        self.speed() == 0.
    }
}
