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
    use super::*;
    use crate::testing::{db, fit, left, tone};

    fn convert(from: u32, to: u32, parts: &[&[f32]]) -> Vec<f32> {
        let mut resampler = Resampler::new(from, to);
        let mut out = Vec::new();
        for part in parts {
            resampler.push(part, &mut out);
        }
        resampler.finish(&mut out);
        out
    }

    #[test]
    fn tones_keep_their_pitch_place_and_length() {
        for (from, to) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (192_000, 48_000),
            (96_000, 44_100),
            (44_100, 192_000),
            (44_100, 16_000),
            (48_000, 48_000),
        ] {
            let frames = from as usize / 2 + 7;
            for pitch in [50.0, 1000.0, 7000.0, 0.45 * f64::from(from.min(to))] {
                let input = tone(pitch, from, 0.5, 0, frames);
                let output = left(&convert(from, to, &[&input]));
                let expected = (frames as f64 * f64::from(to) / f64::from(from)).round();
                assert_eq!(output.len(), expected as usize);

                let edge = to as usize / 20;
                let found = fit(&output[edge..output.len() - edge], pitch, to);
                let step = std::f64::consts::TAU * pitch / f64::from(to);
                let late = (step * edge as f64 - found.phase + 1.0)
                    .rem_euclid(std::f64::consts::TAU)
                    - 1.0;
                let clean = db(found.amplitude / 2f64.sqrt() / found.rest);
                println!(
                    "{from} to {to}, {pitch} Hz: {:+.4} dB, late by {:.4}, noise at -{clean:.0} dB",
                    db(found.amplitude / 0.5),
                    late / step
                );
                assert!((late / step).abs() < 0.01, "{from} to {to}, {pitch} Hz");
                assert!(db(found.amplitude / 0.5).abs() < 0.01);
                assert!(clean > 100.0);
            }
        }
    }

    #[test]
    fn what_the_new_rate_cannot_hold_is_filtered_out() {
        let input = tone(30_000.0, 96_000, 0.5, 0, 48_000);
        let output = left(&convert(96_000, 44_100, &[&input]));
        let middle = &output[2000..output.len() - 2000];
        assert!(db(crate::testing::rms(middle)) < -100.0);
    }

    #[test]
    fn the_size_of_the_pieces_does_not_matter() {
        let input = tone(1000.0, 44_100, 0.5, 0, 20_000);
        let whole = convert(44_100, 48_000, &[&input]);
        let pieces: Vec<&[f32]> = input.chunks(2 * 577).collect();
        assert_eq!(convert(44_100, 48_000, &pieces), whole);
    }
}
