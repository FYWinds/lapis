use super::*;
use crate::testing::{db, fit, left, rms, tone};

const RATE: u32 = 48_000;

fn filters(settings: &Equalizer) -> Filters {
    Filters::new(RATE, &Tuning::new(settings, RATE))
}

/// Gain of the filters at a frequency, in dB, measured with a tone.
fn response(settings: &Equalizer, frequency: f64) -> f64 {
    let mut filters = filters(settings);
    // Long enough for the lowest band to settle.
    let mut samples = tone(frequency, RATE, 0.1, 0, 2 * RATE as usize);
    for block in samples.chunks_mut(2 * BLOCK) {
        filters.process(block);
    }
    let settled = &left(&samples)[RATE as usize..];
    db(fit(settled, frequency, RATE).amplitude / 0.1)
}

fn one_band(band: usize, gain: f32) -> Equalizer {
    let mut gains = [0.0; BANDS];
    gains[band] = gain;
    Equalizer { gains, preamp: 0.0 }
}

#[test]
fn every_band_changes_its_frequency_by_its_gain() {
    for (band, frequency) in BAND_FREQUENCIES.into_iter().enumerate() {
        let frequency = f64::from(frequency);
        let mut line = format!("{frequency:>5} Hz:");
        for gain in [12.0, 3.0, -12.0] {
            let settings = one_band(band, gain);
            let centre = response(&settings, frequency);
            let below = response(&settings, frequency / 2.0);
            let above = response(&settings, (frequency * 2.0).min(23_000.0));
            line += &format!("  {gain:+} dB: {below:+.2} [{centre:+.2}] {above:+.2}");
            assert!((centre - f64::from(gain)).abs() < 0.05, "{line}");
            assert!(below.abs() < 0.4 * f64::from(gain.abs()), "{line}");
            assert!(above.abs() < 0.4 * f64::from(gain.abs()), "{line}");
        }
        println!("{line}");
    }
    let preamp = Equalizer {
        gains: [0.0; BANDS],
        preamp: -6.0,
    };
    assert!((response(&preamp, 1000.0) + 6.0).abs() < 0.01);
}

/// What the filters do at some frequencies, in dB, from their answer to one
/// sample.
fn curve(settings: &Equalizer, rate: u32, frequencies: &[f64]) -> Vec<f64> {
    let mut filters = Filters::new(rate, &Tuning::new(settings, rate));
    // By then even the lowest band is still.
    let mut samples = vec![0.0; rate as usize];
    samples[0] = 1.0;
    filters.process(&mut samples);
    let samples = left(&samples);
    let at = |frequency: &f64| {
        let (sin, cos) = (std::f64::consts::TAU * frequency / f64::from(rate)).sin_cos();
        let (re, im) = samples.iter().rev().fold((0.0, 0.0), |(re, im), sample| {
            (re * cos + im * sin + sample, im * cos - re * sin)
        });
        db(f64::hypot(re, im))
    };
    frequencies.iter().map(at).collect()
}

