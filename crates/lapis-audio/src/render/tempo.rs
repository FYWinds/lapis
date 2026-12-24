use super::BLOCK;

/// Minimum playback speed. The maximum is [`MAX_SPEED`].
pub const MIN_SPEED: f32 = 0.5;
pub const MAX_SPEED: f32 = 3.0;

/// Changes the speed without changing the pitch.
///
/// The signal is played unchanged in short segments. After each one, playback
/// jumps a bit ahead or back to where the signal is most similar to what would
/// have come next, with a crossfade between the two. At normal speed there is
/// nothing to skip or repeat, so the signal bypasses this completely.
pub(super) struct Tempo {
    speed: f32,
    /// Input that is still needed, up to `written`.
    buffer: Box<[[f32; 2]]>,
    written: usize,
    /// Index of the next frame to play.
    read: usize,
    /// The frame that would be due if the input were played evenly at `speed`.
    /// The segments are placed around it, so playback never gets far from it.
    due: f64,
    /// Frames to play until the next jump.
    run: usize,
    /// The crossfade of the last jump, while it is running.
    fade: Option<Fade>,
    rate: usize,
    /// Length of a crossfade in frames.
    overlap: usize,
    /// Maximum distance between the ideal position and the best match.
    reach: usize,
    /// Number of frames that are combined into one for the coarse search.
    step: usize,
    /// The frames to be continued and the candidates. Each value combines both
    /// channels of `step` frames.
    wanted: Box<[f32]>,
    offered: Box<[f32]>,
}

#[derive(Clone, Copy)]
struct Fade {
    /// The next frame at the old position.
    read: usize,
    done: usize,
    /// Similarity of the two sides, which determines how loud their sum is.
    likeness: f32,
}

impl Tempo {
    pub fn new(rate: u32) -> Self {
        let rate = rate as usize;
        // Twice the reach covers a full period of anything above 50 Hz.
        let (overlap, reach) = (rate / 100, rate / 100);
        let step = (rate / 12_000).max(1);
        Self {
            speed: 1.0,
            buffer: vec![[0.0; 2]; rate * 2 / 5].into(),
            written: 0,
            read: 0,
            due: 0.0,
            run: 0,
            fade: None,
            rate,
            overlap,
            reach,
            step,
            wanted: vec![0.0; overlap / step].into(),
            offered: vec![0.0; (2 * reach + overlap) / step].into(),
        }
    }

    /// Whether the signal can bypass this.
    pub fn is_idle(&self) -> bool {
        self.speed == 1.0 && self.fade.is_none() && self.read == self.written
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) {
        if speed == self.speed {
            return;
        }
        if self.is_idle() {
            (self.written, self.read, self.due) = (0, 0, 0.0);
            self.run = usize::MAX;
        }
        self.speed = speed;
        self.run = if speed == 1.0 {
            usize::MAX
        } else {
            self.run.min(self.stretch() - self.overlap)
        };
    }

    /// Returns the number of frames that were written and are not due yet.
    pub fn pending(&self) -> f64 {
        (self.written as f64 - self.due).max(0.0)
    }

    /// Returns the maximum number of input frames needed for this much output.
    pub fn intake(&self, frames: usize) -> usize {
        if self.is_idle() {
            frames
        } else {
            (frames as f32 * self.speed) as usize + self.rate / 5
        }
    }

    /// Returns the number of input frames that `read` needs to continue.
    pub fn missing(&self) -> usize {
        let needed = if self.fade.is_some() {
            // All of its input was available when the fade began.
            0
        } else if self.run == 0 {
            let last = self.first_choice() + 2 * (self.reach + self.step);
            last.max(self.read) + self.overlap
        } else if self.read == self.written {
            self.read + self.run.min(BLOCK)
        } else {
            0
        };
        needed.saturating_sub(self.written)
    }

    /// Adds input. Must only be called if some is missing.
    pub fn write(&mut self, frames: &[f32]) {
        let (frames, _) = frames.as_chunks::<2>();
        if self.written + frames.len() > self.buffer.len() {
            // A jump back never goes further than this.
            let oldest = (self.due as usize).saturating_sub(self.rate / 20);
            let keep = self.read.min(oldest);
            self.buffer.copy_within(keep..self.written, 0);
            self.written -= keep;
            self.read -= keep;
            self.due -= keep as f64;
        }
        self.buffer[self.written..self.written + frames.len()].copy_from_slice(frames);
        self.written += frames.len();
    }

