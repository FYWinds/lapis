use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU32, AtomicUsize},
    thread::sleep,
};

use super::*;
use crate::{
    MakeRenderer, Unsupported,
    decode::Decoder,
    resample::Resampler,
    source::{Interrupt, SourceReader},
    testing::{CUT, Memory, SECOND, TONE, allocations, audio, db, fit, left, rms, tone, wav},
};

const RATE: u32 = 48_000;
const BLOCK: usize = 480;

/// Sound devices made of memory. They run several times faster than real ones and
/// wait for the decoders, or as fast as real ones without waiting.
#[derive(Default)]
struct Desk {
    state: Mutex<DeskState>,
    recorded: Mutex<Vec<f32>>,
    impatient: AtomicBool,
    allocations: AtomicU32,
    /// Samples after which it stands still. Zero for never.
    stop_at: AtomicUsize,
    /// How often to panic instead of opening.
    panics: AtomicU32,
    /// How often to break right after opening.
    dies: AtomicU32,
    opened: AtomicU32,
    /// Listing the devices waits for this, and says so.
    gate: Mutex<()>,
    held: AtomicBool,
    /// It does not tell which devices there are.
    is_mute: AtomicBool,
}

#[derive(Default)]
struct DeskState {
    devices: Vec<(Device, u32)>,
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    open: Option<(DeviceId, Box<dyn Fn() + Send>)>,
    /// How often to refuse before opening.
    refuse: u32,
}

struct DeskHost(Arc<Desk>);

struct DeskStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stream for DeskStream {}

impl Drop for DeskStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

/// Whether there was one left.
fn take(count: &AtomicU32) -> bool {
    count
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            count.checked_sub(1)
        })
        .is_ok()
}

impl Host for DeskHost {
    fn devices(&mut self) -> Result<Vec<Device>, OutputError> {
        self.0.held.store(true, Ordering::Relaxed);
        drop(self.0.gate.lock().unwrap());
        if self.0.is_mute.load(Ordering::Relaxed) {
            return Err(OutputError("no answer".into()));
        }
        let state = self.0.state.lock().unwrap();
        let devices = state.devices.iter();
        Ok(devices.map(|(device, _)| device.clone()).collect())
    }

    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>) {
        self.0.state.lock().unwrap().changed = Some(changed);
    }

    fn open(
        &mut self,
        id: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError> {
        assert!(!take(&self.0.panics), "a device that panics");
        let desk = self.0.clone();
        let mut state = desk.state.lock().unwrap();
        if state.refuse > 0 {
            state.refuse -= 1;
            return Err(OutputError("busy".into()));
        }
        let rate = state.devices.iter().find(|(device, _)| &device.id == id);
        let rate = rate.ok_or(OutputError("gone".into()))?.1;
        self.0.opened.fetch_add(1, Ordering::Relaxed);
        if take(&self.0.dies) {
            lost();
        }
        state.open = Some((id.clone(), lost));

        let mut renderer = renderer(rate);
        let stop = Arc::new(AtomicBool::new(false));
        let (desk, stopped) = (self.0.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut block = [0.0; 2 * BLOCK];
            while !stopped.load(Ordering::Relaxed) {
                let stop_at = desk.stop_at.load(Ordering::Relaxed);
                if stop_at > 0 && desk.recorded.lock().unwrap().len() >= stop_at {
                    sleep(Duration::from_millis(1));
                    continue;
                }
                let impatient = desk.impatient.load(Ordering::Relaxed);
                let (ready, count) = allocations(|| {
                    let ready = renderer.is_ready(BLOCK) || impatient;
                    if ready {
                        renderer.render(&mut block, 2, Duration::ZERO);
                    }
                    ready
                });
                desk.allocations.fetch_add(count, Ordering::Relaxed);
                if ready {
                    desk.recorded.lock().unwrap().extend(block);
                }
                sleep(Duration::from_millis(if impatient { 10 } else { 1 }));
            }
        });
        Ok(Box::new(DeskStream {
            stop,
            thread: Some(thread),
        }))
    }
}

struct Rig {
    engine: Engine,
    events: Receiver<Event>,
    desk: Arc<Desk>,
}

fn device(name: &str, is_default: bool) -> Device {
    Device {
        id: DeviceId(name.into()),
        name: name.into(),
        is_default,
    }
}

impl Rig {
    fn new(devices: &[(&str, u32)]) -> Self {
        let desk = Arc::new(Desk::default());
        desk.state.lock().unwrap().devices = devices
            .iter()
            .enumerate()
            .map(|(index, (name, rate))| (device(name, index == 0), *rate))
            .collect();
        let (sender, events) = channel();
        let host = desk.clone();
        let engine = Engine::with_host(
            move || Ok(DeskHost(host)),
            move |event| {
                let _ = sender.send(event);
            },
        )
        .unwrap();
        Self {
            engine,
            events,
            desk,
        }
    }

    /// Lets the device play no more than this in total, until `go_on`.
    fn stop_after(&self, time: Duration) {
        let samples = (time.as_secs_f64() * f64::from(2 * RATE)) as usize;
        self.desk.stop_at.store(samples, Ordering::Relaxed);
    }

    fn go_on(&self) {
        self.desk.stop_at.store(0, Ordering::Relaxed);
    }

