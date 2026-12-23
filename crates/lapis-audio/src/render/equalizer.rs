use std::f32::consts::{PI, SQRT_2};

use super::fade::Ramp;

pub const BANDS: usize = 10;
/// Center frequencies of the bands in Hz, an octave apart.
pub const BAND_FREQUENCIES: [f32; BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// Maximum boost or cut of a band, in dB.
pub const MAX_BAND_GAIN: f32 = 12.0;

/// One octave wide. Neighboring bands still overlap; see [`Tuning`].
const Q: f32 = SQRT_2;
/// Number of iterations after which the curve matches the settings within a
/// thousandth of a decibel. Each one halves the error.
const ROUNDS: u32 = 30;
/// Maximum frequency of a band, as a fraction of the sample rate.
const HIGHEST: f32 = 0.45;

/// Settings of the equalizer, in dB. Flat by default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Equalizer {
    /// The resulting gains at the center frequencies of the bands.
    pub gains: [f32; BANDS],
    /// Applied to the whole signal, to leave headroom for boosted bands.
    pub preamp: f32,
}

/// The gains of the filters at one sample rate. Every filter also affects the
/// neighboring bands, so these gains differ from the ones in [`Equalizer`].
#[derive(Clone, Copy)]
pub(crate) struct Tuning {
    gains: [f32; BANDS],
    preamp: f32,
}

impl Tuning {
    /// Too slow for the output thread.
    pub fn new(settings: &Equalizer, rate: u32) -> Self {
        let rate = rate as f32;
        let places = BAND_FREQUENCIES.map(|frequency| prewarped(frequency, rate));
        let wanted: [f32; BANDS] = std::array::from_fn(|band| match places[band] {
            0.0 => 0.0,
            _ => settings.gains[band].clamp(-MAX_BAND_GAIN, MAX_BAND_GAIN),
        });
        let mut gains = wanted;
        for _ in 0..ROUNDS {
            let now = gains;
            for ((gain, wanted), at) in gains.iter_mut().zip(wanted).zip(places) {
                if at > 0.0 {
                    let bells = now.iter().zip(places).filter(|(_, centre)| *centre > 0.0);
                    let sum: f32 = bells.map(|(gain, centre)| bell(*gain, at / centre)).sum();
                    *gain += (wanted - sum) / 2.0;
                }
            }
        }
        Self {
            gains,
            preamp: settings.preamp,
        }
    }
}

/// Returns the frequency as the filters need it, or zero for a band that is too
/// high for the sample rate.
fn prewarped(frequency: f32, rate: f32) -> f32 {
    if frequency < HIGHEST * rate {
        (PI * frequency / rate).tan()
    } else {
        0.0
    }
}

/// Returns the effect of a band with this gain, in dB, at `x` times its center
/// frequency.
fn bell(gain: f32, x: f32) -> f32 {
    let a = 10f32.powf(gain / 40.0);
    let side = (1.0 - x * x).powi(2);
    10.0 * ((side + (x * a / Q).powi(2)) / (side + (x / (a * Q)).powi(2))).log10()
}

pub(super) struct Filters {
    preamp: Ramp,
    bands: [Band; BANDS],
    glide: u32,
}

/// A bell filter, implemented as a state variable filter. It causes no noise
/// while its gain changes, and with a gain of zero it does not alter the signal.
struct Band {
    /// See [`prewarped`].
    g: f32,
    /// In dB.
    gain: Ramp,
    a1: f32,
    a2: f32,
    a3: f32,
    m: f32,
    state: [[f32; 2]; 2],
}

impl Filters {
    pub fn new(rate: u32, tuning: &Tuning) -> Self {
        let mut filters = Self {
            preamp: Ramp::at(amplitude(tuning.preamp)),
            bands: BAND_FREQUENCIES.map(|frequency| Band::new(frequency, rate as f32)),
            glide: 0,
        };
        filters.set(tuning);
        filters.bands.iter_mut().for_each(Band::update);
        filters.glide = rate / 20;
        filters
    }

    pub fn set(&mut self, tuning: &Tuning) {
        self.preamp.go(amplitude(tuning.preamp), self.glide);
        for (band, gain) in self.bands.iter_mut().zip(tuning.gains) {
            band.gain.go(gain, self.glide);
        }
    }

    pub fn process(&mut self, frames: &mut [f32]) {
        if self.preamp.left() > 0 || self.preamp.value() != 1.0 {
            for frame in frames.as_chunks_mut::<2>().0 {
                let gain = self.preamp.next();
                *frame = frame.map(|sample| sample * gain);
            }
        }
        for band in &mut self.bands {
            if band.g > 0.0 {
                band.process(frames);
            }
        }
    }
}

impl Band {
    fn new(frequency: f32, rate: f32) -> Self {
        Self {
            g: prewarped(frequency, rate),
            gain: Ramp::at(0.0),
            a1: 0.0,
            a2: 0.0,
            a3: 0.0,
            m: 0.0,
            state: [[0.0; 2]; 2],
        }
    }

    fn update(&mut self) {
        // Square root of the amplitude, because the filter applies it twice.
        let a = 10f32.powf(self.gain.value() / 40.0);
        let k = 1.0 / (Q * a);
        self.a1 = 1.0 / (1.0 + self.g * (self.g + k));
        self.a2 = self.g * self.a1;
        self.a3 = self.g * self.a2;
        self.m = k * (a * a - 1.0);
    }

    fn process(&mut self, frames: &mut [f32]) {
        if self.gain.left() == 0 && self.gain.value() == 0.0 {
            self.state = [[0.0; 2]; 2];
            return;
        }
        for frame in frames.as_chunks_mut::<2>().0 {
            // Updated for every frame, because larger steps are audible.
            if self.gain.left() > 0 {
                self.gain.next();
                self.update();
            }
            for (sample, [s1, s2]) in frame.iter_mut().zip(&mut self.state) {
                let v3 = *sample - *s2;
                let v1 = self.a1 * *s1 + self.a2 * v3;
                let v2 = *s2 + self.a2 * *s1 + self.a3 * v3;
                *s1 = 2.0 * v1 - *s1;
                *s2 = 2.0 * v2 - *s2;
                *sample += self.m * v1;
            }
        }
        // In silence, the state decays to denormal numbers, which are slow to
        // compute with. A damaged file may also contain NaN.
        for state in self.state.as_flattened_mut() {
            if !(1e-15..1e15).contains(&state.abs()) {
                *state = 0.0;
            }
        }
    }
}

pub(crate) fn amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}