    /// Outputs as many frames as possible and returns their number. Must not be
    /// called while input is missing.
    pub fn read(&mut self, out: &mut [f32]) -> usize {
        if self.run == 0 && self.fade.is_none() {
            self.jump();
        }
        let (out, _) = out.as_chunks_mut::<2>();
        let frames = if let Some(fade) = &mut self.fade {
            let frames = out.len().min(self.overlap - fade.done);
            let old = &self.buffer[fade.read..fade.read + frames];
            let new = &self.buffer[self.read..self.read + frames];
            for ((out, old), new) in out.iter_mut().zip(old).zip(new) {
                let b = (fade.done as f32 + 0.5) / self.overlap as f32;
                let a = 1.0 - b;
                // Keeps the level of either side alone, however similar they are.
                let level = (a * a + b * b + 2.0 * a * b * fade.likeness).sqrt();
                let (a, b) = (a / level, b / level);
                *out = [a * old[0] + b * new[0], a * old[1] + b * new[1]];
                fade.done += 1;
            }
            fade.read += frames;
            if fade.done == self.overlap {
                self.fade = None;
            }
            frames
        } else {
            let frames = out.len().min(self.run).min(self.written - self.read);
            out[..frames].copy_from_slice(&self.buffer[self.read..self.read + frames]);
            self.run -= if self.speed == 1.0 { 0 } else { frames };
            frames
        };
        self.read += frames;
        self.due = if self.speed == 1.0 {
            self.read as f64
        } else {
            self.due + frames as f64 * f64::from(self.speed)
        };
        frames
    }

    /// Returns the number of frames between two jumps. At low speeds, a long
    /// segment sounds less like an echo. At high speeds, a short one skips less
    /// at once.
    fn stretch(&self) -> usize {
        let seconds = (0.07 - 0.02 * self.speed).max(0.03);
        (seconds * self.rate as f32) as usize
    }

    /// Returns the first position where the next segment could start. The middle
    /// of the segment should be on time.
    fn first_choice(&self) -> usize {
        let ahead = self.stretch() as f64 * (f64::from(self.speed) - 1.0) / 2.0;
        ((self.due + ahead) as usize).saturating_sub(self.reach)
    }

    /// Jumps to the position with the best match.
    fn jump(&mut self) {
        let (to, likeness) = self.best_match();
        self.run = self.stretch();
        if to != self.read {
            self.run -= self.overlap;
            self.fade = Some(Fade {
                read: self.read,
                done: 0,
                likeness,
            });
            self.read = to;
        }
    }

    /// Returns the position where the signal is most similar to what comes next,
    /// and the similarity.
    fn best_match(&mut self) -> (usize, f32) {
        let first = self.first_choice();
        // A coarse search over the whole range, then an exact one around the best
        // match.
        gather(&self.buffer[self.read..], self.step, &mut self.wanted);
        gather(&self.buffer[first..], self.step, &mut self.offered);
        let length = self.wanted.len();
        let mut best = (first + self.reach, 0.0);
        for (index, offer) in self.offered.windows(length).enumerate() {
            let likeness = compare(self.wanted.iter().zip(offer).map(|(a, b)| (*a, *b)));
            if likeness > best.1 {
                best = (first + index * self.step, likeness);
            }
        }

        let wanted = &self.buffer[self.read..self.read + self.overlap];
        // The best match may be just outside the range.
        let around = best.0.saturating_sub(self.step)..=best.0 + self.step;
        best.1 = 0.0;
        for place in around {
            let offer = &self.buffer[place..place + self.overlap];
            let likeness = compare(
                wanted
                    .iter()
                    .zip(offer)
                    .map(|(a, b)| (a[0] + a[1], b[0] + b[1])),
            );
            if likeness > best.1 {
                best = (place, likeness);
            }
        }
        best
    }
}

/// Adds up both channels of `step` frames for each value in `out`.
fn gather(frames: &[[f32; 2]], step: usize, out: &mut [f32]) {
    for (out, frames) in out.iter_mut().zip(frames.chunks_exact(step)) {
        *out = frames.iter().map(|frame| frame[0] + frame[1]).sum();
    }
}

/// Returns the similarity from 0 (nothing in common) to 1 (identical). The level
/// counts as well: after a sound has ended, no part of that sound is a match.
fn compare(pairs: impl Iterator<Item = (f32, f32)>) -> f32 {
    let (ab, both) = pairs.fold((0.0, 0.0), |(ab, both), (a, b)| {
        (ab + a * b, both + a * a + b * b)
    });
    if both > 1e-9 {
        (2.0 * ab / both).clamp(0.0, 1.0)
    } else {
        1.0
    }
}