    /// The first event that `wanted` takes, and what came before.
    fn until<T>(&self, wanted: impl Fn(&Event) -> Option<T>) -> T {
        let mut before = Vec::new();
        loop {
            match self.events.recv_timeout(Duration::from_secs(10)) {
                Ok(event) => match wanted(&event) {
                    Some(result) => return result,
                    None => before.push(event),
                },
                Err(_) => panic!("only came: {before:?}"),
            }
        }
    }

    fn until_state(&self, state: State) {
        self.until(|event| matches!(event, Event::State(s) if *s == state).then_some(()));
    }

    fn until_started(&self, id: TrackId) {
        self.until(|event| match event {
            Event::Started(track) => {
                assert_eq!(*track, id);
                Some(())
            }
            _ => None,
        });
    }

    fn until_finished(&self, id: TrackId) {
        self.until(|event| match event {
            Event::Finished(track) => {
                assert_eq!(*track, id);
                Some(())
            }
            Event::Failed { error, .. } => panic!("{error}"),
            _ => None,
        });
    }

    /// Waits until this much more was played.
    fn listen(&self, time: Duration) {
        let samples = || self.desk.recorded.lock().unwrap().len();
        let wanted = samples() + (time.as_secs_f64() * f64::from(2 * RATE)) as usize;
        while samples() < wanted {
            sleep(Duration::from_millis(1));
        }
    }

    /// What was played, without the silence around it.
    fn heard(&self) -> Vec<f32> {
        // What is still in the limiter comes out a bit later.
        self.listen(Duration::from_millis(30));
        assert_eq!(self.desk.allocations.load(Ordering::Relaxed), 0);
        let recorded = self.desk.recorded.lock().unwrap();
        let loud = |sample: &f32| *sample != 0.0;
        let first = recorded.iter().position(loud).unwrap();
        let last = recorded.iter().rposition(loud).unwrap();
        recorded[first / 2 * 2..last / 2 * 2 + 2].to_vec()
    }

    fn change_devices(&self, change: impl FnOnce(&mut Vec<(Device, u32)>)) {
        let mut state = self.desk.state.lock().unwrap();
        change(&mut state.devices);
        if let Some((open, _)) = &state.open
            && !state.devices.iter().any(|(device, _)| device.id == *open)
        {
            let (_, lost) = state.open.take().unwrap();
            lost();
        }
        state.changed.as_ref().unwrap()();
    }

    /// Keeps the engine's thread busy until the result is dropped.
    fn hold(&self) -> MutexGuard<'_, ()> {
        let gate = self.desk.gate.lock().unwrap();
        self.desk.held.store(false, Ordering::Relaxed);
        self.change_devices(|_| {});
        while !self.desk.held.load(Ordering::Relaxed) {
            sleep(Duration::from_millis(1));
        }
        gate
    }
}

fn track(id: TrackId, file: Vec<u8>) -> Track {
    from_source(id, Memory::complete(file))
}

fn from_source(id: TrackId, source: Arc<Memory>) -> Track {
    Track {
        id,
        source,
        part: Part::default(),
        from: Duration::ZERO,
        loudness: None,
        joins: false,
    }
}

fn decode(file: Vec<u8>) -> Vec<f32> {
    let interrupt = Arc::new(Interrupt::default());
    let mut decoder = Decoder::open(SourceReader::new(Memory::complete(file), interrupt)).unwrap();
    let mut samples = Vec::new();
    while decoder.read(&mut samples).unwrap() {}
    samples
}

fn worst(a: &[f32], b: &[f32]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0, f32::max)
}

/// The second difference of a tone nowhere exceeds this; a click does.
fn check_smooth(samples: &[f32], frequency: f64, amplitude: f64) {
    let step = std::f64::consts::TAU * frequency / f64::from(RATE);
    // Fades of 10 ms add a little.
    let most = amplitude * step * step + 2.0 * amplitude * step / 480.0 + 1e-3;
    let samples = left(samples);
    let (at, rough) = samples
        .windows(3)
        .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    assert!(
        rough < most,
        "a click of {rough} at {at} of {}, not {most}",
        samples.len()
    );
}

#[test]
fn the_parts_of_one_file_are_tracks_of_their_own() {
    // Where sheets cut: at whole frames of a CD, 75 of which are a second.
    let frames = |count: u64| Duration::from_nanos(count * 1_000_000_000 / 75);
    let cut = |frames: usize| 2 * frames * 588;
    let file = tone(TONE, 44_100, 0.5, 0, 3 * 44_100);
    let source = Memory::complete(wav(44_100, &file));
    let part = |id, start, end: Option<u64>| Track {
        part: Part {
            start: frames(start),
            end: end.map(frames),
        },
        ..from_source(id, source.clone())
    };
    let rig = Rig::new(&[("speakers", 44_100)]);
    rig.engine.play(part(1, 40, Some(101)), None);
    rig.engine.set_next(Some((part(2, 101, Some(172)), None)));
    let length = rig.until(|event| match event {
        Event::Opened { track: 1, format } => Some(format.duration),
        _ => None,
    });
    assert_eq!(length, Some(crate::decode::duration(61 * 588, 44_100)));
    rig.until_started(1);
    rig.until_finished(1);
    rig.until_started(2);
    rig.until_finished(2);
    let heard = rig.heard();
    let expected = &file[cut(40)..cut(172)];
    let first = expected.iter().position(|&sample| sample != 0.0).unwrap();
    let expected = &expected[first / 2 * 2..];
    assert!(expected.len().abs_diff(heard.len()) <= 2);
    assert!(worst(&heard, expected) < 1e-6);

    // The last one lasts until the end of the file. A place in it counts from
    // its own start.
    let rig = Rig::new(&[("speakers", 44_100)]);
    let mut last = part(3, 200, None);
    last.from = frames(15);
    rig.engine.play(last, None);
    rig.until_started(3);
    rig.until_finished(3);
    let played = rig.heard().len() / 2;
    assert!(played.abs_diff(10 * 588) < 3, "{played}");
}