#[test]
fn the_curve_goes_through_what_was_set_and_not_above_the_highest() {
    let up = MAX_BAND_GAIN;
    let shapes = [
        [7.0, 6.5, 5.0, 2.5, 0.5, 0.0, 0.0, 0.0, 0.5, 1.0],
        [-3.0, -2.5, -1.5, 1.0, 3.5, 4.5, 4.0, 2.5, 1.0, -0.5],
        [0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 2.0, 4.0, 5.5, 6.0],
        [2.0, 3.0, 3.5, 2.5, 1.0, 0.0, -1.0, -1.5, -2.0, -2.5],
        [5.0, 4.0, 2.5, 0.5, -1.5, -1.0, 1.5, 3.5, 4.5, 5.0],
        [6.0, 5.0, 2.0, 0.0, -2.0, 1.0, 0.5, 2.0, 4.5, 5.5],
        [3.5, 3.0, 2.0, 1.0, -0.5, -0.5, 0.0, 1.5, 3.0, 3.5],
        [-5.0, -4.0, -2.0, 0.0, 1.5, 2.0, 1.5, 0.0, -2.0, -4.0],
        [up; BANDS],
        [-up; BANDS],
        std::array::from_fn(|band| if band % 2 == 0 { up } else { -up }),
        std::array::from_fn(|band| if band % 2 == 0 { -up } else { up }),
    ];
    let sliders = BAND_FREQUENCIES.map(f64::from);
    for rate in [44_100, 96_000] {
        let steps = 400;
        let highest = 0.499 * f64::from(rate);
        let sweep = (0..=steps).map(|n| 15.0 * (highest / 15.0).powf(f64::from(n) / 400.0));
        let sweep: Vec<f64> = sweep.collect();
        for gains in shapes {
            let settings = Equalizer { gains, preamp: 0.0 };
            for (found, wanted) in curve(&settings, rate, &sliders).iter().zip(gains) {
                let off = found - f64::from(wanted);
                assert!(off.abs() < 0.05, "{gains:?} at {rate}: off by {off}");
            }
            let slider = gains.into_iter().fold(0.0, f32::max);
            let curve = curve(&settings, rate, &sweep);
            let over = curve.into_iter().fold(0.0, f64::max) - f64::from(slider);
            println!("{gains:?} at {rate}: {over:+.3} dB");
            assert!(over < 0.2, "{gains:?} at {rate}: {over} dB too high");
        }
    }
}

#[test]
fn a_flat_equalizer_changes_nothing() {
    let input = tone(1000.0, RATE, 0.7, 0, 5000);
    let mut output = input.clone();
    filters(&Equalizer::default()).process(&mut output);
    assert_eq!(input, output);

    // Not even after it was not flat.
    let mut filters = filters(&one_band(5, 12.0));
    filters.process(&mut output);
    filters.set(&Tuning::new(&Equalizer::default(), RATE));
    filters.process(&mut output);
    let mut later = input.clone();
    filters.process(&mut later);
    assert_eq!(input, later);
}

/// The largest jump of the second difference: a click stands out from a tone.
fn roughness(samples: &[f64]) -> f64 {
    samples
        .windows(3)
        .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
        .fold(0.0, f64::max)
}

#[test]
fn moving_a_band_makes_no_noise() {
    let mut filters = filters(&Equalizer::default());
    let mut samples = tone(1000.0, RATE, 0.1, 0, RATE as usize);
    for (index, block) in samples.chunks_mut(2 * BLOCK).enumerate() {
        if index == 100 {
            filters.set(&Tuning::new(&one_band(5, 12.0), RATE));
        }
        if index == 200 {
            filters.set(&Tuning::new(&one_band(5, -12.0), RATE));
        }
        filters.process(block);
    }
    let loudest = 0.1 * f64::from(amplitude(12.0));
    let smooth = loudest * (std::f64::consts::TAU * 1000.0 / f64::from(RATE)).powi(2);
    let rough = roughness(&left(&samples));
    assert!(rough < 1.05 * smooth, "{rough} instead of {smooth}");
}

fn limit(samples: &[f32]) -> Vec<f32> {
    let mut limiter = Limiter::new(RATE, 1.0);
    let delay = limiter.delay() as usize;
    let mut samples = [samples, &vec![0.0; 2 * delay]].concat();
    limiter.process(&mut samples);
    samples.split_off(2 * delay)
}

#[test]
fn the_limiter_only_touches_what_does_not_fit() {
    let fits = tone(997.0, RATE, 1.0, 0, 10_000);
    assert_eq!(limit(&fits), fits);

    let mut loud = tone(997.0, RATE, 0.5, 0, 4 * RATE as usize);
    let burst = RATE as usize..RATE as usize + 4800;
    for sample in &mut loud[2 * burst.start..2 * burst.end] {
        *sample *= 5.0;
    }
    loud[60_000] = -30.0;
    let limited = limit(&loud);
    assert!(limited.iter().all(|sample| sample.abs() <= 1.0));
    // Before it looks ahead and long after, everything is as it was.
    let far = 2 * (60_000 / 2 - 300);
    assert_eq!(limited[..far], loud[..far]);
    let after = 2 * (burst.end + 2 * RATE as usize);
    assert_eq!(limited[after..], loud[after..]);
    // Held down in a tone, it does not distort it.
    let held = &left(&limited)[burst.start + 960..burst.end - 480];
    let held = fit(held, 997.0, RATE);
    assert!(held.amplitude > 0.95, "{held:?}");
    assert!(held.rest < 0.01, "{held:?}");
}

