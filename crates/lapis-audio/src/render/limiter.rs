use super::fade::Ramp;

/// Keeps peaks below a ceiling. It looks ahead, so the gain is already reduced
/// when a peak arrives. Audio that never exceeds the ceiling is not changed.
pub(super) struct Limiter {
    /// The look-ahead buffer.
    line: Box<[[f32; 2]]>,
    /// The gains of the last `line.len()` frames. Their average is applied.
    gains: Box<[f32]>,
    sum: f64,
    at: usize,
    /// The gains required by frames in `line`, if they are lower than those of
    /// all later frames. The first one is the lowest. A ring as long as `line`.
    needs: Box<[(u64, f32)]>,
    first: usize,
    count: usize,
    now: u64,
    /// The gain reduction before averaging. Not stored as a gain, which would be
    /// too imprecise close to one.
    reduction: f32,
    decay: f32,
    ceiling: Ramp,
    glide: u32,
}

/// Sums of gains are exact down to this value, so the average of ones is one.
const MIN_GAIN: f32 = 1.0 / 4096.0;

impl Limiter {
    pub fn new(rate: u32, ceiling: f32) -> Self {
        const LOOK_AHEAD: f32 = 0.005;
        const RELEASE: f32 = 0.1;
        let length = ((rate as f32 * LOOK_AHEAD) as usize).max(1);
        Self {
            line: vec![[0.0; 2]; length].into(),
            gains: vec![1.0; length].into(),
            sum: length as f64,
            at: 0,
            needs: vec![(0, 1.0); length].into(),
            first: 0,
            count: 0,
            now: 0,
            reduction: 0.0,
            decay: (-1.0 / (rate as f32 * RELEASE)).exp(),
            ceiling: Ramp::at(ceiling),
            glide: rate / 10,
        }
    }

    pub fn set_ceiling(&mut self, ceiling: f32) {
        self.ceiling.go(ceiling, self.glide);
    }

    /// Returns the delay of the output in frames.
    pub fn delay(&self) -> u32 {
        self.line.len() as u32 - 1
    }

    pub fn process(&mut self, frames: &mut [f32]) {
        for frame in frames.as_chunks_mut::<2>().0 {
            *frame = self.next(*frame);
        }
    }

    fn next(&mut self, frame: [f32; 2]) -> [f32; 2] {
        let length = self.line.len();
        if self.count > 0 && self.needs[self.first].0 + length as u64 <= self.now {
            self.first = (self.first + 1) % length;
            self.count -= 1;
        }
        let peak = frame[0].abs().max(frame[1].abs());
        let ceiling = self.ceiling.next();
        if peak > ceiling {
            let need = (ceiling / peak).max(MIN_GAIN);
            while self.count > 0 && self.needs[(self.first + self.count - 1) % length].1 >= need {
                self.count -= 1;
            }
            self.needs[(self.first + self.count) % length] = (self.now, need);
            self.count += 1;
        }
        self.now += 1;

        self.reduction *= self.decay;
        if self.reduction < 1e-5 {
            self.reduction = 0.0;
        }
        if self.count > 0 {
            self.reduction = self.reduction.max(1.0 - self.needs[self.first].1);
        }
        let gain = 1.0 - self.reduction;

        self.sum += f64::from(gain) - f64::from(self.gains[self.at]);
        self.gains[self.at] = gain;
        self.line[self.at] = frame;
        self.at = (self.at + 1) % length;
        let gain = (self.sum / length as f64) as f32;
        self.line[self.at].map(|sample| (sample * gain).clamp(-1.0, 1.0))
    }
}