#[test]
fn tracks_of_every_format_join_without_a_seam() {
    let parts = tone(TONE, 44_100, 0.5, 0, CUT + SECOND);
    let wavs = [
        wav(44_100, &parts[..2 * CUT]),
        wav(44_100, &parts[2 * CUT..]),
    ];
    for format in ["mp3", "m4a", "flac", "ogg", "wav"] {
        for rate in [48_000, 44_100] {
            let files = match format {
                "wav" => wavs.clone(),
                _ => ["first", "second"].map(|half| audio(&format!("{half}.{format}"))),
            };
            let rig = Rig::new(&[("speakers", rate)]);
            let [first, second] = files.clone();
            rig.engine.play(track(1, first), None);
            // Both are there well before the first one is over.
            rig.stop_after(Duration::from_millis(300));
            rig.engine.set_next(Some((track(2, second), None)));
            let missing = Cell::new(2);
            rig.until(|event| {
                if matches!(event, Event::Started(1) | Event::Opened { track: 2, .. }) {
                    missing.set(missing.get() - 1);
                }
                (missing.get() == 0).then_some(())
            });
            rig.go_on();
            rig.until_finished(1);
            rig.until_started(2);
            rig.until_finished(2);
            let heard = rig.heard();

            // The same as if both had been one recording from the start.
            let mut expected = Vec::new();
            let mut resampler = Resampler::new(44_100, rate);
            for file in files {
                resampler.push(&decode(file), &mut expected);
            }
            resampler.finish(&mut expected);
            let first = expected.iter().position(|&sample| sample != 0.0).unwrap();
            let expected = &expected[first / 2 * 2..];
            assert!(
                expected.len().abs_diff(heard.len()) <= 2,
                "{format} at {rate}"
            );
            assert_eq!(worst(&heard, expected), 0.0, "{format} at {rate}");

            // And how close that is to the tone that was cut in two.
            let cut = CUT * rate as usize / 44_100;
            let around = left(&heard[2 * (cut - 2400)..2 * (cut + 2400)]);
            let found = fit(&around, TONE, rate);
            let noise = db(found.rest * 2f64.sqrt() / found.amplitude);
            println!("{format} at {rate} Hz: noise within 50 ms of the seam {noise:.1} dB");
            let most = match format {
                "mp3" => -35.0,
                "m4a" | "ogg" => -25.0,
                _ => -80.0,
            };
            assert!(noise < most, "{format} at {rate}: {noise} dB");
        }
    }
}

#[test]
fn a_crossfade_keeps_the_power_and_changes_the_track_at_its_start() {
    let rig = Rig::new(&[("speakers", RATE)]);
    let crossfade = Crossfade {
        duration: Duration::from_secs(1),
        curve: Curve::EqualPower,
    };
    let file = |frequency| wav(44_100, &tone(frequency, 44_100, 0.4, 0, 3 * 44_100));
    rig.engine.play(track(1, file(1000.0)), None);
    rig.engine
        .set_next(Some((track(2, file(1700.0)), Some(crossfade))));
    rig.until_started(1);
    rig.until_finished(1);
    rig.until_started(2);
    let place = rig.engine.position().unwrap();
    assert_eq!(place.track, 2);
    assert!(place.at < Duration::from_secs(1), "{place:?}");
    rig.until_finished(2);
    let heard = left(&rig.heard());
    assert!(
        heard.len().abs_diff(5 * RATE as usize) < 10,
        "{}",
        heard.len()
    );
    for (index, window) in heard.as_chunks::<480>().0.iter().enumerate() {
        let power = rms(window) * 2f64.sqrt() / 0.4;
        assert!(
            (power - 1.0).abs() < 0.02,
            "{power} after {index} hundredths"
        );
    }
}

#[test]
fn a_seek_lands_on_the_sample_without_a_click() {
    // Slower than the fades, so that every sample tells its place.
    let frames = 6 * RATE as usize;
    let samples: Vec<f32> = (0..frames)
        .flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2])
        .collect();
    let rig = Rig::new(&[("speakers", RATE)]);
    let paused = [false, true];
    for (id, pause) in paused.into_iter().enumerate() {
        rig.engine.play(track(id as u64, wav(RATE, &samples)), None);
        rig.until_started(id as u64);
        if pause {
            rig.engine.pause();
            rig.until_state(State::Paused);
            // The fade is still heard.
            rig.listen(Duration::from_millis(50));
        }
        let to = Duration::from_millis(3210);
        rig.engine.seek(to);
        assert_eq!(rig.engine.position().unwrap().at, to);
        if pause {
            sleep(Duration::from_millis(100));
            assert_eq!(rig.engine.position().unwrap().at, to);
            rig.engine.resume();
        }
        rig.until_finished(id as u64);
        let heard = rig.heard();
        let place = RATE as usize * 321 / 100;
        // From the end back to where it differs: that is where it came in.
        let same = heard
            .iter()
            .rev()
            .zip(samples.iter().rev())
            .take_while(|(a, b)| a == b)
            .count()
            / 2;
        let came_in = frames - same;
        println!("sought {place}, unchanged from {came_in}");
        // The fade takes 480 samples, and its last step is full volume.
        assert!((place + 479..=place + 480).contains(&came_in), "{came_in}");
    }
}