#[test]
fn the_ceiling_of_the_limiter_moves_without_a_click() {
    let mut limiter = Limiter::new(RATE, 1.0);
    let mut samples = tone(1000.0, RATE, 0.95, 0, RATE as usize);
    let (before, after) = samples.split_at_mut(RATE as usize);
    limiter.process(before);
    limiter.set_ceiling(0.8);
    limiter.process(after);
    let half = RATE as usize / 2;
    let level = |part: &[f64]| fit(part, 1000.0, RATE).amplitude;
    let heard = left(&samples);
    assert!((level(&heard[480..half]) - 0.95).abs() < 1e-3);
    let held = &heard[half + RATE as usize / 5..];
    assert!(held.iter().all(|sample| sample.abs() < 0.8 + 1e-6));
    assert!(level(held) > 0.79);
    let smooth = 0.95 * (std::f64::consts::TAU * 1000.0 / f64::from(RATE)).powi(2);
    let rough = roughness(&heard[480..]);
    assert!(rough < 1.05 * smooth, "{rough} instead of {smooth}");
}

/// A renderer with voices whose rings are full from the start.
struct Bench {
    renderer: Renderer,
    commands: Producer<Command>,
    notices: Consumer<Notice>,
    _retired: Consumer<Voice>,
    rings: Vec<Producer<f32>>,
}

impl Bench {
    fn new() -> Self {
        let (commands, command_queue) = rtrb::RingBuffer::new(64);
        let (notice_queue, notices) = rtrb::RingBuffer::new(64);
        let (retired_queue, retired) = rtrb::RingBuffer::new(64);
        let lines = Lines {
            commands: command_queue,
            notices: notice_queue,
            retired: retired_queue,
        };
        let shared = Arc::new(Shared::new());
        Self {
            renderer: Renderer::new(
                RATE,
                shared,
                &Tuning::new(&Equalizer::default(), RATE),
                1.0,
                lines,
            ),
            commands,
            notices,
            _retired: retired,
            rings: Vec::new(),
        }
    }

    fn voice(&mut self, serial: u64, samples: &[f32]) -> Voice {
        let (mut ring, consumer) = rtrb::RingBuffer::new(samples.len());
        ring.push_entire_slice(samples).unwrap();
        self.rings.push(ring);
        let feed = Arc::new(Feed::new());
        feed.set_total(Some(samples.len() as u64 / 2));
        feed.close(End::Closed);
        Voice::new(serial, consumer, feed, 1.0, 0, 0)
    }

    fn send(&mut self, command: Command) {
        assert!(self.commands.push(command).is_ok());
    }

    /// Without the delay of the limiter at the start.
    fn render(&mut self, frames: usize) -> Vec<f32> {
        let delay = self.renderer.limiter.delay() as usize;
        let mut out = vec![0.0; 2 * (frames + delay)];
        for block in out.chunks_mut(960) {
            self.renderer.render(block, 2, Duration::ZERO);
        }
        out.split_off(2 * delay)
    }
}

