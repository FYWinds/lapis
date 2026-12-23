use std::f32::consts::{PI, SQRT_2};

use super::fade::Ramp;

pub const BANDS: usize = 10;
/// Centres of the bands in Hz, an octave apart.
pub const BAND_FREQUENCIES: [f32; BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// The most a band can be turned up or down, in dB.
pub const MAX_BAND_GAIN: f32 = 12.0;

/// One octave wide. Neighbours still reach into each other; see [`Tuning`].
const Q: f32 = SQRT_2;
/// Rounds after which the curve goes through what was set, within a thousandth
/// of a decibel. Each takes away half of what is wrong.
const ROUNDS: u32 = 30;
/// How far up a band can be, as part of the sample rate.
const HIGHEST: f32 = 0.45;

/// Settings of the equalizer, in dB. Flat by default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Equalizer {
    /// What becomes of the sound at the frequencies of the bands.
    pub gains: [f32; BANDS],
    /// Applied to everything, to make room for bands that are turned up.
    pub preamp: f32,
}

/// The same for the filters at one sample rate. Every bell adds to its
/// neighbours, so that they need other gains than the ones that are to come out.
#[derive(Clone, Copy)]
pub(crate) struct Tuning {
    gains: [f32; BANDS],
    preamp: f32,
}

impl Tuning {
    /// Takes too long for the output thread.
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

/// The frequency as the filters need it. Zero for a band that is too high for
/// the sample rate.
fn prewarped(frequency: f32, rate: f32) -> f32 {
    if frequency < HIGHEST * rate {
        (PI * frequency / rate).tan()
    } else {
        0.0
    }
}

/// What a band with this gain does, in dB, at `x` times its own frequency.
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

/// A bell in the form of a state variable filter: it stays quiet while its gain
/// changes, and without gain it leaves the signal exactly as it is.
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
        // Square root of the amplitude: the filter applies it twice.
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
            // Frame by frame: larger steps can be heard.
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
        // In silence the state fades into numbers the processor is slow with, and
        // a damaged file may contain what is not a number at all.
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
