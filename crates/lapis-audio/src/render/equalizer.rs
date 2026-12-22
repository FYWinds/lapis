use std::f32::consts::{PI, SQRT_2};

use super::fade::Ramp;

pub const BANDS: usize = 10;
/// Centres of the bands in Hz, an octave apart.
pub const BAND_FREQUENCIES: [f32; BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];
/// The most a band can be turned up or down, in dB.
pub const MAX_BAND_GAIN: f32 = 12.0;

/// One octave wide, so that neighbours just meet.
const Q: f32 = SQRT_2;
/// Settings of the equalizer, in dB. Flat by default.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Equalizer {
    pub gains: [f32; BANDS],
    /// Applied to everything, to make room for bands that are turned up.
    pub preamp: f32,
}

pub(super) struct Filters {
    preamp: Ramp,
    bands: [Band; BANDS],
    glide: u32,
}

/// A bell in the form of a state variable filter: it stays quiet while its gain
/// changes, and without gain it leaves the signal exactly as it is.
struct Band {
    /// The frequency as the filter needs it. Zero for a band that is too high
    /// for the sample rate.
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
    pub fn new(rate: u32, settings: &Equalizer) -> Self {
        let mut filters = Self {
            preamp: Ramp::at(amplitude(settings.preamp)),
            bands: BAND_FREQUENCIES.map(|frequency| Band::new(frequency, rate as f32)),
            glide: 0,
        };
        filters.set(settings);
        filters.bands.iter_mut().for_each(Band::update);
        filters.glide = rate / 20;
        filters
    }

    pub fn set(&mut self, settings: &Equalizer) {
        self.preamp.go(amplitude(settings.preamp), self.glide);
        for (band, gain) in self.bands.iter_mut().zip(settings.gains) {
            let gain = gain.clamp(-MAX_BAND_GAIN, MAX_BAND_GAIN);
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
        let g = if frequency < 0.45 * rate {
            (PI * frequency / rate).tan()
        } else {
            0.0
        };
        Self {
            g,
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