#[test]
fn an_old_track_that_breaks_off_does_not_keep_a_new_one_from_starting() {
    let mut bench = Bench::new();
    let voice = |bench: &mut Bench, serial, samples: &[f32], enough| {
        let (mut ring, consumer) = rtrb::RingBuffer::new(2 * RATE as usize);
        ring.push_entire_slice(samples).unwrap();
        bench.rings.push(ring);
        let feed = Arc::new(Feed::new());
        let voice = Voice::new(serial, consumer, feed.clone(), 1.0, 0, enough);
        (voice, feed)
    };
    let samples = tone(1000.0, RATE, 0.5, 0, 4800);
    let (old, old_feed) = voice(&mut bench, 1, &samples, 0);
    bench.send(Command::Cut(Some(old)));
    bench.render(480);
    let (new, new_feed) = voice(&mut bench, 2, &[], 480);
    bench.send(Command::Next(Some(Next {
        voice: new,
        how: Entry::FadeNow {
            curve: Curve::Linear,
            frames: 480,
        },
    })));
    bench.render(480);
    old_feed.close(End::Broken);
    bench.render(9600);

    bench.rings[1].push_entire_slice(&samples).unwrap();
    new_feed.close(End::Closed);
    bench.render(9600);
    let notices: Vec<_> = std::iter::from_fn(|| bench.notices.pop().ok()).collect();
    assert_eq!(
        notices,
        [
            Notice::Started(1),
            Notice::Broken(1),
            Notice::Started(2),
            Notice::Ended(2)
        ]
    );
}

/// Crossfades two unrelated tones and gives the power over time, where one
/// track on its own has 1.
fn crossfade(curve: Curve) -> Vec<f64> {
    let length = 2 * RATE as usize;
    let fade = RATE;
    let mut bench = Bench::new();
    let old = bench.voice(1, &tone(1000.0, RATE, 0.4, 0, length));
    let new = bench.voice(2, &tone(1700.0, RATE, 0.4, 0, length));
    bench.send(Command::Cut(Some(old)));
    bench.send(Command::Next(Some(Next {
        voice: new,
        how: Entry::FadeAtEnd {
            curve,
            frames: fade,
        },
    })));
    let out = bench.render(3 * RATE as usize);
    let window = RATE as usize / 100;
    left(&out)
        .chunks(window)
        .map(|part| rms(part).powi(2) / (0.4f64.powi(2) / 2.0))
        .collect()
}

#[test]
fn crossfades_follow_their_curves() {
    let expected_middle = [
        (Curve::Linear, 0.5),
        (Curve::EqualPower, 1.0),
        (Curve::Smooth, 0.5),
        (Curve::Decibel, 2.0 * (0.09f64 / 0.99).powi(2)),
    ];
    for (curve, middle) in expected_middle {
        let power = crossfade(curve);
        let range = |part: &[f64]| {
            let low = part.iter().copied().fold(f64::MAX, f64::min);
            let high = part.iter().copied().fold(0.0, f64::max);
            (low, high)
        };
        let (low, high) = range(&power[100..200]);
        println!(
            "{curve:?}: middle {:+.2} dB, from {:+.2} to {:+.2} dB",
            db(power[150].sqrt()),
            db(low.sqrt()),
            db(high.sqrt())
        );
        let found = (power[149] + power[150]) / 2.0;
        assert!((found - middle).abs() < 0.03, "{curve:?}: {found}");
        if curve == Curve::EqualPower {
            assert!(low > 0.97 && high < 1.03, "from {low} to {high}");
        }
        let (low, high) = range(&power[..99]);
        assert!(low > 0.99 && high < 1.01, "before the fade");
        let (low, high) = range(&power[201..299]);
        assert!(low > 0.99 && high < 1.01, "after the fade");
    }
}

#[test]
fn a_splice_leaves_no_gap_even_within_a_block() {
    let mut bench = Bench::new();
    let whole = tone(1000.0, RATE, 0.5, 0, 9000);
    let first = bench.voice(1, &whole[..2 * 4321]);
    let second = bench.voice(2, &whole[2 * 4321..]);
    bench.send(Command::Cut(Some(first)));
    bench.send(Command::Next(Some(Next {
        voice: second,
        how: Entry::Splice {
            seam: false,
            joins: false,
        },
    })));
    assert_eq!(bench.render(9000), whole);
    let notices: Vec<_> = std::iter::from_fn(|| bench.notices.pop().ok()).collect();
    assert_eq!(
        notices,
        [
            Notice::Started(1),
            Notice::Ended(1),
            Notice::Started(2),
            Notice::Ended(2)
        ]
    );
}