#[test]
fn a_slow_source_only_makes_it_wait() {
    let frames = 4 * RATE as usize;
    let samples = tone(TONE, RATE, 0.5, 0, frames);
    let file = wav(RATE, &samples);
    let size = file.len();
    let source = Memory::partial(file, 20);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.impatient.store(true, Ordering::Relaxed);
    rig.engine.play(from_source(1, source.clone()), None);
    rig.until_state(State::Loading);
    source.arrive(size / 2);
    rig.until_state(State::Playing);
    rig.until_state(State::Loading);
    let stuck = rig.engine.position().unwrap().at;
    // Up to a packet is missing at the end, and up to a block is not heard yet.
    assert!(stuck.abs_diff(Duration::from_secs(2)) < Duration::from_millis(50));
    assert_eq!(rig.engine.stats().starved, 1);
    sleep(Duration::from_millis(50));
    source.arrive(size);
    rig.until_state(State::Playing);
    rig.until_finished(1);

    let heard = rig.heard();
    check_smooth(&heard, TONE, 0.5);
    // Nothing is missing: without the silence it is as long as the file.
    let silence = heard
        .chunk_by(|a, b| (*a == 0.0) == (*b == 0.0))
        .filter(|run| run[0] == 0.0 && run.len() > 100)
        .map(<[f32]>::len)
        .sum::<usize>();
    let played = (heard.len() - silence) / 2;
    println!("{played} of {frames} frames, {silence} samples of silence between");
    assert!(silence > 0 && played.abs_diff(frames) < 4, "{played}");
}

#[test]
fn nothing_has_to_wait_for_a_source_that_hangs() {
    let file = wav(RATE, &tone(TONE, RATE, 0.5, 0, 4 * RATE as usize));
    let size = file.len();
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.impatient.store(true, Ordering::Relaxed);

    // While it is opened.
    let stuck = Memory::partial(file.clone(), 0);
    rig.engine.play(from_source(1, stuck.clone()), None);
    rig.engine.play(track(2, file.clone()), None);
    rig.until_started(2);
    // The deck lets go of the source.
    let start = Instant::now();
    while Arc::strong_count(&stuck) > 1 {
        assert!(start.elapsed() < Duration::from_secs(5));
        sleep(Duration::from_millis(1));
    }

    // While it is read: back to a part that is there.
    let half = Memory::partial(file, size / 2);
    rig.engine.play(from_source(3, half.clone()), None);
    rig.until_started(3);
    rig.engine.seek(Duration::from_secs(3));
    rig.until_state(State::Loading);
    sleep(Duration::from_millis(50));
    rig.engine.seek(Duration::from_secs(1));
    rig.until_state(State::Playing);

    let start = Instant::now();
    rig.engine.seek(Duration::from_secs(3));
    drop(rig);
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_default_device_is_followed() {
    let samples = tone(TONE, RATE, 0.5, 0, 6 * RATE as usize);
    let rig = Rig::new(&[("speakers", RATE), ("headset", 44_100)]);
    rig.desk.state.lock().unwrap().devices.swap(0, 1);
    rig.engine.play(track(1, wav(RATE, &samples)), None);
    rig.until_started(1);
    let output = |name: &'static str| {
        rig.until(move |event| match event {
            Event::Output(Some(device)) => {
                assert_eq!(&*device.id.0, name);
                Some(())
            }
            _ => None,
        });
    };

    // Unplugged: on to the other one, which has another sample rate, and which
    // needs a moment.
    rig.listen(Duration::from_secs(1));
    let before = rig.engine.position().unwrap().at;
    rig.desk.state.lock().unwrap().refuse = 2;
    rig.change_devices(|devices| {
        devices.retain(|(device, _)| &*device.id.0 == "headset");
        devices[0].0.is_default = true;
    });
    output("headset");
    rig.until_state(State::Playing);
    let after = rig.engine.position().unwrap().at;
    assert!(after >= before, "from {before:?} to {after:?}");
    assert!(
        after - before < Duration::from_secs(1),
        "from {before:?} to {after:?}"
    );

    // Another default.
    rig.change_devices(|devices| {
        devices[0].0.is_default = false;
        devices.push((device("television", true), RATE));
    });
    output("television");

    // None left, and then one again.
    rig.change_devices(Vec::clear);
    rig.until_state(State::NoOutput);
    rig.engine.set_volume(0.5);
    assert!(rig.engine.devices().is_empty());
    rig.change_devices(|devices| devices.push((device("speakers", true), RATE)));
    output("speakers");
    rig.until_finished(1);
}

#[test]
fn a_system_that_cannot_tell_its_devices_has_those_from_before() {
    let samples = tone(TONE, RATE, 0.5, 0, RATE as usize);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, wav(RATE, &samples)), None);
    rig.until_started(1);
    rig.desk.is_mute.store(true, Ordering::Relaxed);
    // Until it was asked.
    drop(rig.hold());
    assert_eq!(rig.engine.devices(), [device("speakers", true)]);
    rig.until_finished(1);
}

