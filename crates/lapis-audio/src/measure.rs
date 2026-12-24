//! Determines the format and the loudness of a file without playing it.

use std::{
    panic::{self, AssertUnwindSafe},
    sync::Arc,
};

use ebur128::{EbuR128, Mode};

use crate::{ByteSource, Error, Format, Part, Result, decode::Decoder, source::SourceReader};

/// Values per second in `Measurement::course`.
const STEPS: usize = 10;
/// Length of the window for short-term loudness, in steps.
const SHORT_TERM: usize = 3 * STEPS;
/// Files are measured after they are mixed down to stereo.
const CHANNELS: usize = 2;

/// The loudness of a recording as defined by EBU R 128.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// The integrated loudness of the whole recording, in LUFS.
    pub integrated: f32,
    /// The sample peak, where 1 is full scale.
    pub peak: f32,
    /// The true peak: the highest point of the signal that the samples
    /// represent, which can be between two samples.
    pub true_peak: f32,
    /// The short-term loudness every tenth of a second, in LUFS. Each value
    /// covers the previous three seconds, with silence before the start of the
    /// recording. Minus infinity if there is no sound in that time.
    pub course: Vec<f32>,
}

/// The result of [`measure`].
#[derive(Debug, Clone, PartialEq)]
pub enum Measured {
    Sound(Measurement),
    /// The recording is too quiet or too short to measure.
    Nothing,
    /// `go_on` returned false.
    Stopped,
}

/// Measures the loudness of a recording as it is played: mixed down to stereo,
/// and without encoder delay and padding.
///
/// Decodes the whole recording on the calling thread, and stops if a regular
/// call of `go_on` returns false. There are no such calls while the source has
/// no data, so it should already have all of its bytes.
pub fn measure(
    source: Arc<dyn ByteSource>,
    part: Part,
    go_on: impl FnMut() -> bool,
) -> Result<Measured> {
    guarded(|| run(source, part, go_on))
}

/// Detects the format of a file from its beginning. Blocks until that part is
/// available.
pub fn probe(source: Arc<dyn ByteSource>) -> Result<Format> {
    guarded(|| Ok(open(source)?.format().clone()))
}

/// Catches panics, as during playback: the decoders are third-party code, and
/// the files are untrusted.
fn guarded<T>(work: impl FnOnce() -> Result<T>) -> Result<T> {
    panic::catch_unwind(AssertUnwindSafe(work))
        .unwrap_or_else(|_| Err(Error::Damaged("the decoder crashed".into())))
}

fn open(source: Arc<dyn ByteSource>) -> Result<Decoder> {
    Decoder::open(SourceReader::new(source, Arc::default()))
}

fn run(
    source: Arc<dyn ByteSource>,
    part: Part,
    mut go_on: impl FnMut() -> bool,
) -> Result<Measured> {
    let mut decoder = open(source)?;
    if part != Part::default() {
        decoder.cut(part)?;
    }
    let rate = decoder.format().sample_rate;
    let failure = |error: ebur128::Error| Error::Damaged(error.to_string().into());
    let mode = Mode::I | Mode::TRUE_PEAK;
    let mut meter = EbuR128::new(CHANNELS as u32, rate, mode).map_err(failure)?;

    let step = CHANNELS * (rate as usize / STEPS);
    let mut samples = Vec::new();
    let mut energies = Vec::new();
    loop {
        if !go_on() {
            return Ok(Measured::Stopped);
        }
        let more = decoder.read(&mut samples)?;
        let mut steps = samples.chunks_exact(step);
        for part in &mut steps {
            meter.add_frames_f32(part).map_err(failure)?;
            let loudness = meter.loudness_window(1000 / STEPS as u32);
            energies.push(energy(loudness.map_err(failure)?));
        }
        let rest = steps.remainder().len();
        if !more {
            let rest = &samples[samples.len() - rest..];
            meter.add_frames_f32(rest).map_err(failure)?;
            break;
        }
        samples.drain(..samples.len() - rest);
    }

    let integrated = meter.loudness_global().map_err(failure)?;
    if !integrated.is_finite() {
        return Ok(Measured::Nothing);
    }
    let highest = |peak: fn(&EbuR128, u32) -> Result<f64, ebur128::Error>| {
        let peaks = (0..CHANNELS as u32).map(|channel| peak(&meter, channel));
        let highest = peaks.reduce(|one, other| Ok(one?.max(other?)));
        highest.unwrap_or(Ok(0.0)).map_err(failure)
    };
    Ok(Measured::Sound(Measurement {
        integrated: integrated as f32,
        peak: highest(EbuR128::sample_peak)? as f32,
        true_peak: highest(EbuR128::true_peak)? as f32,
        course: course(&energies),
    }))
}

/// Loudness values cannot be averaged directly, but energies can.
fn energy(loudness: f64) -> f64 {
    10f64.powf((loudness + 0.691) / 10.0)
}

fn course(energies: &[f64]) -> Vec<f32> {
    let moment = |end: usize| {
        let window = &energies[(end + 1).saturating_sub(SHORT_TERM)..=end];
        let mean = window.iter().sum::<f64>() / SHORT_TERM as f64;
        (10.0 * mean.log10() - 0.691) as f32
    };
    (0..energies.len()).map(moment).collect()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::testing::{Memory, tone, wav};

    const RATE: u32 = 48_000;

    #[test]
    fn a_part_is_measured_on_its_own() {
        // By definition, the loudness of a 997 Hz tone in both channels.
        let level = |amplitude: f64| (20.0 * amplitude.log10()) as f32;
        let mut samples = tone(997.0, RATE, 0.5, 0, 2 * RATE as usize);
        samples.extend(tone(997.0, RATE, 0.05, 0, 4 * RATE as usize));
        let part = Part {
            start: Duration::from_secs(2),
            end: None,
        };
        let measured = measure(Memory::complete(wav(RATE, &samples)), part, || true);
        let Ok(Measured::Sound(quiet)) = measured else {
            panic!("{measured:?}");
        };
        assert!((quiet.integrated - level(0.05)).abs() < 0.05, "{quiet:?}");
        assert!((quiet.peak - 0.05).abs() < 1e-3, "{quiet:?}");
        // Half of the three seconds are before the start.
        assert!((quiet.course[14] - (level(0.05) - 3.01)).abs() < 0.1);
    }

    #[test]
    fn it_says_nothing_about_silence_and_ends_when_it_is_told_to() {
        let silence = Memory::complete(wav(RATE, &vec![0.0; 2 * RATE as usize]));
        let measured = |go_on| measure(silence.clone(), Part::default(), || go_on);
        assert_eq!(measured(true).unwrap(), Measured::Nothing);
        assert_eq!(measured(false).unwrap(), Measured::Stopped);
    }
}
