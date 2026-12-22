use super::*;
use crate::testing::{db, fit, left, rms, tone};

const RATE: u32 = 48_000;

/// Gain of the filters at a frequency, in dB, measured with a tone.
fn response(settings: &Equalizer, frequency: f64) -> f64 {
    let mut filters = Filters::new(RATE, settings);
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
    let all = Equalizer {
        gains: [12.0; BANDS],
        preamp: 0.0,
    };
    let line: Vec<String> = BAND_FREQUENCIES
        .map(|frequency| format!("{:+.1}", response(&all, f64::from(frequency))))
        .to_vec();
    println!("all at +12 dB: {}", line.join(" "));
    let preamp = Equalizer {
        gains: [0.0; BANDS],
        preamp: -6.0,
    };
    assert!((response(&preamp, 1000.0) + 6.0).abs() < 0.01);
}

#[test]
fn a_flat_equalizer_changes_nothing() {
    let input = tone(1000.0, RATE, 0.7, 0, 5000);
    let mut output = input.clone();
    Filters::new(RATE, &Equalizer::default()).process(&mut output);
    assert_eq!(input, output);

    // Not even after it was not flat.
    let mut filters = Filters::new(RATE, &one_band(5, 12.0));
    filters.process(&mut output);
    filters.set(&Equalizer::default());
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
    let mut filters = Filters::new(RATE, &Equalizer::default());
    let mut samples = tone(1000.0, RATE, 0.1, 0, RATE as usize);
    for (index, block) in samples.chunks_mut(2 * BLOCK).enumerate() {
        if index == 100 {
            filters.set(&one_band(5, 12.0));
        }
        if index == 200 {
            filters.set(&one_band(5, -12.0));
        }
        filters.process(block);
    }
    let loudest = 0.1 * f64::from(amplitude(12.0));
    let smooth = loudest * (std::f64::consts::TAU * 1000.0 / f64::from(RATE)).powi(2);
    let rough = roughness(&left(&samples));
    assert!(rough < 1.05 * smooth, "{rough} instead of {smooth}");
}

fn limit(samples: &[f32]) -> Vec<f32> {
    let mut limiter = Limiter::new(RATE);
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
            renderer: Renderer::new(RATE, shared, &Equalizer::default(), lines),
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
        how: Entry::Splice { seam: false },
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