#[test]
fn losing_the_chosen_device_pauses_and_it_is_used_again_when_it_is_back() {
    let samples = tone(TONE, RATE, 0.5, 0, 20 * RATE as usize);
    let rig = Rig::new(&[("speakers", RATE), ("headset", RATE)]);
    let headset = device("headset", false);
    rig.engine.select_device(Some(headset.id.clone()));
    rig.engine.play(track(1, wav(RATE, &samples)), None);
    let output = |wanted: Device| {
        rig.until(|event| match event {
            Event::Output(Some(device)) => {
                assert_eq!(*device, wanted);
                Some(())
            }
            _ => None,
        });
    };
    output(headset.clone());
    rig.until_started(1);

    let unplug = |devices: &mut Vec<(Device, u32)>| devices.truncate(1);
    rig.change_devices(unplug);
    rig.until(|event| matches!(event, Event::DeviceLost).then_some(()));
    rig.until_state(State::Paused);

    // Whoever goes on anyway hears it on the default device.
    rig.engine.resume();
    output(device("speakers", true));
    rig.until_state(State::Playing);
    rig.change_devices(|devices| devices.push((headset.clone(), RATE)));
    output(headset.clone());
    rig.until_state(State::Playing);

    // Back while paused: used once it goes on.
    rig.change_devices(unplug);
    rig.until_state(State::Paused);
    rig.change_devices(|devices| devices.push((headset.clone(), RATE)));
    sleep(SETTLE * 2);
    rig.engine.resume();
    output(headset);
    rig.until_state(State::Playing);
}

#[test]
fn a_long_pause_closes_the_output_and_loses_nothing() {
    let frames = 3 * RATE as usize;
    let samples = tone(TONE, RATE, 0.5, 0, frames);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, wav(RATE, &samples)), None);
    rig.until_started(1);
    rig.listen(Duration::from_millis(500));
    rig.engine.pause();
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    let at = rig.engine.position().unwrap().at;
    sleep(Duration::from_millis(50));
    assert_eq!(rig.engine.position().unwrap().at, at);
    rig.engine.resume();
    rig.until_state(State::Playing);
    rig.until_finished(1);
    let heard = rig.heard();
    check_smooth(&heard, TONE, 0.5);
}

/// The number and position of the first track that fails.
fn failed(rig: &Rig, id: TrackId) -> (Error, Duration) {
    rig.until(|event| match event {
        Event::Failed { track, error, at } => {
            assert_eq!(*track, id);
            Some((error.clone(), *at))
        }
        _ => None,
    })
}

#[test]
fn playing_stops_at_a_track_that_fails() {
    let short = || wav(RATE, &tone(TONE, RATE, 0.5, 0, RATE as usize));
    let rig = Rig::new(&[("speakers", RATE)]);
    let mut dolby = track(1, audio("dolby.mp4"));
    dolby.from = Duration::from_secs(1);
    rig.engine.play(dolby, None);
    rig.engine.set_next(Some((track(2, short()), None)));
    let (error, at) = failed(&rig, 1);
    assert!(matches!(error, Error::Unsupported(Unsupported::Dolby)));
    assert_eq!(at, Duration::from_secs(1));
    rig.until_state(State::Stopped);
    assert_eq!(rig.engine.position(), None);

    // One that is only next is no reason to stop.
    rig.engine.play(track(3, short()), None);
    rig.engine.set_next(Some((track(4, vec![0; 100]), None)));
    assert!(matches!(failed(&rig, 4), (Error::Unrecognized, _)));
    rig.until_finished(3);
    rig.until_state(State::Stopped);
    let samples = rig.heard().len() / 2;
    assert!(samples.abs_diff(RATE as usize) < 10, "{samples}");
}

#[test]
fn nothing_of_the_next_track_is_heard_after_one_that_breaks_off() {
    let file = |frequency| wav(RATE, &tone(frequency, RATE, 0.5, 0, 2 * RATE as usize));
    let crossfade = Crossfade {
        duration: Duration::from_millis(800),
        curve: Curve::EqualPower,
    };
    for crossfade in [None, Some(crossfade)] {
        let rig = Rig::new(&[("speakers", RATE)]);
        let whole = file(TONE);
        let size = whole.len();
        // Late enough for the crossfade to be due soon.
        let source = Memory::partial(whole, size / 2);
        rig.engine.play(from_source(1, source.clone()), None);
        rig.engine
            .set_next(Some((track(2, file(3.0 * TONE)), crossfade)));
        rig.until(|event| matches!(event, Event::Opened { track: 2, .. }).then_some(()));
        source.fail();
        let (error, at) = failed(&rig, 1);
        assert!(matches!(error, Error::Source(_)));
        // Up to a packet is missing, and a block is still on its way.
        assert!(
            at.abs_diff(Duration::from_secs(1)) < Duration::from_millis(45),
            "{at:?}"
        );
        rig.until_state(State::Stopped);

        // What was there played, up to the last whole packet, and only that.
        let heard = left(&rig.heard());
        assert!(
            heard.len().abs_diff(RATE as usize) < 1200,
            "{}",
            heard.len()
        );
        let end = &heard[heard.len() - 2400..];
        assert!(db(fit(end, 3.0 * TONE, RATE).amplitude) < -60.0);

        // It goes on when it is told to.
        rig.engine.play(track(3, file(TONE)), crossfade);
        rig.until_started(3);
    }
}

