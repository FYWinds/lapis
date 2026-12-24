//! A critically damped spring, for elements that the pages animate themselves:
//! many at once, or after a drag.

#[derive(Debug, Clone, Copy, Default)]
pub struct Spring {
    pub x: f32,
    /// Per second.
    pub speed: f32,
}

impl Spring {
    pub fn at(x: f32) -> Self {
        Self { x, speed: 0. }
    }

    /// Advances the spring towards `to` by `time` seconds. The solution is
    /// exact, so any frame duration works. Within `still` of the target it
    /// stops there. Returns whether it is still moving.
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
