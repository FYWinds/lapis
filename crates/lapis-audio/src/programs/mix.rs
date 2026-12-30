//! Tells programs that play sound from those that only record it.
//!
//! A program that records what a device plays has a session on that device, like
//! one that plays, and Windows does not say which of the two it is. But the peak
//! of its session is the peak of everything that is played, including the music,
//! at the volume of the device. So it is always the same fraction of the peak of
//! the device, which is measured before that volume. For a program that plays,
//! the fraction changes all the time as long as the music plays, too.
//!
//! A program that does both has the higher of the two peaks.

/// Peaks below this, about -54 dB, are not audible next to music. Some programs
/// keep a stream open and send noise.
const AUDIBLE: f32 = 0.002;
/// Fractions of lower peaks are not compared.
const FLOOR: f32 = 1e-4;
/// The relative difference up to which two values are the same.
const SAME: f32 = 0.003;
/// How often in a row the fraction has to be the same. Takes less time than a
/// sound has to last to count.
const PROOF: u8 = 5;
/// The music must have at least this share of the peak of the device. Otherwise,
/// it hardly changes the fraction of the others.
const SHARE: f32 = 0.02;

/// Everything that a device plays.
#[derive(Default)]
pub(super) struct Mix {
    total: f32,
    music: f32,
    /// The sum of what plays, without what is only recorded.
    known: f32,
    /// The number of sessions in `known`.
    sources: u32,
    has_copies: bool,
    volume: f32,
    /// The number of checks for which a change of the volume may still have an
    /// effect.
    settles: u8,
    /// How often in a row a single source had exactly the peak of the device.
    /// This is not the case with effects that change the sound of the device.
    adds_up: u8,
}

/// What is known about a session of another program.
#[derive(Default)]
pub(super) struct Level {
    peak: f32,
    /// The volume of the session. 0 if it is muted.
    volume: f32,
    /// The fraction of the peak of the device, and how often it was the same.
    fraction: f32,
    times: u8,
    /// The fraction while the program only records.
    recorded: Option<f32>,
    is_copy: bool,
}

impl Mix {
    /// Starts a check with the peak of the device, that of the music, and the
    /// volume of the device. Then call [`add`](Self::add) for all other sessions.
    pub fn start(&mut self, total: f32, music: f32, volume: f32) {
        self.settles = if volume == self.volume {
            self.settles.saturating_sub(1)
        } else {
            2
        };
        *self = Self {
            total,
            music,
            known: music,
            sources: u32::from(music >= FLOOR),
            has_copies: false,
            volume,
            ..*self
        };
    }

    pub fn add(&mut self, level: &mut Level, peak: f32, volume: f32) {
        let is_shifted = self.settles > 0 || volume != level.volume;
        (level.peak, level.volume, level.is_copy) = (peak, volume, false);
        if peak >= FLOOR && self.total >= FLOOR {
            let fraction = peak / self.total;
            if !is_same(fraction, level.fraction) {
                level.times = 0;
            } else if self.music >= SHARE * self.total {
                level.times = level.times.saturating_add(1);
            }
            level.fraction = fraction;
            if level.times >= PROOF || is_shifted && level.recorded.is_some() {
                level.recorded = Some(fraction);
            }
            level.is_copy = level.recorded.is_some_and(|it| is_same(fraction, it));
        }
        if level.is_copy {
            self.has_copies = true;
        } else {
            self.known += level.output();
            self.sources += u32::from(level.output() >= FLOOR);
        }
    }

    /// Must be called when all sessions were added.
    pub fn finish(&mut self) {
        if self.sources == 1 {
            if is_same(self.total, self.known) {
                self.adds_up = self.adds_up.saturating_add(1);
            } else if !self.has_copies {
                self.adds_up = 0;
            }
        }
    }

    /// Whether a program can be heard, as opposed to a recording of the others.
    pub fn is_audible(&self, level: &Level) -> bool {
        // If the others cannot be as loud as the device, a program that records
        // must also play something itself. Effects can make them a lot louder.
        let most = if self.adds_up >= 3 { 1.05 } else { 4.0 };
        level.output() >= AUDIBLE && (!level.is_copy || self.total > most * self.known)
    }
}

impl Level {
    /// Whether the program has recorded the device.
    pub fn is_recorder(&self) -> bool {
        self.recorded.is_some()
    }

    fn output(&self) -> f32 {
        self.peak * self.volume
    }
}