#[test]
fn music_that_goes_on_in_the_next_track_changes_its_loudness_slowly() {
    for joins in [false, true] {
        let mut bench = Bench::new();
        let second = RATE as usize;
        let mut first = bench.voice(1, &vec![0.5; 2 * second]);
        first.gain = Ramp::at(0.4);
        let mut next = bench.voice(2, &vec![0.5; 2 * 4 * second]);
        next.gain = Ramp::at(1.0);
        bench.send(Command::Cut(Some(first)));
        let how = Entry::Splice { seam: false, joins };
        bench.send(Command::Next(Some(Next { voice: next, how })));
        let heard = left(&bench.render(5 * second));
        assert!((heard[second - 1] - 0.2).abs() < 1e-6);
        assert!((heard[5 * second - 1] - 0.5).abs() < 1e-6);
        let step = heard.windows(2).map(|pair| pair[1] - pair[0]);
        let step = step.fold(0.0, f64::max);
        let halfway = heard[second + 3 * second / 2];
        if joins {
            assert!(step < 1e-5, "{step}");
            assert!((halfway - 0.35).abs() < 1e-3, "{halfway}");
        } else {
            assert!((step - 0.3).abs() < 1e-6, "{step}");
        }
    }
}

#[test]
fn pausing_and_changing_the_volume_makes_no_click_and_loses_nothing() {
    let mut bench = Bench::new();
    let whole = tone(1000.0, RATE, 0.5, 0, 30_000);
    let voice = bench.voice(1, &whole);
    bench.send(Command::Cut(Some(voice)));
    let mut out = bench.render(5000);
    bench.send(Command::Pause);
    out.extend(bench.render(5000));
    let played = bench.renderer.current.as_ref().unwrap().played();
    assert!(out[out.len() - 4000..].iter().all(|&sample| sample == 0.0));
    bench.render(1000);
    assert_eq!(bench.renderer.current.as_ref().unwrap().played(), played);

    bench.send(Command::Resume);
    let resumed = bench.render(3000);
    let step = std::f64::consts::TAU * 1000.0 / f64::from(RATE);
    // Nothing was lost: the tone goes on where it stopped.
    let phase = fit(&left(&resumed)[1000..], 1000.0, RATE).phase;
    let expected = step * (played as f64 + 1000.0);
    assert!((phase - expected).sin().abs() < 1e-3);

    out.extend(resumed);
    bench.renderer.shared.set_volume(0.1);
    // `render` leaves out a stretch at its start, so the change is looked at
    // on its own.
    let quiet = bench.render(5000);
    let smooth = 0.5 * step * step;
    // The steepest ramp adds this much to a tone at its loudest.
    let ramp = 2.0 * 0.5 * step / f64::from(RATE / 100) + 1e-3 / 2.0;
    for part in [&out[..2 * 9000], &quiet] {
        assert!(roughness(&left(part)[..4000]) < smooth + ramp);
    }
    let level = fit(&left(&quiet)[2000..], 1000.0, RATE).amplitude;
    assert!((level - 0.05).abs() < 1e-4);
}

#[test]
fn fewer_and_more_channels() {
    for channels in [1, 2, 6, 8] {
        let mut bench = Bench::new();
        let voice = bench.voice(1, &tone(1000.0, RATE, 0.5, 0, 2000));
        bench.send(Command::Cut(Some(voice)));
        let mut out = vec![9.0; 1000 * channels];
        bench.renderer.render(&mut out, channels, Duration::ZERO);
        let loud = (0..channels)
            .filter(|channel| {
                out.iter()
                    .skip(*channel)
                    .step_by(channels)
                    .any(|&s| s != 0.0)
            })
            .count();
        assert_eq!(loud, channels.min(2));
        assert!(out.iter().all(|sample| sample.abs() <= 0.5));
    }
}

const SPEEDS: [f32; 7] = [0.5, 0.75, 0.95, 1.1, 1.5, 2.0, 3.0];

