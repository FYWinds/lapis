//! What a file is and how loud, found out without playing it.

use std::{
    panic::{self, AssertUnwindSafe},
    sync::Arc,
};

use ebur128::{EbuR128, Mode};

use crate::{ByteSource, Error, Format, Part, Result, decode::Decoder, source::SourceReader};

/// Parts of a second that the course goes by.
const STEPS: usize = 10;
/// How many of them the loudness at one moment is about.
const SHORT_TERM: usize = 3 * STEPS;
/// The stereo that is heard.
const CHANNELS: usize = 2;

/// The loudness of a recording as defined by EBU R 128.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// Of all of it, in LUFS.
    pub integrated: f32,
    /// The highest sample, where 1 is full scale.
    pub peak: f32,
    /// The highest point of the sound that the samples stand for, which can be
    /// between two of them.
    pub true_peak: f32,
    /// The short-term loudness every tenth of a second, in LUFS: that of the
    /// three seconds before. Before the beginning is silence. Minus infinity
    /// where nothing is heard.
    pub course: Vec<f32>,
}

/// What came of [`measure`].
#[derive(Debug, Clone, PartialEq)]
pub enum Measured {
    Sound(Measurement),
    /// Too quiet or too short to say.
    Nothing,
    /// It was told not to go on.
    Stopped,
}

/// Measures a recording as it is played: mixed down to stereo, and with nothing
/// of what only an encoder has added.
///
/// Decodes all of it while the caller waits, and asks now and then whether to
/// `go_on`. It cannot ask while the source has nothing to give, so that should
/// have all of its bytes.
pub fn measure(
    source: Arc<dyn ByteSource>,
    part: Part,
    go_on: impl FnMut() -> bool,
) -> Result<Measured> {
    guarded(|| run(source, part, go_on))
}

/// What a file is, going by its beginning. Waits until that is there.
pub fn probe(source: Arc<dyn ByteSource>) -> Result<Format> {
    guarded(|| Ok(open(source)?.format().clone()))
}

/// As when playing: the decoders are not ours, and files come from anywhere.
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

/// Loudness cannot be averaged, but this can.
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
        // How loud a 997 Hz tone in both channels is by definition.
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
        // Half of the three seconds were before the beginning.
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