fn is_same(one: f32, other: f32) -> bool {
    (one - other).abs() <= SAME * other
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::programs::{Detector, Program};

    /// A device that plays music, a video and the voices of a program that also
    /// records the device. What they play is random.
    struct Device {
        music: f32,
        video: f32,
        voice: f32,
        volume: f32,
        /// What the effects of the device do with a peak.
        effect: fn(f32) -> f32,
        seed: u32,
        mix: Mix,
        levels: [Level; 2],
        detector: Detector,
        now: Instant,
    }

    impl Device {
        fn new(volume: f32) -> Self {
            Self {
                music: 0.8,
                video: 0.0,
                voice: 0.0,
                volume,
                effect: |peak| peak,
                seed: 1,
                mix: Mix::default(),
                levels: Default::default(),
                detector: Detector::default(),
                now: Instant::now(),
            }
        }

        /// From -1 to 1.
        fn random(&mut self) -> f32 {
            self.seed = self
                .seed
                .wrapping_mul(1_664_525)
                .wrapping_add(1_013_904_223);
            (self.seed >> 8) as f32 / (1 << 23) as f32 - 1.0
        }

        fn check(&mut self) {
            let sources = [self.music, self.video, self.voice];
            let loudness = sources.map(|level| level * (0.7 + 0.3 * self.random()));
            let (mut peaks, mut total) = ([0f32; 3], 0f32);
            for _ in 0..64 {
                let samples = loudness.map(|level| level * self.random());
                for (peak, sample) in peaks.iter_mut().zip(samples) {
                    *peak = peak.max(sample.abs());
                }
                total = total.max(samples.iter().sum::<f32>().abs());
            }
            let total = (self.effect)(total);
            let [music, video, voice] = peaks;
            self.mix.start(total, music, self.volume);
            let peaks = [video, voice.max(total * self.volume)];
            for (level, peak) in self.levels.iter_mut().zip(peaks) {
                self.mix.add(level, peak, 1.0);
            }
            self.mix.finish();
            self.now += Duration::from_millis(200);
            self.detector.expire(self.now);
            for (level, name) in self.levels.iter().zip(["video", "recorder"]) {
                if self.mix.is_audible(level) {
                    let (file, name) = (name.into(), name.into());
                    self.detector.hear(&Program { file, name }, self.now);
                }
            }
        }

        /// Checks for some time. Returns what was reported at the end.
        fn play(&mut self, seconds: u32) -> Option<String> {
            (0..seconds * 5).for_each(|_| self.check());
            self.program()
        }

        fn program(&self) -> Option<String> {
            let program = self.detector.program();
            program.map(|program| program.name.to_string())
        }

        #[track_caller]
        fn stays_unnoticed(&mut self, seconds: u32) {
            for _ in 0..seconds * 5 {
                self.check();
                assert_eq!(self.program(), None, "at volume {}", self.volume);
            }
        }
    }

    const VOLUMES: [f32; 3] = [0.05, 0.5, 1.0];

    #[test]
    fn a_program_that_records_the_music_does_not_count() {
        let effects: [fn(f32) -> f32; 2] = [|peak| peak, |peak| 1.5 * peak.powf(0.8)];
        for effect in effects {
            for volume in VOLUMES {
                let mut device = Device::new(volume);
                device.effect = effect;
                device.stays_unnoticed(60);
                // The music is lowered, or the user changes the volume slowly.
                device.music = 0.16;
                device.stays_unnoticed(60);
                for _ in 0..25 {
                    device.volume *= 0.97;
                    device.check();
                    assert_eq!(device.program(), None);
                }
                device.music = 0.0;
                device.stays_unnoticed(5);
                device.music = 0.8;
                device.stays_unnoticed(60);
            }
        }
    }

    #[test]
    fn a_program_that_plays_counts_beside_a_recorder() {
        for volume in VOLUMES {
            for video in [0.05, 0.8] {
                let mut device = Device::new(volume);
                device.stays_unnoticed(5);
                device.video = video;
                assert_eq!(device.play(4).as_deref(), Some("video"));
                // While the music is lowered and paused.
                for music in [0.16, 0.0] {
                    device.music = music;
                    for _ in 0..60 {
                        assert_eq!(device.play(1).as_deref(), Some("video"));
                    }
                }
                // The recorder does not count either.
                device.detector.ignore(["video".into()].into());
                device.stays_unnoticed(30);
                device.music = 0.8;
                device.stays_unnoticed(30);
                device.detector.ignore(["other".into()].into());
                assert_eq!(device.play(1).as_deref(), Some("video"));
                device.video = 0.0;
                assert_eq!(device.play(4), None);
            }
        }
    }

    #[test]
    fn a_recorder_that_also_plays_counts_while_it_does() {
        for volume in VOLUMES {
            let mut device = Device::new(volume);
            device.stays_unnoticed(20);
            for _ in 0..3 {
                device.voice = 0.6;
                let reported = device.play(6);
                assert_eq!(reported.as_deref(), Some("recorder"), "at volume {volume}");
                for music in [0.16, 0.0] {
                    device.music = music;
                    for _ in 0..30 {
                        assert_eq!(device.play(1).as_deref(), Some("recorder"));
                    }
                }
                device.voice = 0.0;
                assert_eq!(device.play(4), None);
                device.music = 0.8;
                device.stays_unnoticed(20);
            }
        }
    }
}