#[test]
fn a_track_that_is_cut_off_early_holds_nothing_up() {
    let file = || wav(RATE, &tone(TONE, RATE, 0.5, 0, 2 * RATE as usize));
    let rig = Rig::new(&[("speakers", RATE)]);
    // Just enough to start with.
    let size = file().len();
    rig.engine
        .play(from_source(1, Memory::partial(file(), size / 8)), None);
    rig.until_started(1);
    rig.engine.play(track(2, file()), None);
    rig.until_started(2);
    rig.until_finished(2);
}

#[test]
fn the_next_track_can_be_changed_until_the_last_moment() {
    let long = |frequency| wav(RATE, &tone(frequency, RATE, 0.5, 0, 3 * RATE as usize));
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, long(TONE)), None);
    rig.engine.set_next(Some((track(2, long(3000.0)), None)));
    rig.until_started(1);
    // Late enough for the first one to have handed over to the second.
    rig.stop_after(Duration::from_millis(2700));
    sleep(RING);
    rig.engine.set_next(Some((track(3, long(TONE)), None)));
    rig.until(|event| matches!(event, Event::Opened { track: 3, .. }).then_some(()));
    rig.go_on();
    rig.until_finished(1);
    rig.until_started(3);
    rig.until_finished(3);
    let heard = rig.heard();
    for block in heard.as_chunks::<{ 2 * BLOCK }>().0 {
        assert!(fit(&left(block), 3000.0, RATE).amplitude < 0.02);
    }
    // The first one fades out at its very end, and the third starts as it is.
    let start = 0.5 * std::f64::consts::TAU * TONE / f64::from(RATE);
    let samples = left(&heard);
    let mut bends = samples.windows(3).map(|w| w[0] - 2.0 * w[1] + w[2]);
    assert!(bends.all(|bend| bend.abs() < 1.1 * start));
}

#[test]
fn a_skip_with_a_crossfade_keeps_the_old_track_until_the_new_one_is_ready() {
    let long = |frequency| wav(RATE, &tone(frequency, RATE, 0.4, 0, 6 * RATE as usize));
    let crossfade = Some(Crossfade {
        duration: Duration::from_millis(500),
        curve: Curve::EqualPower,
    });
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.impatient.store(true, Ordering::Relaxed);
    rig.engine.play(track(1, long(1000.0)), None);
    rig.until_started(1);
    rig.listen(Duration::from_millis(500));

    let file = long(1700.0);
    let size = file.len();
    let source = Memory::partial(file, 0);
    rig.engine.play(from_source(2, source.clone()), crossfade);
    rig.until_state(State::Loading);
    assert_eq!(rig.engine.position().unwrap().track, 2);
    rig.listen(Duration::from_millis(500));
    source.arrive(size);
    rig.until_started(2);
    rig.listen(Duration::from_secs(1));
    // Twice in a row: the one that never got to play is forgotten.
    rig.engine
        .play(from_source(3, Memory::partial(vec![0; 9], 0)), crossfade);
    rig.engine.play(track(4, long(1000.0)), crossfade);
    rig.until_started(4);
    rig.listen(Duration::from_secs(1));

    let heard = left(&rig.heard());
    for (index, window) in heard.as_chunks::<480>().0.iter().enumerate() {
        let power = rms(window) * 2f64.sqrt() / 0.4;
        assert!(
            (power - 1.0).abs() < 0.03,
            "{power} after {index} hundredths"
        );
    }
}

#[test]
fn loudness_is_evened_out_as_far_as_the_peaks_allow() {
    let correction = |integrated, peak| Loudness { integrated, peak }.correction(-14.0);
    assert_eq!(correction(-8.0, Some(1.2)), -6.0);
    assert_eq!(correction(-14.0, None), 0.0);
    assert_eq!(correction(-20.0, Some(0.1)), 6.0);
    // To a decibel below full scale, and three more for the limiter.
    assert!((correction(-20.0, Some(0.707_945_8)) - 5.0).abs() < 1e-4);
    assert_eq!(correction(-20.0, Some(1.5)), 0.0);
    assert_eq!(correction(-20.0, None), 2.0);
    assert_eq!(correction(-40.0, Some(0.01)), 12.0);
    assert_eq!(correction(f32::NEG_INFINITY, Some(0.0)), 0.0);

    let rig = Rig::new(&[("speakers", RATE)]);
    let mut loud = track(1, wav(RATE, &tone(TONE, RATE, 0.5, 0, 4 * RATE as usize)));
    loud.loudness = Some(Loudness {
        integrated: -8.0,
        peak: Some(0.5),
    });
    rig.engine.play(loud, None);
    rig.until_started(1);
    rig.listen(Duration::from_secs(1));
    rig.engine.set_normalization(Some(-14.0));
    rig.until_finished(1);
    let heard = rig.heard();
    check_smooth(&heard, TONE, 0.5);
    let level = |samples: &[f32]| fit(&left(samples), TONE, RATE).amplitude;
    assert!((level(&heard[..9600]) - 0.5).abs() < 1e-3);
    let quiet = level(&heard[heard.len() - 9600..]);
    assert!((db(quiet / 0.5) + 6.0).abs() < 0.01, "{quiet}");
}

/// The level of a tone, which says how loud the track is at every hundredth of a
/// second.
fn levels(heard: &[f32]) -> Vec<f64> {
    let blocks = heard.as_chunks::<{ 2 * BLOCK }>().0.iter();
    blocks
        .map(|block| rms(&left(block)) * 2f64.sqrt())
        .collect()
}

