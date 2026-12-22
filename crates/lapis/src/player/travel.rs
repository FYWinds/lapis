use std::time::{Duration, Instant};

use lapis_ui::motion;

/// The shortest any part of the way takes.
const LEAST: Duration = Duration::from_millis(140);

/// Something between not at all (0) and entirely (1), which can be turned back
/// on the way.
#[derive(Debug, Clone, Copy)]
pub struct Travel {
    from: f32,
    to: f32,
    since: Instant,
    /// What the whole way takes.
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

    pub fn go(&mut self, to: f32) {
        if self.to != to {
            *self = Self {
                from: self.value(),
                to,
                since: Instant::now(),
                length: self.length,
            };
        }
    }

    pub fn target(&self) -> f32 {
        self.to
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
