//! A spring for each of many things that no element stands for.

/// It keeps how far it is from where it goes, not where it is: far down a long
/// list the last steps are smaller than what a number that large can tell
/// apart, and it would never come to rest.
#[derive(Clone, Copy)]
pub struct Spring {
    target: f32,
    away: f32,
    velocity: f32,
}

/// How a spring pulls: its stiffness and its damping ratio.
#[derive(Clone, Copy)]
pub struct Pull(pub f32, pub f32);

impl Spring {
    pub fn at(value: f32) -> Self {
        Self {
            target: value,
            away: 0.,
            velocity: 0.,
        }
    }

    pub fn value(&self) -> f32 {
        self.target + self.away
    }

    /// Goes there from now on, from where it is.
    pub fn aim(&mut self, target: f32) {
        if self.target != target {
            self.away += self.target - target;
            self.target = target;
        }
    }

    pub fn is_resting(&self) -> bool {
        self.away == 0. && self.velocity == 0.
    }

    /// Goes on by `dt` seconds, in steps short enough to be stable.
    pub fn step(&mut self, Pull(stiffness, ratio): Pull, dt: f32) {
        let damping = 2. * stiffness.sqrt() * ratio;
        let steps = (dt * 240.).ceil().max(1.);
        let step = dt / steps;
        for _ in 0..steps as u32 {
            let force = -stiffness * self.away - damping * self.velocity;
            self.velocity += force * step;
            self.away += self.velocity * step;
        }
        if self.away.abs() < 0.02 && self.velocity.abs() < 0.02 {
            (self.away, self.velocity) = (0., 0.);
        }
    }
}

/// Moves `value` towards `target`, fast at first, and says whether it is still
/// on its way. `rate` is per second.
pub fn approach(value: &mut f32, target: f32, rate: f32, dt: f32) -> bool {
    if (target - *value).abs() < 0.002 {
        *value = target;
        return false;
    }
    *value += (target - *value) * (1. - (-dt * rate).exp());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Until then everything is drawn again with every frame.
    #[test]
    fn a_spring_comes_to_rest_also_far_down_a_list() {
        for goal in (0..400).map(|at| at as f32 * 61.7) {
            for (frame, frames) in [(1. / 240., 480), (0.05, 40)] {
                let mut spring = Spring::at(goal + 64.3);
                spring.aim(goal);
                for _ in 0..frames {
                    spring.step(Pull(150., 0.8), frame);
                }
                assert!(spring.is_resting(), "on its way to {goal} at {frame} s");
                assert_eq!(spring.value(), goal);
            }
        }
    }
}