/// Runs everything through the change of speed, and tells how long the longest
/// block took.
fn at_speed(samples: &[f32], speed: f32, rate: u32) -> (Vec<f32>, Duration) {
    let mut tempo = Tempo::new(rate);
    tempo.set_speed(speed);
    let mut out = vec![0.0; (samples.len() as f64 / 2.0 / f64::from(speed)) as usize * 2];
    let mut input = samples.chunks(2);
    let mut longest = Duration::ZERO;
    for block in out.chunks_mut(rate as usize / 100 * 2) {
        let start = std::time::Instant::now();
        let mut done = 0;
        while done < block.len() {
            for _ in 0..tempo.missing() {
                tempo.write(input.next().unwrap_or(&[0.0; 2]));
            }
            done += 2 * tempo.read(&mut block[done..]);
        }
        longest = longest.max(start.elapsed());
    }
    (out, longest)
}

/// The tone in each tenth of a second.
fn tenths(samples: &[f64], frequency: f64) -> Vec<crate::testing::Tone> {
    let (tenths, _) = samples.as_chunks::<{ RATE as usize / 10 }>();
    tenths
        .iter()
        .map(|part| fit(part, frequency, RATE))
        .collect()
}

#[test]
fn a_tone_keeps_its_pitch_and_its_level_at_every_speed() {
    for speed in SPEEDS {
        for pitch in [60.0, 220.0, 1000.0, 3000.0] {
            let (out, _) = at_speed(&tone(pitch, RATE, 0.5, 0, 4 * RATE as usize), speed, RATE);
            // Without the end, where it goes over into silence.
            let out = &left(&out)[..out.len() / 2 - RATE as usize / 10];
            for part in tenths(out, pitch) {
                let line = format!("{pitch} Hz at {speed}: {part:?}");
                assert!((part.amplitude - 0.5).abs() < 0.02, "{line}");
                // Jumps by whole samples turn the phase of a high tone a bit.
                assert!(
                    part.rest < if pitch > 2000.0 { 0.1 } else { 0.05 },
                    "{line}"
                );
            }
        }
    }
}

/// Something like a voice: a buzz whose pitch glides, through three resonances
/// of a vowel, in syllables of 0.15 s, four a second.
fn speech(frames: usize) -> Vec<f32> {
    let rate = f64::from(RATE);
    let mut phase = 0.0;
    let mut state = [[0.0f64; 2]; 3];
    let mut out = Vec::new();
    for n in 0..frames {
        let time = n as f64 / rate;
        let pitch = 140.0 + 30.0 * (2.0 * time).sin();
        phase += pitch / rate;
        let mut pulse = 0.0;
        if phase >= 1.0 {
            phase -= 1.0;
            pulse = 1.0;
        }
        let mut sample = 0.0;
        for (state, frequency) in state.iter_mut().zip([700.0, 1200.0, 2600.0]) {
            let radius = (-std::f64::consts::PI * 100.0 / rate).exp();
            let turn = (std::f64::consts::TAU * frequency / rate).cos();
            let next = pulse + 2.0 * radius * turn * state[0] - radius * radius * state[1];
            *state = [next, state[0]];
            sample += next * 0.02;
        }
        let syllable = (time * 4.0).fract() / 4.0;
        let loud = (syllable.min(0.15 - syllable) / 0.01).clamp(0.0, 1.0);
        out.extend([(sample * loud) as f32; 2]);
    }
    out
}

/// The pitch around `at`, from how far apart the signal repeats itself.
fn pitch(samples: &[f64], at: usize) -> f64 {
    let part = &samples[at - 1200..at + 1200];
    let likeness = |lag: &usize| -> f64 {
        let product = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
        let (a, b) = (&part[*lag..], &part[..part.len() - lag]);
        product(a, b) / (product(a, a) * product(b, b)).sqrt()
    };
    // From 100 to 200 Hz, which leaves out the multiples of a period.
    let lag = (240..480).max_by(|a, b| likeness(a).total_cmp(&likeness(b)));
    f64::from(RATE) / lag.unwrap() as f64
}