#[test]
fn loudness_that_becomes_known_later_comes_in_slowly() {
    let known = |integrated| {
        Some(Loudness {
            integrated,
            peak: Some(1.0),
        })
    };
    // The guess is that the first one has to be turned down more than it has.
    let file = |seconds| wav(RATE, &tone(TONE, RATE, 0.5, 0, seconds * RATE as usize));
    let guessed = |id, seconds| Track {
        loudness: known(-9.0),
        ..track(id, file(seconds))
    };
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.stop_after(Duration::from_secs(1));
    rig.engine.set_normalization(Some(-14.0));
    rig.engine.play(guessed(1, 5), None);
    rig.engine.set_next(Some((guessed(2, 1), None)));
    rig.until(|event| matches!(event, Event::Opened { track: 2, .. }).then_some(()));
    rig.listen(Duration::from_millis(900));
    rig.engine.set_loudness(1, known(-12.0));
    rig.engine.set_loudness(2, known(-20.0));
    // Of a track that is not there any more.
    rig.engine.set_loudness(7, known(0.0));
    rig.go_on();
    rig.until_finished(1);
    rig.until_finished(2);
    let heard = rig.heard();
    check_smooth(&heard[..2 * 4 * RATE as usize], TONE, 0.5);

    let gain = |db: f32| 0.5 * f64::from(amplitude(db));
    let levels = levels(&heard);
    let (first, second) = levels.split_at(500);
    assert!((first[50] - gain(-5.0)).abs() < 1e-3, "{}", first[50]);
    assert!((first[490] - gain(-2.0)).abs() < 1e-3, "{}", first[490]);
    let change = (gain(-2.0) - gain(-5.0)) / 200.0;
    for (at, pair) in first.windows(2).enumerate() {
        let step = pair[1] - pair[0];
        assert!(step > -1e-4 && step < 1.1 * change, "{step} at {at}");
    }
    let changing = first
        .iter()
        .filter(|level| (gain(-5.0) + 1e-3..gain(-2.0) - 1e-3).contains(*level));
    assert!(changing.count().abs_diff(200) < 5);
    // It had not begun, so nobody hears it change: it is right at once.
    let up = gain(2.0);
    let right = second[1..95].iter().all(|level| (level - up).abs() < 1e-3);
    assert!(right, "{second:?}");
}

#[test]
fn seeking_again_while_the_first_seek_waits_still_leads_there() {
    let name = "sweep-vbr.mp3";
    let whole = decode(audio(name));
    let file = audio(name);
    let size = file.len();
    let source = Memory::partial(file, size / 2);
    let rig = Rig::new(&[("speakers", 44_100)]);
    rig.desk.impatient.store(true, Ordering::Relaxed);
    rig.engine.play(from_source(1, source.clone()), None);
    rig.until_started(1);
    let to = Duration::from_secs(5);
    rig.engine.seek(to);
    rig.until_state(State::Loading);
    while !source.is_waited_for() {
        sleep(Duration::from_millis(1));
    }
    rig.engine.seek(to);
    // Time for the deck to take that in.
    sleep(Duration::from_millis(50));
    source.arrive(size);
    rig.until_finished(1);
    let heard = rig.heard();
    let same = heard
        .iter()
        .rev()
        .zip(whole.iter().rev())
        .take_while(|(a, b)| a == b)
        .count()
        / 2;
    let expected = whole.len() / 2 - 5 * 44_100 - 441;
    assert!(same.abs_diff(expected) < 3, "{same} instead of {expected}");
}

#[test]
fn a_next_track_that_is_changed_just_after_it_started() {
    let fade = Crossfade {
        duration: Duration::from_secs(1),
        curve: Curve::EqualPower,
    };
    thread::scope(|scope| {
        for crossfade in [Some(fade), None] {
            for replaced in [true, false] {
                scope.spawn(move || change_a_started_track(crossfade, replaced));
            }
        }
    });
}

fn change_a_started_track(crossfade: Option<Crossfade>, replaced: bool) {
    let file = |pitch, seconds| wav(RATE, &tone(pitch, RATE, 0.5, 0, seconds * RATE as usize));
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, file(1000.0, 6)), None);
    rig.engine
        .set_next(Some((track(2, file(3000.0, 4)), crossfade)));
    rig.until_started(1);
    rig.listen(Duration::from_millis(500));

    // The engine is busy while the second one starts.
    let busy = rig.hold();
    let unwanted = |samples: &[f32]| fit(&left(samples), 3000.0, RATE).amplitude > 0.02;
    while {
        let recorded = rig.desk.recorded.lock().unwrap();
        !unwanted(&recorded[recorded.len() - 2 * BLOCK..])
    } {
        sleep(Duration::from_millis(1));
    }
    let next = replaced.then(|| (track(3, file(1700.0, 2)), crossfade));
    rig.engine.set_next(next);
    drop(busy);

    rig.until_finished(1);
    if replaced {
        rig.until_started(3);
        assert_eq!(rig.engine.position().unwrap().track, 3);
        rig.until_finished(3);
    }
    rig.until_state(State::Stopped);
    rig.listen(Duration::from_secs(1));
    let heard = rig.heard();
    let blocks = heard.as_chunks::<{ 2 * BLOCK }>().0;
    let wrong = blocks.iter().filter(|block| unwanted(*block)).count();
    println!("the wrong one was heard for {wrong} hundredths");
    assert!(wrong < 150);
    if crossfade.is_some() {
        // The first one still fades out as it would have.
        let middle = fit(&left(&blocks[550]), 1000.0, RATE).amplitude;
        assert!((middle - 0.35).abs() < 0.03, "{middle}");
    }
}

