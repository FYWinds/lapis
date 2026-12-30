use std::f64::consts::TAU;

use super::*;
use crate::{
    Part,
    deck::{Deck, DeckEvent, Job},
    testing::{MadeUpTime, Memory, db, fit, left, right, rms, tone, until, wav},
};

const RATE: u32 = 48_000;

/// Returns the gain of the filters at some frequencies in dB, based on their
/// impulse response.
fn curve(settings: &Equalizer, rate: u32, frequencies: &[f64]) -> Vec<f64> {
    let mut filters = Filters::new(rate, &Tuning::new(settings, rate));
    // Long enough for even the lowest band to decay.
    let mut samples = vec![0.0; rate as usize];
    samples[0] = 1.0;
    filters.process(&mut samples);
    let samples = left(&samples);
    let at = |frequency: &f64| {
        let (sin, cos) = (TAU * frequency / f64::from(rate)).sin_cos();
        let (re, im) = samples.iter().rev().fold((0.0, 0.0), |(re, im), sample| {
            (re * cos + im * sin + sample, im * cos - re * sin)
        });
        db(f64::hypot(re, im))
    };
    frequencies.iter().map(at).collect()
}

#[test]
fn the_curve_goes_through_what_was_set_and_not_above_the_highest() {
    let (rate, preamp) = (44_100, -6.0);
    for gains in [
        [5.0, 4.0, 2.5, 0.5, -1.5, -1.0, 1.5, 3.5, 4.5, 5.0],
        [MAX_BAND_GAIN; BANDS],
    ] {
        let settings = Equalizer { gains, preamp };
        let sliders = curve(&settings, rate, &BAND_FREQUENCIES.map(f64::from));
        for (found, wanted) in sliders.iter().zip(gains) {
            let off = found - f64::from(wanted + preamp);
            assert!(off.abs() < 0.05, "{gains:?}: off by {off}");
        }
        let sweep = (0..=60).map(|n| 15.0 * 1467f64.powf(f64::from(n) / 60.0));
        let curve = curve(&settings, rate, &sweep.collect::<Vec<_>>());
        let highest = f64::from(gains.into_iter().fold(0.0, f32::max) + preamp);
        let over = curve.into_iter().fold(f64::MIN, f64::max) - highest;
        assert!(over < 0.2, "{gains:?}: {over} dB too high");
    }
}

/// Returns the largest second difference, where a click stands out from a tone.
fn roughness(samples: &[f64]) -> f64 {
    samples
        .windows(3)
        .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
        .fold(0.0, f64::max)
}

#[test]
fn the_limiter_only_touches_what_does_not_fit() {
    // Too loud for a moment, and only in the right channel.
    let mut samples = tone(997.0, RATE, 0.5, 0, 4 * RATE as usize);
    let burst = RATE as usize..RATE as usize + 4800;
    for frame in &mut samples.as_chunks_mut::<2>().0[burst.clone()] {
        frame[1] *= 5.0;
    }
    let mut limiter = Limiter::new(RATE, 1.0);
    let delay = limiter.delay() as usize;
    let mut limited = [&samples[..], &vec![0.0; 2 * delay]].concat();
    limiter.process(&mut limited);
    let limited = &limited[2 * delay..];

    // Before the look-ahead and long after the burst, nothing is changed.
    let before = 2 * (burst.start - 300);
    assert_eq!(limited[..before], samples[..before]);
    let after = 2 * (burst.end + 2 * RATE as usize);
    assert_eq!(limited[after..], samples[after..]);
    // Within the burst, the tone is limited without distortion.
    let held = &right(limited)[burst.start + 960..burst.end - 480];
    let held = fit(held, 997.0, RATE);
    assert!((0.95..1.001).contains(&held.amplitude), "{held:?}");
    assert!(held.rest < 0.01, "{held:?}");
}