#[test]
fn speech_keeps_its_pitch_and_its_rhythm() {
    let input = speech(6 * RATE as usize);
    for speed in SPEEDS {
        let (out, _) = at_speed(&input, speed, RATE);
        let out = left(&out);
        let place = |time: f64| (time / f64::from(speed) * f64::from(RATE)) as usize;
        let loud = |time: f64| rms(&out[place(time) - 240..place(time) + 240]);
        let mut worst: f64 = 0.0;
        for syllable in 1..23 {
            let time = f64::from(syllable) / 4.0;
            // In the middle of a syllable, and somewhere in the pause.
            assert!(loud(time + 0.075) > 0.02, "{syllable} at {speed}");
            let pause = (0..50).map(|n| place(time + 0.15 + f64::from(n) / 500.0));
            let quietest = pause
                .map(|at| rms(&out[at - 48..at + 48]))
                .fold(1.0, f64::min);
            assert!(quietest < 0.002, "{syllable} at {speed}: {quietest}");
            // At three times the speed a syllable is too short to measure.
            if speed <= 2.0 {
                let middle = time + 0.075;
                let at = (middle / f64::from(speed) * f64::from(RATE)) as usize;
                let expected = 140.0 + 30.0 * (2.0 * middle).sin();
                worst = worst.max((pitch(&out, at) / expected - 1.0).abs());
            }
        }
        assert!(worst < 0.05, "{worst} at {speed}");
    }
}

#[test]
fn music_keeps_its_notes_and_its_beat() {
    const CHORD: [f64; 4] = [110.0, 277.18, 329.63, 880.0];
    let frames = 6 * RATE as usize;
    let mut input = vec![0.0; 2 * frames];
    for note in CHORD {
        for (sum, sample) in input.iter_mut().zip(tone(note, RATE, 0.1, 0, frames)) {
            *sum += sample;
        }
    }
    let chord = input.clone();
    // Something like a hi-hat, twice a second.
    for (n, frame) in input.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let time = (n % (RATE as usize / 2)) as f64 / f64::from(RATE);
        let tick = 0.5 * (-time * 40.0).exp() * (time * 6000.0 * std::f64::consts::TAU).sin();
        *frame = frame.map(|sample| sample + tick as f32);
    }
    for speed in SPEEDS {
        let out = left(&at_speed(&chord, speed, RATE).0);
        let out = &out[..out.len() - RATE as usize / 10];
        for note in CHORD {
            let level = |tones: &[crate::testing::Tone]| {
                let sum: f64 = tones.iter().map(|tone| tone.amplitude.powi(2)).sum();
                db((sum / tones.len() as f64).sqrt() / 0.1)
            };
            let level = level(&tenths(out, note));
            println!("at {speed} the note of {note} Hz changes by {level:+.1} dB");
            // So fast, the pieces are too short to agree on every note.
            assert!(level.abs() < if speed > 2.0 { 3.0 } else { 1.0 });
        }

        let out = left(&at_speed(&input, speed, RATE).0);
        let edge: Vec<f64> = out.windows(3).map(|w| w[0] - 2.0 * w[1] + w[2]).collect();
        // At high speed the start of a beat can fall into what is left out, but
        // never all of it.
        for beat in 1..11 {
            let expected = f64::from(beat) * 0.5 / f64::from(speed);
            let from = ((expected - 0.08) * f64::from(RATE)) as usize;
            let near = &edge[from..from + RATE as usize * 16 / 100];
            // Slow, it can be there twice; the first one counts.
            let loudest = near.iter().copied().fold(0.0, f64::max);
            let start = near.iter().position(|bend| *bend > loudest / 2.0);
            let off = start.unwrap() as f64 / f64::from(RATE) - 0.08;
            assert!(loudest > 0.03, "no beat {beat} at {speed}");
            let most = 0.03 / f64::from(speed.min(1.0));
            assert!(off.abs() < most, "beat {beat} at {speed} is off by {off}");
        }
    }
}