#[test]
fn a_device_that_panics_or_stops_at_once_is_tried_again_after_a_while() {
    let file = || wav(RATE, &tone(TONE, RATE, 0.5, 0, RATE as usize));
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.panics.store(2, Ordering::Relaxed);
    rig.engine.play(track(1, file()), None);
    rig.until_finished(1);

    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.dies.store(u32::MAX, Ordering::Relaxed);
    let start = Instant::now();
    rig.engine.play(track(1, file()), None);
    rig.until(|event| matches!(event, Event::OutputFailed(_)).then_some(()));
    assert_eq!(rig.desk.opened.load(Ordering::Relaxed), RETRIES);
    assert!(start.elapsed() >= RETRY * (RETRIES - 1));
    rig.until_state(State::NoOutput);
    rig.desk.dies.store(0, Ordering::Relaxed);
    rig.change_devices(|_| {});
    rig.until_finished(1);
}

#[test]
fn a_file_that_does_not_tell_its_length_is_crossed_over_from_in_full() {
    let fade = Duration::from_secs(3);
    let crossfade = Crossfade {
        duration: fade,
        curve: Curve::EqualPower,
    };
    let rig = Rig::new(&[("speakers", 44_100)]);
    rig.engine.play(track(1, audio("sweep-bare.mp3")), None);
    let second = wav(44_100, &tone(TONE, 44_100, 0.5, 0, 8 * 44_100));
    rig.engine
        .set_next(Some((track(2, second), Some(crossfade))));
    rig.until_finished(1);
    rig.until_finished(2);
    let seconds = rig.heard().len() as f64 / 2.0 / 44_100.0;
    assert!((seconds - 11.0).abs() < 0.15, "{seconds} s");
}

#[test]
fn tracks_join_without_a_seam_at_every_speed() {
    let frames = RATE as usize;
    let whole = tone(TONE, RATE, 0.5, 0, 2 * frames);
    let (first, second) = whole.split_at(2 * frames);
    thread::scope(|scope| {
        for speed in [0.5, 1.5, 3.0] {
            scope.spawn(move || {
                let rig = Rig::new(&[("speakers", RATE)]);
                // As fast as a real device, so that waiting for data shows.
                rig.desk.impatient.store(true, Ordering::Relaxed);
                rig.engine.set_speed(speed);
                rig.engine.play(track(1, wav(RATE, first)), None);
                rig.engine
                    .set_next(Some((track(2, wav(RATE, second)), None)));
                rig.until_finished(1);
                rig.until_started(2);
                rig.until_finished(2);
                // The last of it was mixed ahead of time.
                rig.listen(Duration::from_millis(150));
                let heard = rig.heard();
                let seconds = heard.len() as f32 / 2.0 / RATE as f32;
                assert!((seconds - 2.0 / speed).abs() < 0.06, "{seconds} at {speed}");
                // At the end it may fade over into the silence.
                let heard = left(&heard[..heard.len() - 2 * 2400]);
                for (index, part) in heard.as_chunks::<480>().0.iter().enumerate() {
                    let level = rms(part) * 2f64.sqrt();
                    let line = format!("{level} after {index} hundredths at {speed}");
                    assert!((level - 0.5).abs() < 0.05, "{line}");
                }
                assert_eq!(rig.engine.stats().starved, 0);
            });
        }
    });
}

#[test]
fn speeding_up_does_not_run_dry() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.impatient.store(true, Ordering::Relaxed);
    let file = |seconds| wav(RATE, &tone(TONE, RATE, 0.5, 0, seconds * RATE as usize));
    rig.engine.play(track(1, file(8)), None);
    rig.engine.set_next(Some((track(2, file(1)), None)));
    rig.until_started(1);
    // The decoder has filled the ring and sleeps by now.
    rig.listen(Duration::from_millis(300));
    rig.engine.set_speed(3.0);
    rig.until_finished(1);
    rig.until_finished(2);
    assert_eq!(rig.engine.stats().starved, 0);
}

#[test]
fn a_crossfade_works_at_another_speed() {
    let rig = Rig::new(&[("speakers", RATE)]);
    let crossfade = Crossfade {
        duration: Duration::from_secs(1),
        curve: Curve::EqualPower,
    };
    let file = |frequency| wav(RATE, &tone(frequency, RATE, 0.4, 0, 3 * RATE as usize));
    rig.engine.set_speed(2.0);
    rig.engine.play(track(1, file(1000.0)), None);
    rig.engine
        .set_next(Some((track(2, file(1700.0)), Some(crossfade))));
    rig.until_finished(1);
    rig.until_finished(2);
    // The last of it was mixed ahead of time.
    rig.listen(Duration::from_millis(150));
    let heard = left(&rig.heard());
    let seconds = heard.len() as f64 / f64::from(RATE);
    assert!((seconds - 2.5).abs() < 0.06, "{seconds}");
    for (index, window) in heard.as_chunks::<960>().0.iter().enumerate() {
        let power = rms(window) * 2f64.sqrt() / 0.4;
        assert!((power - 1.0).abs() < 0.2, "{power} after {index} fiftieths");
    }
}