/// A renderer with voices whose rings are full from the start.
struct Bench {
    renderer: Renderer,
    commands: Producer<Command>,
    notices: Consumer<Notice>,
    retired: Consumer<Voice>,
    rings: Vec<Producer<f32>>,
    time: Arc<MadeUpTime>,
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
        let time = MadeUpTime::new();
        let shared = Arc::new(Shared::new(time.clone()));
        let tuning = Tuning::new(&Equalizer::default(), RATE);
        Self {
            renderer: Renderer::new(RATE, shared, &tuning, 1.0, lines),
            commands,
            notices,
            retired,
            rings: Vec::new(),
            time,
        }
    }

    /// Creates a voice that starts at `start` nanoseconds of its track.
    fn voice(&mut self, serial: u64, samples: &[f32], start: u64) -> Voice {
        let (mut ring, consumer) = rtrb::RingBuffer::new(samples.len());
        ring.push_entire_slice(samples).unwrap();
        self.rings.push(ring);
        let feed = Arc::new(Feed::new());
        feed.set_total(Some(samples.len() as u64 / 2));
        feed.close(End::Closed);
        Voice::new(serial, consumer, feed, 1.0, start, 0)
    }

    fn send(&mut self, command: Command) {
        assert!(self.commands.push(command).is_ok());
    }

    fn render(&mut self, frames: usize, latency: Duration) -> Vec<f32> {
        let mut out = vec![0.0; 2 * frames];
        // Not a multiple of any internal length.
        for block in out.chunks_mut(2 * 450) {
            self.renderer.render(block, 2, latency);
        }
        out
    }

    fn play(&mut self, frames: usize) -> Vec<f32> {
        self.render(frames, Duration::ZERO)
    }

    /// Plays without the initial delay of the limiter.
    fn play_all(&mut self, frames: usize) -> Vec<f32> {
        let delay = self.renderer.limiter.delay() as usize;
        self.play(frames + delay).split_off(2 * delay)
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
    bench.play(480);
    let (new, new_feed) = voice(&mut bench, 2, &[], 480);
    bench.send(Command::Next(Some(Next {
        voice: new,
        how: Entry::FadeNow {
            curve: Curve::Linear,
            frames: 480,
        },
    })));
    bench.play(480);
    old_feed.close(End::Broken);
    bench.play(9600);

    bench.rings[1].push_entire_slice(&samples).unwrap();
    new_feed.close(End::Closed);
    bench.play(9600);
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

/// Plays half a second of a track until no more data is available, and then
/// calls `then` with the source. Returns the last notice to the engine and the
/// number of frames played.
fn runs_dry(left: Duration, speed: f32, then: impl FnOnce(&Memory)) -> (Notice, u64) {
    let there = RATE as usize / 2;
    let frames = there + (left.as_secs_f64() * f64::from(RATE)) as usize;
    let file = wav(RATE, &tone(1000.0, RATE, 0.5, 0, frames));
    let source = Memory::partial(file, 44 + 8 * there);
    let (sender, events) = std::sync::mpsc::channel();
    let deck = Deck::open(source.clone(), Part::default(), move |event| {
        let _ = sender.send(event);
    });
    let deck = deck.unwrap();
    assert!(matches!(events.recv().unwrap(), DeckEvent::Opened(_)));

    let mut bench = Bench::new();
    let shared = bench.renderer.shared.clone();
    shared.set_speed(speed);
    let (ring, samples) = rtrb::RingBuffer::new(2 * 2 * RATE as usize);
    let feed = Arc::new(Feed::new());
    let voice = Voice::new(1, samples, feed.clone(), 1.0, 0, RATE as usize / 5);
    deck.start(Job {
        serial: 1,
        from: Duration::ZERO,
        rate: RATE,
        ring,
        feed,
        shared,
        after: None,
    });
    source.until_waits(1);
    bench.send(Command::Cut(Some(voice)));
    let mut told = None;
    until(|| {
        bench.play(480);
        told = bench.notices.pop().ok().or(told);
        told == Some(Notice::Starved(1))
    });

    then(&source);
    until(|| {
        if bench.renderer.is_ready(480) {
            bench.play(480);
            bench.time.pass(Duration::from_millis(10));
        }
        told = bench.notices.pop().ok().or(told);
        matches!(told, Some(Notice::Ended(_) | Notice::Broken(_)))
    });
    (told.unwrap(), bench.retired.pop().unwrap().played())
}

#[test]
fn a_track_that_runs_dry_near_its_end_goes_on_with_what_is_left() {
    for (left, speed) in [(300, 1.0), (600, 1.0), (900, 1.0), (1200, 1.0), (400, 0.5)] {
        let left = Duration::from_millis(left);
        let all = |source: &Memory| source.arrive(usize::MAX);
        let frames = u64::from(RATE / 2) + left.as_millis() as u64 * u64::from(RATE / 1000);
        assert_eq!(runs_dry(left, speed, all), (Notice::Ended(1), frames));
    }
    // Up to a packet of the available data is missing.
    let (told, played) = runs_dry(Duration::from_millis(600), 1.0, Memory::fail);
    assert_eq!(told, Notice::Broken(1));
    assert!(played.abs_diff(u64::from(RATE / 2)) < 1200, "{played}");
}

#[test]
fn music_that_goes_on_in_the_next_track_changes_its_loudness_slowly() {
    for joins in [false, true] {
        let mut bench = Bench::new();
        let second = RATE as usize;
        let mut first = bench.voice(1, &vec![0.5; 2 * second], 0);
        first.gain = Ramp::at(0.4);
        let mut next = bench.voice(2, &vec![0.5; 2 * 4 * second], 0);
        next.gain = Ramp::at(1.0);
        bench.send(Command::Cut(Some(first)));
        let how = Entry::Splice { seam: false, joins };
        bench.send(Command::Next(Some(Next { voice: next, how })));
        let heard = left(&bench.play_all(5 * second));
        assert!((heard[second - 1] - 0.2).abs() < 1e-6);
        assert!((heard[5 * second - 1] - 0.5).abs() < 1e-6);
        let step = heard.windows(2).map(|pair| pair[1] - pair[0]);
        let step = step.fold(0.0, f64::max);
        assert_eq!(step < 1e-5, joins, "{step}");
    }
}

#[test]
fn nothing_the_user_does_makes_a_click_or_loses_sound() {
    let mut bench = Bench::new();
    let edge = bench.renderer.lengths.edge as usize;
    // 48 samples are one period. Everything happens at a peak, where a jump is
    // largest.
    const TOP: usize = 12;
    let whole = tone(1000.0, RATE, 0.5, 0, 40_000);
    let voice = bench.voice(1, &whole, 0);
    bench.send(Command::Cut(Some(voice)));
    let mut out = bench.play(4800 + TOP);
    bench.send(Command::Pause(Pace::Quick));
    out.extend(bench.play(4800));
    assert!(out[out.len() - 2000..].iter().all(|&sample| sample == 0.0));
    // Frames that were not heard were not consumed either.
    let played = bench.renderer.current.as_ref().unwrap().played();
    assert_eq!(played as usize, 4800 + TOP + edge);

    bench.send(Command::Resume(Pace::Quick));
    out.extend(bench.play(4800));
    bench.renderer.shared.set_volume(0.1);
    out.extend(bench.play(4800));
    bench.renderer.shared.set_volume(1.0);
    out.extend(bench.play(4800));
    bench.send(Command::Ceiling(0.3));
    out.extend(bench.play(9600));
    // To another position, as after a seek, and then to nothing.
    let voice = bench.voice(2, &whole[2 * TOP..], 1);
    bench.send(Command::Cut(Some(voice)));
    out.extend(bench.play(4800));
    bench.send(Command::Cut(None));
    out.extend(bench.play(4800));

    let step = TAU * 1000.0 / f64::from(RATE);
    // The start of the tone is not smooth either, so it is skipped.
    let rough = roughness(&left(&out)[480..]);
    let smooth = 0.5 * step * step;
    assert!(rough < 1.3 * smooth, "{rough} instead of {smooth}");
}

#[test]
fn fewer_and_more_channels() {
    let samples: Vec<f32> = [0.0, 0.5].repeat(2000);
    for (channels, expected) in [(1, &[0.25][..]), (6, &[0.0, 0.5, 0.0, 0.0, 0.0, 0.0])] {
        let mut bench = Bench::new();
        let voice = bench.voice(1, &samples, 0);
        bench.send(Command::Cut(Some(voice)));
        let mut out = vec![9.0; 1000 * channels];
        bench.renderer.render(&mut out, channels, Duration::ZERO);
        assert_eq!(out[out.len() - channels..], *expected);
    }
}

/// Returns the output while the speed changes every tenth of a second.
fn with_speeds(samples: &[f32], speeds: &[f32]) -> (Bench, Vec<f32>) {
    let mut bench = Bench::new();
    let voice = bench.voice(1, samples, 0);
    bench.send(Command::Cut(Some(voice)));
    let mut out = Vec::new();
    for &speed in speeds {
        bench.renderer.shared.set_speed(speed);
        out.extend(bench.play(RATE as usize / 10));
    }
    let delay = bench.renderer.limiter.delay() as usize;
    out.drain(..2 * delay);
    (bench, out)
}

#[test]
fn changing_the_speed_makes_no_click_and_no_gap() {
    let speeds = [1.0, 2.0, 0.5, 3.0, 1.0, 1.5, 1.6, 1.0];
    let step = TAU * 440.0 / f64::from(RATE);
    let input = tone(440.0, RATE, 0.5, 0, 2 * RATE as usize);
    let (_, out) = with_speeds(&input, &speeds);
    let rough = roughness(&left(&out)) / (0.5 * step * step);
    assert!(rough < 1.2, "{rough}");
    for part in left(&out).as_chunks::<480>().0 {
        assert!((rms(part) * 2f64.sqrt() - 0.5).abs() < 0.05);
    }
}

#[test]
fn normal_speed_is_the_very_same_samples_before_and_after() {
    // Every sample identifies its position.
    let frames = 2 * RATE as usize;
    let place = |n: usize| 0.1 + n as f32 / (2 * frames) as f32;
    let input: Vec<f32> = (0..frames).flat_map(|n| [place(n); 2]).collect();
    let tenth = 2 * RATE as usize / 10;
    let (bench, out) = with_speeds(&input, &[1.0, 2.0, 2.0, 1.0, 0.5, 0.5, 1.0, 1.0]);
    assert_eq!(out[..tenth - 1000], input[..tenth - 1000]);

    // Back at normal speed, there is no gap, and `tempo` is bypassed in the end.
    assert!(bench.renderer.tempo.is_idle());
    let tail = &out[out.len() - tenth / 2..];
    let start = input.iter().position(|sample| *sample == tail[0]).unwrap();
    assert_eq!(*tail, input[start..start + tail.len()]);
}

#[test]
fn the_position_is_what_is_heard_at_every_speed() {
    let seconds = 4.0;
    let frames = (seconds * f64::from(RATE)) as usize;
    let input: Vec<f32> = (0..frames)
        .flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2])
        .collect();
    for speed in [0.5, 1.0, 3.0] {
        let mut bench = Bench::new();
        let voice = bench.voice(1, &input, 0);
        bench.send(Command::Cut(Some(voice)));
        bench.renderer.shared.set_speed(speed);
        // Wireless headphones can have this much latency.
        let out = bench.render(RATE as usize, Duration::from_millis(500));
        let (_, position) = bench.renderer.shared.clock().read();
        let made = (f64::from(out[out.len() - 1]) - 0.1) / 0.8 * seconds;
        // Subtract the latency and one block.
        let heard = made - (0.5 + 450.0 / f64::from(RATE)) * f64::from(speed);
        let off = position as f64 / 1e9 - heard;
        assert!(off.abs() < 0.03, "off by {off} s at {speed}");
    }
}