/// What the renderer plays while the speed changes every tenth of a second.
fn with_speeds(samples: &[f32], speeds: &[f32]) -> (Bench, Vec<f32>) {
    let mut bench = Bench::new();
    let voice = bench.voice(1, samples);
    bench.send(Command::Cut(Some(voice)));
    let mut out = Vec::new();
    for &speed in speeds {
        bench.renderer.shared.set_speed(speed);
        let mut part = vec![0.0; 2 * RATE as usize / 10];
        for block in part.chunks_mut(960) {
            bench.renderer.render(block, 2, Duration::ZERO);
        }
        out.extend(part);
    }
    let delay = bench.renderer.limiter.delay() as usize;
    out.drain(..2 * delay);
    (bench, out)
}

#[test]
fn changing_the_speed_makes_no_click_and_no_gap() {
    let speeds = [
        1.0, 2.0, 0.5, 3.0, 1.0, 0.5, 1.0, 1.5, 1.6, 1.7, 1.0, 3.0, 0.5,
    ];
    let step = std::f64::consts::TAU * 440.0 / f64::from(RATE);
    let input = tone(440.0, RATE, 0.5, 0, 5 * RATE as usize);
    let (_, out) = with_speeds(&input, &speeds);
    let rough = roughness(&left(&out)) / (0.5 * step * step);
    assert!(rough < 1.2, "{rough}");
    for part in left(&out).as_chunks::<480>().0 {
        assert!((rms(part) * 2f64.sqrt() - 0.5).abs() < 0.05);
    }
}

#[test]
fn normal_speed_is_the_very_same_samples_before_and_after() {
    // Every sample tells its place.
    let frames = 2 * RATE as usize;
    let place = |n: usize| 0.1 + n as f32 / (2 * frames) as f32;
    let input: Vec<f32> = (0..frames).flat_map(|n| [place(n); 2]).collect();
    let tenth = 2 * RATE as usize / 10;
    let (mut bench, mut out) = with_speeds(&input, &[1.0, 2.0, 2.0, 1.0, 0.5, 0.5, 1.0, 1.0]);
    out.extend(bench.render(0));
    assert_eq!(out[..tenth - 1000], input[..tenth - 1000]);

    // Once back, it goes on without a hole, and in the end past the detour.
    assert!(bench.renderer.tempo.is_idle());
    let tail = &out[out.len() - tenth..];
    let start = input.iter().position(|sample| *sample == tail[0]).unwrap();
    assert_eq!(*tail, input[start..start + tenth]);
    // 0.1 s each at 1, 2, 2, 1, 0.5, 0.5 and 1 before it.
    let expected = 8 * RATE as usize / 10;
    assert!(
        (start / 2).abs_diff(expected) < RATE as usize / 25,
        "{start}"
    );
}

#[test]
fn the_position_is_what_is_heard_at_every_speed() {
    let frames = 4 * RATE as usize;
    let input: Vec<f32> = (0..frames)
        .flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2])
        .collect();
    for speed in SPEEDS {
        let (bench, out) = with_speeds(&input, &[speed; 10]);
        let (serial, position) = bench.renderer.shared.clock().read();
        assert_eq!(serial, 1);
        let position = position as f64 / 1e9;
        // The clock has gone on by up to a block since.
        let even = f64::from(speed) - f64::from(speed) * 0.0015;
        assert!(
            (position - even).abs() < 0.04 * f64::from(speed),
            "{position}"
        );
        let last = f64::from(out[out.len() - 1]);
        let heard = (last - 0.1) / 0.8 * frames as f64 / f64::from(RATE);
        println!("at {speed}: {position:.3} s, heard {heard:.3} s");
        assert!((position - heard).abs() < 0.08, "{position} {heard}");
    }
}

#[test]
#[ignore = "measures and checks nothing"]
fn what_the_change_of_speed_costs() {
    for rate in [48_000, 192_000] {
        let input = tone(220.0, rate, 0.5, 0, 30 * rate as usize);
        for speed in SPEEDS {
            let start = std::time::Instant::now();
            let (out, longest) = at_speed(&input, speed, rate);
            let share = start.elapsed().as_secs_f64() * f64::from(rate) / (out.len() / 2) as f64;
            println!(
                "{rate} Hz at {speed}: {:.3} % of a core, up to {longest:?} for 10 ms",
                100.0 * share
            );
        }
    }
}
