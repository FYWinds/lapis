//! A critically damped spring, for things the pages move themselves: many at
//! once, or let go of by a hand.

#[derive(Debug, Clone, Copy, Default)]
pub struct Spring {
    pub x: f32,
    /// A second.
    pub speed: f32,
}

impl Spring {
    pub fn at(x: f32) -> Self {
        Self { x, speed: 0. }
    }

    /// Goes on for a time towards `to`, exactly, so that any length of a frame
    /// will do. Closer than `still` it is there. Whether it still moves.
    pub fn step(&mut self, to: f32, pull: f32, time: f32, still: f32) -> bool {
        let away = self.x - to;
        let y = self.speed + pull * away;
        let decay = (-pull * time).exp();
        self.x = to + (away + y * time) * decay;
        self.speed = (self.speed - pull * y * time) * decay;
        if (self.x - to).abs() > still || self.speed.abs() > still * pull {
            return true;
        }
        *self = Self::at(to);
        false
    }
}
