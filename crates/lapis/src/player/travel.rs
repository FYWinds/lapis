use std::time::{Duration, Instant};

use lapis_ui::motion;

/// The minimum duration of an animation, however short the distance.
const LEAST: Duration = Duration::from_millis(140);

/// An animation between 0 (hidden) and 1 (shown) that can be reversed at any
/// time.
#[derive(Debug, Clone, Copy)]
pub struct Travel {
    from: f32,
    to: f32,
    since: Instant,
    /// The duration of the full distance from 0 to 1.
    length: Duration,
}

impl Travel {
    pub fn at(value: f32, length: Duration) -> Self {
        Self {
            from: value,
            to: value,
            since: Instant::now(),
            length,
        }
    }

    /// Starts moving to 1 if `there` is true, otherwise to 0.
    pub fn go(&mut self, there: bool) {
        let to = f32::from(there);
        if self.to != to {
            *self = Self {
                from: self.value(),
                to,
                since: Instant::now(),
                length: self.length,
            };
        }
    }

    /// Returns whether the value is 1 or moving towards it.
    pub fn comes(&self) -> bool {
        self.to == 1.
    }

    fn part(&self) -> f32 {
        let way = (self.to - self.from).abs();
        if way < 0.0001 {
            return 1.;
        }
        let length = motion::paced(self.length.mul_f32(way).max(LEAST));
        (self.since.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.)
    }

    pub fn value(&self) -> f32 {
        let part = self.part();
        if part >= 1. {
            return self.to;
        }
        self.from + (self.to - self.from) * motion::EMPHASIZED_OUT.sample(part)
    }

    pub fn is_moving(&self) -> bool {
        self.part() < 1.
    }
}
