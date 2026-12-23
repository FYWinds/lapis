use rubato::{
    Fft, FixedSync, Indexing, Resampler as _, WindowFunction,
    audioadapter_buffers::direct::InterleavedSlice,
};

/// Length of the filter in frames of the lower rate, roughly: long enough to leave
/// all of the audible range alone when going from or to 44.1 kHz.
const CHUNK: usize = 1024;

/// Turns stereo samples of one rate into another, without a delay and with
/// exactly as many samples as the length calls for.
///
/// It can be handed on from one track to the next: samples pushed one after
/// the other come out as one continuous signal, whichever file they are from.
pub(crate) struct Resampler {
    from: u32,
    to: u32,
    /// Missing when there is nothing to convert.
    fft: Option<Fft<f32>>,
    /// Input that does not fill a chunk yet.
    input: Vec<f32>,
    chunk: Vec<f32>,
    /// Frames the filter still puts before the first real one.
    delay: usize,
    taken: u64,
    given: u64,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let fft = (from != to).then(|| {
            let (from, to) = (from as usize, to as usize);
            // In the smallest unit both rates can be cut into, and an even number
            // of them: the middle of an odd filter is half a frame off.
            let unit = from / gcd(from, to);
            let size = (CHUNK * from).div_ceil(to).max(CHUNK);
            let chunk = size.div_ceil(unit).next_multiple_of(2) * unit;
            let window = WindowFunction::BlackmanHarris2;
            Fft::new_custom(from, to, chunk, 1, 2, window, FixedSync::Both)
                .expect("rates and sizes are not zero")
        });
        let (delay, chunk) = fft
            .as_ref()
            .map_or((0, 0), |fft| (fft.output_delay(), fft.output_frames_max()));
        Self {
            from,
            to,
            fft,
            input: Vec::new(),
            chunk: vec![0.0; 2 * chunk],
            delay,
            taken: 0,
            given: 0,
        }
    }

    pub fn source_rate(&self) -> u32 {
        self.from
    }

    /// Frames of output that `frames` more frames of input will lead to,
    /// counting the ones already owed.
    pub fn yields(&self, frames: u64) -> u64 {
        let total = u128::from(self.taken + frames) * u128::from(self.to);
        let total = (total + u128::from(self.from / 2)) / u128::from(self.from);
        (total as u64).saturating_sub(self.given)
    }

    /// Appends what comes out of `samples` to `out`.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<f32>) {
        self.taken += samples.len() as u64 / 2;
        let Some(fft) = &mut self.fft else {
            self.given = self.taken;
            out.extend_from_slice(samples);
            return;
        };
        self.input.extend_from_slice(samples);
        let size = 2 * fft.input_frames_next();
        let whole = self.input.len() - self.input.len() % size;
        for start in (0..whole).step_by(size) {
            let start = start..start + size;
            self.given += convert(
                fft,
                &self.input[start],
                None,
                &mut self.chunk,
                &mut self.delay,
                u64::MAX,
                out,
            );
        }
        self.input.drain(..whole);
    }

    /// Appends the rest: what is still in the filter.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let mut owed = self.yields(0);
        let Some(fft) = &mut self.fft else {
            return;
        };
        let frames = fft.input_frames_next();
        let mut rest = self.input.len() / 2;
        self.input.resize(2 * frames, 0.0);
        while owed > 0 {
            let given = convert(
                fft,
                &self.input,
                Some(rest),
                &mut self.chunk,
                &mut self.delay,
                owed,
                out,
            );
            self.given += given;
            owed -= given;
            rest = 0;
        }
        self.input.clear();
    }
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

/// Converts one chunk, of which only the first `partial` frames count, and
/// appends at most `limit` frames.
fn convert(
    fft: &mut Fft<f32>,
    input: &[f32],
    partial: Option<usize>,
    chunk: &mut [f32],
    delay: &mut usize,
    limit: u64,
    out: &mut Vec<f32>,
) -> u64 {
    const FITS: &str = "buffers are as large as the resampler asked for";
    let input = InterleavedSlice::new(input, 2, input.len() / 2).expect(FITS);
    let frames = chunk.len() / 2;
    let mut output = InterleavedSlice::new_mut(chunk, 2, frames).expect(FITS);
    let mut indexing = Indexing::new();
    if let Some(partial) = partial {
        indexing = indexing.partial_len(partial);
    }
    let (_, frames) = fft
        .process_into_buffer(&input, &mut output, Some(&indexing))
        .expect(FITS);
    let skipped = frames.min(*delay);
    *delay -= skipped;
    let frames = (frames - skipped).min(usize::try_from(limit).unwrap_or(usize::MAX));
    out.extend_from_slice(&chunk[2 * skipped..2 * (skipped + frames)]);
    frames as u64
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;
    use crate::testing::{db, fit, left, tone};

    #[test]
    fn tones_keep_their_pitch_place_and_length() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (96_000, 44_100)] {
            let frames = from as usize / 2 + 7;
            // Up to where hearing ends.
            for pitch in [1000.0, 20_000.0] {
                let mut resampler = Resampler::new(from, to);
                let mut output = Vec::new();
                for piece in tone(pitch, from, 0.5, 0, frames).chunks(2 * 577) {
                    resampler.push(piece, &mut output);
                }
                resampler.finish(&mut output);
                let output = left(&output);
                let expected = (frames as f64 * f64::from(to) / f64::from(from)).round();
                assert_eq!(output.len(), expected as usize);

                let edge = to as usize / 20;
                let found = fit(&output[edge..output.len() - edge], pitch, to);
                let step = TAU * pitch / f64::from(to);
                let late = (step * edge as f64 - found.phase + 1.0).rem_euclid(TAU) - 1.0;
                let what = format!("{from} to {to}, {pitch} Hz: {found:?}");
                assert!((late / step).abs() < 0.01, "{what}");
                assert!(db(found.amplitude / 0.5).abs() < 0.01, "{what}");
                assert!(db(found.rest / found.amplitude) < -100.0, "{what}");
            }
        }
    }
}
