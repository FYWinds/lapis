//! A spring for each of many things that no element stands for.

#[derive(Clone, Copy)]
pub struct Spring {
    pub value: f32,
    pub target: f32,
    velocity: f32,
}

/// How a spring pulls: its stiffness and its damping ratio.
#[derive(Clone, Copy)]
pub struct Pull(pub f32, pub f32);

impl Spring {
    pub fn at(value: f32) -> Self {
        Self {
            value,
            target: value,
            velocity: 0.,
        }
    }

    pub fn is_resting(&self) -> bool {
        (self.target - self.value).abs() < 0.02 && self.velocity.abs() < 0.02
    }

    /// Goes on by `dt` seconds, in steps short enough to be stable.
    pub fn step(&mut self, Pull(stiffness, ratio): Pull, dt: f32) {
        if self.is_resting() {
            *self = Self::at(self.target);
            return;
        }
        let damping = 2. * stiffness.sqrt() * ratio;
        let steps = (dt * 240.).ceil().max(1.);
        let step = dt / steps;
        for _ in 0..steps as u32 {
            let force = stiffness * (self.target - self.value) - damping * self.velocity;
            self.velocity += force * step;
            self.value += self.velocity * step;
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
