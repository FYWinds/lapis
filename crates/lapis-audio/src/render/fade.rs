use std::f32::consts::FRAC_PI_2;

/// How the volumes of two tracks change while one goes over into the other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Curve {
    /// Both at half amplitude in the middle, which sounds like a small dip.
    Linear,
    /// The power of both together stays the same.
    #[default]
    EqualPower,
    /// Even steps in decibels, over 40 dB. The two hardly overlap.
    Decibel,
    /// Slow at both ends, fast in the middle.
    Smooth,
}

impl Curve {
    /// Amplitude of the incoming track when `x` of the time is over. The
    /// outgoing one mirrors it.
    pub(super) fn rise(self, x: f32) -> f32 {
        match self {
            Self::Linear => x,
            Self::EqualPower => (x * FRAC_PI_2).sin(),
            Self::Decibel => {
                // Shifted down to reach zero instead of stopping at -40 dB.
                const FLOOR: f32 = 0.01;
                (FLOOR.powf(1.0 - x) - FLOOR) / (1.0 - FLOOR)
            }
            Self::Smooth => x * x * (3.0 - 2.0 * x),
        }
    }
}

/// One track's part in a crossfade.
#[derive(Clone, Copy)]
pub(super) struct Fade {
    curve: Curve,
    rising: bool,
    /// What the curve is scaled with: a track can start to fade out while it
    /// is still fading in.
    scale: f32,
    done: u32,
    length: u32,
}

impl Fade {
    /// Full volume, no change.
    pub const NONE: Self = Self {
        curve: Curve::Linear,
        rising: true,
        scale: 1.0,
        done: 0,
        length: 0,
    };

    pub fn rising(curve: Curve, length: u32) -> Self {
        Self {
            curve,
            length,
            ..Self::NONE
        }
    }

    /// From wherever `self` is down to nothing.
    pub fn falling(self, curve: Curve, length: u32) -> Self {
        Self {
            curve,
            rising: false,
            scale: self.value(),
            done: 0,
            length,
        }
    }

    pub fn is_silent(&self) -> bool {
        !self.rising && self.done == self.length
    }

    fn value(&self) -> f32 {
        if self.done == self.length {
            return if self.rising { self.scale } else { 0.0 };
        }
        let x = self.done as f32 / self.length as f32;
        self.scale * self.curve.rise(if self.rising { x } else { 1.0 - x })
    }

    /// Frames until it is over.
    pub fn left(&self) -> u32 {
        self.length - self.done
    }

    pub fn next(&mut self) -> f32 {
        let value = self.value();
        self.done += u32::from(self.done < self.length);
        value
    }
}

/// A value that goes to its target in a straight line.
#[derive(Clone, Copy)]
pub(super) struct Ramp {
    value: f32,
    target: f32,
    step: f32,
    left: u32,
}

impl Ramp {
    pub fn at(value: f32) -> Self {
        Self {
            value,
            target: value,
            step: 0.0,
            left: 0,
        }
    }

    pub fn go(&mut self, target: f32, frames: u32) {
        self.target = target;
        self.left = frames;
        if frames == 0 {
            self.value = target;
        } else {
            self.step = (target - self.value) / frames as f32;
        }
    }

    pub fn target(&self) -> f32 {
        self.target
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    /// Frames until the target is reached.
    pub fn left(&self) -> u32 {
        self.left
    }

    pub fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            // From the end, not by adding up: the steps of a long way are smaller
            // than what the value can tell apart.
            self.value = self.target - self.step * self.left as f32;
        }
        self.value
    }
}
