//! Where the row of covers is while it is turned, by a spring or by a hand.

use std::time::{Duration, Instant};

use super::super::spring::Spring;

/// Of the spring that turns the covers: there after some four tenths of a
/// second.
const PULL: f32 = 13.;
/// How fast the colours follow, per second. They are a moment behind, so that
/// turning through several covers does not flash.
const COLOR_RATE: f32 = 9.;
/// Farther than this it is a drag and no click.
const DRAG: f32 = 6.;
/// Who holds still for so long before letting go does not throw it.
const HELD: Duration = Duration::from_millis(90);
/// How far a throw carries, as a time at its speed.
const THROW: f32 = 0.18;
/// Two notches of the wheel closer than this turn one cover.
const NOTCH: Duration = Duration::from_millis(170);
const TURN: f32 = 40.;

/// The pointer is down on the covers.
struct Press {
    x: f32,
    /// Where the row was then.
    from: f32,
    last: (f32, Instant),
    /// Covers a second.
    speed: f32,
    moved: bool,
}

/// What the wheel turned by so far without turning a cover.
#[derive(Default)]
struct Wheel {
    turned: Option<Instant>,
    sum: (f32, f32),
}

/// What it was when the pointer was let go of.
#[derive(Debug, PartialEq, Eq)]
pub enum Release {
    Click,
    /// It goes on to this one, which may be past the ends.
    Drag(isize),
}

#[derive(Default)]
pub struct Turning {
    /// 0 is the first cover in front, 1.5 is halfway from the second to the
    /// third.
    at: Spring,
    /// How much of the colours of each the page shows.
    mix: Vec<f32>,
    press: Option<Press>,
    wheel: Wheel,
}

impl Turning {
    pub fn at(&self) -> f32 {
        self.at.x
    }

    pub fn mix(&self) -> &[f32] {
        &self.mix
    }

    /// The covers at both sides of where it is, and how far it is from the
    /// first of them to the second.
    pub fn between(&self) -> (usize, f32) {
        let first = self.at.x.floor().max(0.);
        (first as usize, (self.at.x - first).clamp(0., 1.))
    }

    /// Nothing moves: this one of so many is in front.
    pub fn rest(&mut self, front: usize, count: usize) {
        self.at = Spring::at(front as f32);
        self.mix = (0..count).map(|at| f32::from(at == front)).collect();
    }

    /// Goes on for a time towards the one in front, or stays in the hand.
    /// Whether something still moves.
    pub fn advance(&mut self, front: usize, time: f32) -> bool {
        let held = self.is_held();
        let moves = !held && self.at.step(front as f32, PULL, time, 0.0008);
        let (first, part) = self.between();
        let follow = 1. - (-COLOR_RATE * time).exp();
        let mut left: f32 = 0.;
        for (index, mix) in self.mix.iter_mut().enumerate() {
            let goal = if !held {
                f32::from(index == front)
            } else if index == first {
                1. - part
            } else if index == first + 1 {
                part
            } else {
                0.
            };
            *mix += (goal - *mix) * follow;
            left = left.max((goal - *mix).abs());
        }
        let fades = left >= 0.004;
        if !held && !moves && !fades {
            self.rest(front, self.mix.len());
        }
        moves || fades
    }

    pub fn press(&mut self, x: f32, now: Instant) {
        self.press = Some(Press {
            x,
            from: self.at.x,
            last: (x, now),
            speed: 0.,
            moved: false,
        });
    }

    pub fn is_pressed(&self) -> bool {
        self.press.is_some()
    }

    /// It follows the pointer.
    pub fn is_held(&self) -> bool {
        self.press.as_ref().is_some_and(|press| press.moved)
    }

    /// The pointer is at `x`, and it is `step` from one cover to the next.
    /// Whether the row went with it.
    pub fn drag(&mut self, x: f32, step: f32, now: Instant) -> bool {
        let last = self.mix.len().saturating_sub(1) as f32;
        let Some(press) = &mut self.press else {
            return false;
        };
        let far = x - press.x;
        if !press.moved {
            if far.abs() < DRAG {
                return false;
            }
            press.moved = true;
            press.from = self.at.x + far / step;
        }
        let at = press.from - far / step;
        // Past either end it follows a third of the way.
        self.at.x = if at < 0. {
            at / 3.
        } else if at > last {
            last + (at - last) / 3.
        } else {
            at
        };
        let (before, then) = press.last;
        let passed = now.duration_since(then).as_secs_f32();
        if passed > 0. {
            press.speed = 0.7 * press.speed - 0.3 * (x - before) / step / passed;
            press.last = (x, now);
        }
        true
    }

    pub fn release(&mut self, now: Instant) -> Option<Release> {
        let press = self.press.take()?;
        if !press.moved {
            return Some(Release::Click);
        }
        let rested = now.duration_since(press.last.1) > HELD;
        self.at.speed = if rested { 0. } else { press.speed };
        let to = self.at.x + self.at.speed * THROW;
        Some(Release::Drag(to.round() as isize))
    }

    /// What the wheel turns by, one way or the other, once it is enough.
    pub fn wheel(&mut self, (x, y): (f32, f32), now: Instant) -> Option<isize> {
        let is_soon = |turned: Instant| now.duration_since(turned) < NOTCH;
        if self.wheel.turned.is_some_and(is_soon) {
            return None;
        }
        self.wheel.sum.0 += x;
        self.wheel.sum.1 += y;
        let sum = if x == 0. {
            self.wheel.sum.1
        } else {
            self.wheel.sum.0
        };
        if sum.abs() < TURN {
            return None;
        }
        self.wheel = Wheel {
            turned: Some(now),
            sum: (0., 0.),
        };
        Some(sum.signum() as isize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Until then the page is drawn again and again.
    #[test]
    fn it_comes_to_rest_on_the_one_in_front() {
        let mut turning = Turning::default();
        turning.rest(1, 5);
        assert!((0..120).any(|_| !turning.advance(4, 1. / 60.)));
        assert_eq!(turning.at(), 4.);
    }
}
