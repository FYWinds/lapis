use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicU32},
};

use super::*;
use crate::{
    Listener, MakeRenderer, Program, Unsupported,
    decode::Decoder,
    resample::Resampler,
    source::{Interrupt, SourceReader},
    testing::{
        LIMIT, MadeUpTime, Memory, TONE, allocations, audio, db, fit, left, rms, tone, until, wav,
    },
};

const RATE: u32 = 48_000;
const BLOCK: usize = 480;

/// In-memory audio devices. The open one only plays when the test tells it to.
#[derive(Default)]
struct Desk {
    state: Mutex<DeskState>,
    /// How often to panic instead of opening.
    panics: AtomicU32,
    /// How often to fail right after opening.
    dies: AtomicU32,
    opened: AtomicU32,
    /// Listing the devices fails.
    is_mute: AtomicBool,
}

#[derive(Default)]
struct DeskState {
    devices: Vec<(Device, u32)>,
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    open: Option<(DeviceId, Box<dyn Fn() + Send>)>,
    renderer: Option<(u32, Renderer)>,
    recorded: Vec<f32>,
    /// The length of `recorded` when the device was opened.
    opened_at: usize,
    /// The other programs with a running stream, by device.
    programs: Vec<(&'static str, &'static str)>,
    /// Set while the engine listens to them.
    listened: Option<Box<dyn Fn() + Send + Sync>>,
    polls: u32,
    /// How often a device was disconnected and connected again.
    reconnected: u32,
}

struct DeskHost(Arc<Desk>);

struct DeskStream(Arc<Desk>);

impl Stream for DeskStream {}

impl Drop for DeskStream {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().renderer = None;
    }
}

/// Decrements `count` and returns whether it was above zero.
fn take(count: &AtomicU32) -> bool {
    count
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |count| {
            count.checked_sub(1)
        })
        .is_ok()
}

impl Host for DeskHost {
    fn devices(&mut self) -> Result<Vec<Device>, OutputError> {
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
        let mut state = self.0.state.lock().unwrap();
        let rate = state.devices.iter().find(|(device, _)| &device.id == id);
        let rate = rate.ok_or(OutputError("gone".into()))?.1;
        self.0.opened.fetch_add(1, Ordering::Relaxed);
        if take(&self.0.dies) {
            lost();
        }
        state.open = Some((id.clone(), lost));
        state.opened_at = state.recorded.len();
        state.renderer = Some((rate, renderer(rate)));
        Ok(Box::new(DeskStream(self.0.clone())))
    }

    fn listener(&mut self, changed: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Listener>> {
        self.0.state.lock().unwrap().listened = Some(changed);
        Some(Box::new(DeskListener {
            desk: self.0.clone(),
            place: None,
        }))
    }
}

struct DeskListener {
    desk: Arc<Desk>,
    /// The device, and the value of `reconnected` at that time.
    place: Option<(DeviceId, u32)>,
}

impl Listener for DeskListener {
    fn set_device(&mut self, device: Option<&DeviceId>) -> bool {
        let reconnected = self.desk.state.lock().unwrap().reconnected;
        self.place = device.map(|device| (device.clone(), reconnected));
        true
    }

    fn poll(&mut self, heard: &mut dyn FnMut(&Program)) -> bool {
        let mut state = self.desk.state.lock().unwrap();
        state.polls += 1;
        let here = self.place.as_ref();
        // Windows reports nothing about a device after it was disconnected.
        let here = here.filter(|(_, reconnected)| *reconnected == state.reconnected);
        let mut is_running = false;
        for (device, name) in &state.programs {
            if here.is_some_and(|(here, _)| &*here.0 == *device) {
                is_running = true;
                heard(&Program {
                    file: (*name).into(),
                    name: (*name).into(),
                });
            }
        }
        is_running
    }
}

impl Drop for DeskListener {
    fn drop(&mut self) {
        self.desk.state.lock().unwrap().listened = None;
    }
}

/// An engine whose time only passes when audio is played or no output is open.
struct Rig {
    engine: Engine,
    events: Receiver<Event>,
    desk: Arc<Desk>,
    time: Arc<MadeUpTime>,
    /// Sources that may keep a track waiting.
    slow: RefCell<Vec<Arc<Memory>>>,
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
        Self::with_settings(devices, |_| None)
    }

    fn with_settings(
        devices: &[(&str, u32)],
        on_device: impl FnMut(&Device) -> Option<OutputSettings> + Send + 'static,
    ) -> Self {
        let desk = Arc::new(Desk::default());
        desk.state.lock().unwrap().devices = devices
            .iter()
            .enumerate()
            .map(|(index, (name, rate))| (device(name, index == 0), *rate))
            .collect();
        let (sender, events) = channel();
        let (host, time) = (desk.clone(), MadeUpTime::new());
        let engine = Engine::with_time(
            time.clone(),
            move || Ok(DeskHost(host)),
            on_device,
            move |event| {
                let _ = sender.send(event);
            },
        )
        .unwrap();
        Self {
            engine,
            events,
            desk,
            time,
            slow: RefCell::default(),
        }
    }

    /// Plays about 10 ms on the device without telling the engine. Returns false
    /// if no device is open, or if a deck is still about to deliver data. Does
    /// not wait for a deck that is itself waiting for its source.
    fn play_block(&self) -> bool {
        let is_dry = self.slow.borrow().iter().any(|it| it.is_waited_for());
        let mut state = self.desk.state.lock().unwrap();
        let Some((rate, renderer)) = &mut state.renderer else {
            return false;
        };
        let mut block = [0.0; 2 * BLOCK];
        let (is_ready, count) = allocations(|| {
            let is_ready = renderer.is_ready(BLOCK) || is_dry;
            if is_ready {
                renderer.render(&mut block, 2, Duration::ZERO);
            }
            is_ready
        });
        assert_eq!(count, 0, "memory was allocated or freed");
        if is_ready {
            let time = Duration::from_secs(BLOCK as u64) / *rate;
            state.recorded.extend(block);
            self.time.pass(time);
        }
        is_ready
    }

    /// Lets the engine finish its pending work, and then some time pass.
    fn step(&self) {
        let due = self.time.settle(&self.engine.orders);
        let is_open = self.desk.state.lock().unwrap().renderer.is_some();
        if is_open {
            self.play_block();
        } else if let Some(due) = due {
            self.time
                .pass(due.saturating_duration_since(self.time.now()));
        }
    }

    fn run(&self, time: Duration) {
        let end = self.time.now() + time;
        until(|| {
            self.step();
            self.time.now() >= end
        });
    }

    /// Runs until the first event that `wanted` accepts.
    fn until<T>(&self, wanted: impl Fn(&Event) -> Option<T>) -> T {
        let mut found = None;
        until(|| {
            for event in self.events.try_iter() {
                // Shows how far the test got if it is stuck.
                println!("{event:?}");
                found = wanted(&event);
                if found.is_some() {
                    return true;
                }
            }
            self.step();
            false
        });
        found.unwrap()
    }

    fn until_state(&self, state: State) {
        self.until(|event| matches!(event, Event::State(s) if *s == state).then_some(()));
    }

    fn until_output(&self, name: &str) {
        self.until(|event| match event {
            Event::Output(Some(device)) => {
                assert_eq!(&*device.id.0, name);
                Some(())
            }
            _ => None,
        });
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

    /// Plays a track and sets the next one. Both are open before any time has
    /// passed.
    fn line_up(&self, first: Track, next: Track, crossfade: Option<Crossfade>) {
        let ids = vec![first.id, next.id];
        self.engine.play(first, None);
        self.engine.set_next(Some((next, crossfade)));
        self.until_open(ids);
    }

    /// Waits until the tracks are open or have failed to open. No time passes
    /// meanwhile.
    fn until_open(&self, mut missing: Vec<TrackId>) {
        while !missing.is_empty() {
            let event = self.events.recv_timeout(LIMIT).unwrap();
            if let Event::Opened { track, .. } | Event::Failed { track, .. } = event {
                missing.retain(|id| *id != track);
            }
        }
    }

    /// Returns what was played, without the silence before and after it.
    fn heard(&self) -> Vec<f32> {
        // Audio that is still in the limiter, or was mixed ahead of time, comes
        // out a bit later.
        self.run(Duration::from_millis(150));
        let recorded = &self.desk.state.lock().unwrap().recorded;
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

    /// Starts and stops the streams of other programs.
    fn set_programs(&self, programs: &[(&'static str, &'static str)]) {
        let mut state = self.desk.state.lock().unwrap();
        state.programs = programs.to_vec();
        if let Some(changed) = &state.listened {
            changed();
        }
    }

    fn until_program(&self, name: Option<&str>) {
        self.until(|event| match event {
            Event::Program(program) => {
                assert_eq!(program.as_ref().map(|program| &*program.name), name);
                Some(())
            }
            _ => None,
        });
    }

    /// Creates a track whose source can run out of data.
    fn slow(&self, id: TrackId, source: &Arc<Memory>) -> Track {
        self.slow.borrow_mut().push(source.clone());
        from_source(id, source.clone())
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

/// Creates a file with a tone that lasts `time` milliseconds.
fn sound(frequency: f64, amplitude: f64, time: usize) -> Vec<u8> {
    let frames = RATE as usize * time / 1000;
    wav(RATE, &tone(frequency, RATE, amplitude, 0, frames))
}

fn equal_power(time: u64) -> Option<Crossfade> {
    Some(Crossfade {
        duration: Duration::from_millis(time),
        curve: Curve::EqualPower,
    })
}

/// Checks that two tones of this amplitude are together as loud as either alone.
fn check_power(heard: &[f64], amplitude: f64) {
    for (index, window) in heard.as_chunks::<480>().0.iter().enumerate() {
        let power = rms(window) * 2f64.sqrt() / amplitude;
        let line = format!("{power} after {index} hundredths");
        assert!((power - 1.0).abs() < 0.03, "{line}");
    }
}

fn decode(file: Vec<u8>) -> Vec<f32> {
    let interrupt = Arc::new(Interrupt::default());
    let mut decoder = Decoder::open(SourceReader::new(Memory::complete(file), interrupt)).unwrap();
    let mut samples = Vec::new();
    while decoder.read(&mut samples).unwrap() {}
    samples
}

/// Checks that the second difference stays below the maximum of the tone. A
/// click exceeds it.
fn check_smooth(heard: &[f32]) {
    let step = std::f64::consts::TAU * TONE / f64::from(RATE);
    // Fades of 10 ms add a little.
    let most = 0.5 * step * step + step / 480.0 + 1e-3;
    let bends = left(heard);
    let bends = bends.windows(3).map(|w| (w[0] - 2.0 * w[1] + w[2]).abs());
    let rough = bends.fold(0.0, f64::max);
    assert!(rough < most, "a click of {rough}, not {most}");
}

/// `expected` may start with silence, which is not in `heard`.
fn check_same(heard: &[f32], expected: &[f32]) {
    let first = expected.iter().position(|&sample| sample != 0.0).unwrap();
    let expected = &expected[first / 2 * 2..];
    let lengths = (heard.len(), expected.len());
    assert!(lengths.0.abs_diff(lengths.1) <= 2, "{lengths:?}");
    let off = heard.iter().zip(expected).map(|(a, b)| (a - b).abs());
    let worst = off.fold(0.0, f32::max);
    assert!(worst < 1e-6, "off by {worst}");
}

#[test]
fn the_parts_of_one_file_are_tracks_of_their_own() {
    // Cue sheets cut at whole CD frames, and there are 75 of them per second.
    let frames = |count: u64| Duration::from_nanos(count * 1_000_000_000 / 75);
    let file = tone(TONE, 44_100, 0.5, 0, 172 * 588);
    let source = Memory::complete(wav(44_100, &file));
    let part = |id, start, end: Option<u64>| Track {
        part: Part {
            start: frames(start),
            end: end.map(frames),
        },
        ..from_source(id, source.clone())
    };
    let rig = Rig::new(&[("speakers", 44_100)]);
    rig.line_up(part(1, 40, Some(101)), part(2, 101, None), None);
    rig.until_finished(1);
    rig.until_finished(2);
    check_same(&rig.heard(), &file[2 * 40 * 588..]);
}

#[test]
fn tracks_join_without_a_seam() {
    for rate in [48_000, 44_100] {
        let files = ["first.mp3", "second.mp3"].map(audio);
        let rig = Rig::new(&[("speakers", rate)]);
        let [first, second] = files.clone();
        rig.engine.play(track(1, first), None);
        rig.until_started(1);
        // The whole track is decoded, but the next one can still be set.
        rig.time.until_parked(1);
        rig.engine.set_next(Some((track(2, second), None)));
        rig.until_open(vec![2]);
        rig.until_finished(1);
        rig.until_finished(2);

        // The result is the same as if both had been one recording.
        let mut expected = Vec::new();
        let mut resampler = Resampler::new(44_100, rate);
        for file in files {
            resampler.push(&decode(file), &mut expected);
        }
        resampler.finish(&mut expected);
        check_same(&rig.heard(), &expected);
    }
}

#[test]
fn a_crossfade_keeps_the_power_and_changes_the_track_at_its_start() {
    let rig = Rig::new(&[("speakers", RATE)]);
    // Longer than what is decoded ahead of time.
    let file = |frequency| wav(44_100, &tone(frequency, 44_100, 0.4, 0, 5 * 44_100));
    // The crossfade is shortened to half of a track.
    let (first, next) = (track(1, file(1000.0)), track(2, file(1700.0)));
    rig.line_up(first, next, equal_power(4000));
    rig.until_finished(1);
    rig.until_started(2);
    assert_eq!(rig.engine.position().unwrap().track, 2);
    rig.until_finished(2);
    let heard = left(&rig.heard());
    let expected = 15 * RATE as usize / 2;
    assert!(heard.len().abs_diff(expected) < 10, "{}", heard.len());
    check_power(&heard, 0.4);
}

#[test]
fn a_seek_lands_on_the_sample_and_the_next_track_still_follows() {
    // A slow ramp, so that every sample identifies its position.
    let frames = 2 * RATE as usize;
    let samples: Vec<f32> = (0..frames)
        .flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2])
        .collect();
    for pause in [false, true] {
        let rig = Rig::new(&[("speakers", RATE)]);
        // The next track has another sample rate and keeps its duration.
        let next = wav(RATE / 2, &vec![-0.5; RATE as usize / 2]);
        rig.line_up(track(1, wav(RATE, &samples)), track(2, next), None);
        rig.until_started(1);
        if pause {
            rig.engine.pause();
            rig.until_state(State::Paused);
            // The fade is still audible.
            rig.run(Duration::from_millis(50));
        }
        let to = Duration::from_millis(1210);
        rig.engine.seek(to);
        assert_eq!(rig.engine.position().unwrap().at, to);
        if pause {
            rig.run(Duration::from_millis(50));
            assert_eq!(rig.engine.position().unwrap().at, to);
            rig.engine.resume();
        }
        rig.until_finished(1);
        rig.until_finished(2);

        let heard = rig.heard();
        let end = heard.iter().position(|sample| *sample < 0.0).unwrap();
        let (heard, next) = heard.split_at(end);
        let length = next.len() / 2;
        assert!(length.abs_diff(RATE as usize / 2) < 100, "{length}");
        // Compare backwards from the end to find where playback resumed.
        let both = heard.iter().rev().zip(samples.iter().rev());
        let same = both.take_while(|(a, b)| a == b).count() / 2;
        let (place, came_in) = (RATE as usize * 121 / 100, frames - same);
        // The fade takes 480 samples, and its last step is at full volume.
        assert!((place + 479..=place + 480).contains(&came_in), "{came_in}");
    }
}

#[test]
fn a_slow_source_only_makes_it_wait() {
    // The next track is the same audio again.
    let file = sound(TONE, 0.5, 1000);
    let frames = 2 * RATE as usize;
    let size = file.len();
    let source = Memory::partial(file.clone(), size * 3 / 10);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.line_up(rig.slow(1, &source), track(2, file), None);
    rig.until_state(State::Playing);
    rig.until_state(State::Loading);
    let stuck = rig.engine.position().unwrap().at;
    // Up to a packet is missing at the end, and up to a block is not audible yet.
    assert!(stuck.abs_diff(Duration::from_millis(300)) < Duration::from_millis(50));
    // A little more data is not enough to continue.
    source.arrive(size * 4 / 10);
    source.until_waits(2);
    rig.run(Duration::from_millis(100));
    source.arrive(size);
    rig.until_state(State::Playing);
    rig.until_finished(1);
    rig.until_finished(2);
    assert_eq!(rig.engine.stats().starved, 1);

    let heard = rig.heard();
    check_smooth(&heard);
    // Nothing is missing: without the silence, it is as long as both tracks.
    let silence = heard
        .chunk_by(|a, b| (*a == 0.0) == (*b == 0.0))
        .filter(|run| run[0] == 0.0 && run.len() > 100)
        .map(<[f32]>::len)
        .sum::<usize>();
    let played = (heard.len() - silence) / 2;
    assert!(silence > 0 && played.abs_diff(frames) < 4, "{played}");
}

#[test]
fn nothing_has_to_wait_for_a_source_that_hangs() {
    let file = sound(TONE, 0.5, 4000);
    let size = file.len();
    let rig = Rig::new(&[("speakers", RATE)]);

    // While the source is being opened.
    let stuck = Memory::partial(file.clone(), 0);
    rig.engine.play(from_source(1, stuck.clone()), None);
    stuck.until_waits(1);
    rig.engine.play(track(2, file.clone()), None);
    rig.until_started(2);
    // The deck releases the source.
    until(|| Arc::strong_count(&stuck) == 1);

    // While the source is being read: seek back to a part that is available.
    let half = Memory::partial(file, size / 2);
    rig.engine.play(rig.slow(3, &half), None);
    rig.until_started(3);
    half.until_waits(1);
    rig.engine.seek(Duration::from_secs(3));
    half.until_waits(2);
    rig.until_state(State::Loading);
    rig.engine.seek(Duration::from_secs(1));
    rig.until_state(State::Playing);
}

#[test]
fn seeking_again_while_the_first_seek_waits_still_leads_there() {
    let name = "sweep-vbr.mp3";
    let whole = decode(audio(name));
    let file = audio(name);
    let size = file.len();
    let source = Memory::partial(file, size / 2);
    let rig = Rig::new(&[("speakers", 44_100)]);
    rig.engine.play(rig.slow(1, &source), None);
    rig.until_started(1);
    // The deck is waiting with a full ring, or is already waiting for data.
    let to = Duration::from_secs(5);
    for _ in 0..2 {
        let waits = source.waits();
        rig.engine.seek(to);
        source.until_waits(waits + 1);
    }
    source.arrive(size);
    rig.until_finished(1);
    let heard = rig.heard();
    let both = heard.iter().rev().zip(whole.iter().rev());
    let same = both.take_while(|(a, b)| a == b).count() / 2;
    let expected = whole.len() / 2 - 5 * 44_100 - 441;
    assert!(same.abs_diff(expected) < 3, "{same} instead of {expected}");
}

#[test]
fn a_seek_counts_before_the_engine_has_the_track() {
    let desk = Arc::new(Desk::default());
    let (loading, is_loading) = channel();
    let (go_on, goes_on) = channel::<()>();
    let engine = Engine::with_time(
        MadeUpTime::new(),
        move || Ok(DeskHost(desk)),
        |_| None,
        // Stops the engine each time it has received a track.
        move |event| {
            if let Event::State(State::Loading) = event {
                let _ = loading.send(());
                let _ = goes_on.recv();
            }
        },
    )
    .unwrap();
    let file = sound(TONE, 0.5, 5000);
    engine.play(track(1, file.clone()), None);
    is_loading.recv_timeout(LIMIT).unwrap();

    let to = Duration::from_secs(3);
    engine.stop();
    let from = Duration::from_secs(1);
    engine.play(
        Track {
            from,
            ..track(2, file)
        },
        None,
    );
    engine.seek(to);
    go_on.send(()).unwrap();
    is_loading.recv_timeout(LIMIT).unwrap();
    // It has the track now, but has not processed the seek.
    let position = engine.position().unwrap();
    // Otherwise the engine would never quit.
    drop(go_on);
    assert_eq!((position.track, position.at), (2, to));
}

#[test]
fn a_track_that_loads_while_paused_waits_for_the_user() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.load(track(1, sound(TONE, 0.5, 500)));
    rig.until_open(vec![1]);
    let _ = rig.time.settle(&rig.engine.orders);
    // Without an output, nothing can be heard.
    assert_eq!(rig.desk.opened.load(Ordering::Relaxed), 0);
    rig.engine.resume();
    rig.until_started(1);
    rig.until_finished(1);
}

#[test]
fn the_default_device_is_followed() {
    let rig = Rig::new(&[("speakers", RATE), ("headset", 44_100)]);
    rig.engine.play(track(1, sound(TONE, 0.5, 2000)), None);
    rig.until_started(1);

    // Unplugged: continue on the other device, which has another sample rate.
    rig.run(Duration::from_millis(500));
    let before = rig.engine.position().unwrap().at;
    rig.change_devices(|devices| {
        devices.remove(0);
        devices[0].0.is_default = true;
    });
    rig.until_output("headset");
    rig.until_state(State::Playing);
    let after = rig.engine.position().unwrap().at;
    let further = Duration::ZERO..Duration::from_millis(50);
    assert!(after >= before && further.contains(&(after - before)));

    // If the system cannot list the devices, the previous list is kept.
    rig.desk.is_mute.store(true, Ordering::Relaxed);
    rig.change_devices(|_| {});
    rig.run(2 * SETTLE);
    assert_eq!(rig.engine.devices(), [device("headset", true)]);
    rig.desk.is_mute.store(false, Ordering::Relaxed);

    // No device is left, and then there is one again.
    rig.change_devices(Vec::clear);
    rig.until_state(State::NoOutput);
    rig.change_devices(|devices| devices.push((device("speakers", true), RATE)));
    rig.until_output("speakers");
    rig.until_finished(1);
}

#[test]
fn losing_the_chosen_device_pauses_and_it_is_used_again_when_it_is_back() {
    let rig = Rig::new(&[("speakers", RATE), ("headset", RATE)]);
    let headset = device("headset", false);
    rig.engine.select_device(Some(headset.id.clone()));
    rig.engine.play(track(1, sound(TONE, 0.5, 2000)), None);
    rig.until_output("headset");
    rig.until_started(1);

    rig.change_devices(|devices| devices.truncate(1));
    rig.until(|event| matches!(event, Event::DeviceLost).then_some(()));
    rig.until_state(State::Paused);

    // If the user resumes anyway, playback continues on the default device.
    rig.engine.resume();
    rig.until_output("speakers");
    rig.until_state(State::Playing);
    rig.change_devices(|devices| devices.push((headset, RATE)));
    rig.until_output("headset");
    rig.until_state(State::Playing);
}

/// The equalizer of the headset boosts the tone by 6 dB, which is a factor of 2.
#[test]
fn a_device_never_plays_with_the_settings_of_another() {
    const SPEAKERS: f64 = 0.8;
    const HEADSET: f64 = 0.1 * 2.0;
    let told = Arc::new(Mutex::new(Vec::new()));
    let on_device = {
        let told = told.clone();
        move |device: &Device| {
            told.lock().unwrap().push(device.name.to_string());
            let mut settings = OutputSettings {
                volume: 0.8,
                equalizer: Equalizer::default(),
            };
            if &*device.name == "headset" {
                settings.volume = 0.1;
                settings.equalizer.gains[5] = 20.0 * 2f32.log10();
            }
            Some(settings)
        }
    };
    let rig = Rig::with_settings(&[("speakers", RATE), ("headset", RATE)], on_device);
    // Checks everything that was played since the device was opened.
    let check = |device: &str, wanted: f64| {
        rig.until_output(device);
        rig.run(Duration::from_millis(200));
        let state = rig.desk.state.lock().unwrap();
        let heard = left(&state.recorded[state.opened_at..]);
        let loudest = heard.iter().fold(0.0, |most: f64, it| most.max(it.abs()));
        let line = format!("{loudest} on {device}");
        assert!(loudest < wanted * 0.5 * 1.03, "{line}");
        let tone = fit(&heard[heard.len() - RATE as usize / 10..], TONE, RATE);
        assert!((tone.amplitude / 0.5 / wanted - 1.0).abs() < 0.03, "{line}");
    };
    let headset = device("headset", false);

    rig.engine.play(track(1, sound(TONE, 0.5, 20_000)), None);
    check("speakers", SPEAKERS);
    // The user selects the other device, and the default one again.
    rig.engine.select_device(Some(headset.id.clone()));
    check("headset", HEADSET);
    rig.engine.select_device(None);
    check("speakers", SPEAKERS);
    // The default device changes.
    let make_default = |name: &str| {
        rig.change_devices(|devices| {
            for (device, _) in devices {
                device.is_default = &*device.name == name;
            }
        });
    };
    make_default("headset");
    check("headset", HEADSET);
    make_default("speakers");
    check("speakers", SPEAKERS);
    // The default device is unplugged and comes back.
    make_default("headset");
    check("headset", HEADSET);
    rig.change_devices(|devices| {
        devices.truncate(1);
        devices[0].0.is_default = true;
    });
    check("speakers", SPEAKERS);
    // The selected device is connected again.
    rig.engine.select_device(Some(headset.id.clone()));
    rig.change_devices(|devices| devices.push((headset, RATE)));
    check("headset", HEADSET);

    // Also without an open output.
    rig.engine.pause();
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    told.lock().unwrap().clear();
    rig.engine.select_device(None);
    rig.time.settle(&rig.engine.orders);
    assert_eq!(*told.lock().unwrap(), ["speakers"]);
    rig.engine.resume();
    check("speakers", SPEAKERS);
    assert_eq!(told.lock().unwrap().len(), 1);
}

#[test]
fn a_device_that_panics_or_stops_at_once_is_tried_again_after_a_while() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.panics.store(2, Ordering::Relaxed);
    rig.engine.play(track(1, sound(TONE, 0.5, 250)), None);
    rig.until_finished(1);

    let rig = Rig::new(&[("speakers", RATE)]);
    rig.desk.dies.store(u32::MAX, Ordering::Relaxed);
    let start = rig.time.now();
    rig.engine.play(track(1, sound(TONE, 0.5, 250)), None);
    rig.until(|event| matches!(event, Event::OutputFailed(_)).then_some(()));
    assert_eq!(rig.desk.opened.load(Ordering::Relaxed), RETRIES);
    assert!(rig.time.now() - start >= RETRY * (RETRIES - 1));
    rig.until_state(State::NoOutput);
    rig.desk.dies.store(0, Ordering::Relaxed);
    rig.change_devices(|_| {});
    rig.until_finished(1);
}

#[test]
fn a_long_pause_closes_the_output_and_loses_nothing() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, sound(TONE, 0.5, 1000)), None);
    rig.until_started(1);
    rig.run(Duration::from_millis(300));
    rig.engine.pause();
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    rig.engine.resume();
    rig.until_state(State::Playing);
    rig.until_finished(1);
    check_smooth(&rig.heard());
}

/// Waits until this track fails. Returns the error and the position.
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
    let short = || sound(TONE, 0.5, 250);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, audio("dolby.mp4")), None);
    rig.engine.set_next(Some((track(2, short()), None)));
    let (error, _) = failed(&rig, 1);
    assert!(matches!(error, Error::Unsupported(Unsupported::Dolby)));
    rig.until_state(State::Stopped);

    // If only the next track fails, the current one keeps playing.
    rig.line_up(track(3, short()), track(4, vec![0; 100]), None);
    rig.until_finished(3);
    rig.until_state(State::Stopped);
    let samples = rig.heard().len() / 2;
    assert!(samples.abs_diff(RATE as usize / 4) < 10, "{samples}");

    // The next track can still be set after the current one has ended.
    rig.engine.set_next(Some((track(5, short()), None)));
    rig.until_started(5);
}

#[test]
fn nothing_of_the_next_track_is_heard_after_one_that_breaks_off() {
    let rig = Rig::new(&[("speakers", RATE)]);
    let whole = sound(TONE, 0.5, 2000);
    let size = whole.len();
    let source = Memory::partial(whole, size / 2);
    let next = track(2, sound(3.0 * TONE, 0.5, 2000));
    rig.line_up(from_source(1, source.clone()), next, None);
    source.fail();
    let (error, at) = failed(&rig, 1);
    assert!(matches!(error, Error::Source(_)));
    // Up to a packet is missing, and one block is not audible yet.
    let off = at.abs_diff(Duration::from_secs(1));
    assert!(off < Duration::from_millis(45), "{at:?}");
    rig.until_state(State::Stopped);

    // The available data was played up to the last whole packet, and nothing else.
    let heard = left(&rig.heard());
    let length = heard.len();
    assert!(length.abs_diff(RATE as usize) < 1200, "{length}");
    let end = &heard[length - 2400..];
    assert!(db(fit(end, 3.0 * TONE, RATE).amplitude) < -60.0);

    // Playback starts again when it is requested.
    rig.engine.play(track(3, sound(TONE, 0.5, 250)), None);
    rig.until_started(3);
}

#[test]
fn a_skip_with_a_crossfade_keeps_the_old_track_until_the_new_one_is_ready() {
    let long = |frequency| sound(frequency, 0.4, 4000);
    let crossfade = equal_power(300);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, long(1000.0)), None);
    rig.until_started(1);

    let file = long(1700.0);
    let size = file.len();
    let source = Memory::partial(file, 0);
    rig.engine.play(from_source(2, source.clone()), crossfade);
    rig.until_state(State::Loading);
    assert_eq!(rig.engine.position().unwrap().track, 2);
    rig.run(Duration::from_millis(200));
    source.arrive(size);
    // Both the old track and the new one.
    rig.time.until_parked(2);
    rig.until_started(2);
    rig.run(Duration::from_millis(400));
    // Two skips in a row: the track that never started to play is dropped.
    rig.engine
        .play(from_source(3, Memory::partial(vec![0; 9], 0)), crossfade);
    rig.engine.play(track(4, long(1000.0)), crossfade);
    rig.time.until_parked(2);
    rig.until_started(4);
    rig.run(Duration::from_millis(400));
    check_power(&left(&rig.heard()), 0.4);
}

#[test]
fn a_next_track_that_is_changed_just_after_it_started() {
    for (crossfade, is_replaced) in [(equal_power(500), true), (None, false)] {
        let rig = Rig::new(&[("speakers", RATE)]);
        let first = track(1, sound(1000.0, 0.5, 2000));
        rig.line_up(first, track(2, sound(3000.0, 0.5, 2000)), crossfade);
        rig.until_started(1);

        // The engine does not know yet that the second track has started.
        let is_wrong = |block: &[f32]| fit(&left(block), 3000.0, RATE).amplitude > 0.02;
        until(|| {
            rig.play_block();
            let recorded = &rig.desk.state.lock().unwrap().recorded;
            is_wrong(&recorded[recorded.len() - 2 * BLOCK..])
        });
        let third = track(3, sound(1700.0, 0.5, 1000));
        rig.engine
            .set_next(is_replaced.then_some((third, crossfade)));

        rig.until_finished(1);
        if is_replaced {
            rig.until_started(3);
            rig.until_finished(3);
        }
        rig.until_state(State::Stopped);
        let heard = rig.heard();
        let blocks = heard.as_chunks::<{ 2 * BLOCK }>().0;
        let wrong = blocks.iter().filter(|block| is_wrong(*block)).count();
        assert!(wrong < 10, "the wrong one was heard for {wrong} hundredths");
        if crossfade.is_some() {
            // The first track still fades out as planned.
            let middle = fit(&left(&blocks[175]), 1000.0, RATE).amplitude;
            assert!((middle - 0.35).abs() < 0.03, "{middle}");
        }
    }
}

#[test]
fn a_quiet_track_is_not_turned_up_without_limit() {
    let correction = |integrated, peak| Loudness { integrated, peak }.correction(-14.0);
    assert_eq!(correction(-8.0, Some(1.2)), -6.0);
    // The peaks limit the gain, and so does `MOST_UP` for very quiet tracks.
    assert_eq!(correction(-20.0, Some(1.5)), 0.0);
    assert_eq!(correction(-40.0, Some(0.01)), 12.0);
    assert_eq!(correction(f32::NEG_INFINITY, Some(0.0)), 0.0);
}

#[test]
fn loudness_that_becomes_known_later_comes_in_slowly() {
    let known = |integrated| {
        Some(Loudness {
            integrated,
            peak: Some(1.0),
        })
    };
    // The estimate is too loud, so the tracks are turned down too far at first.
    let guessed = |id, time| Track {
        loudness: known(-9.0),
        ..track(id, sound(TONE, 0.5, time))
    };
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.set_normalization(Some(-14.0));
    rig.line_up(guessed(1, 3000), guessed(2, 1000), None);
    rig.until_started(1);
    rig.run(Duration::from_millis(500));
    rig.engine.set_loudness(1, known(-12.0));
    rig.engine.set_loudness(2, known(-20.0));
    // A track that the engine does not have.
    rig.engine.set_loudness(7, known(0.0));
    rig.until_finished(1);
    rig.until_finished(2);

    // The level at every hundredth of a second.
    let heard = rig.heard();
    let blocks = heard.as_chunks::<{ 2 * BLOCK }>().0.iter();
    let level = |block: &[f32; 2 * BLOCK]| rms(&left(block)) * 2f64.sqrt();
    let levels: Vec<f64> = blocks.map(level).collect();
    let (first, second) = levels.split_at(300);
    let gain = |db: f32| 0.5 * f64::from(amplitude(db));
    assert!((first[30] - gain(-5.0)).abs() < 1e-3, "{}", first[30]);
    assert!((first[290] - gain(-2.0)).abs() < 1e-3, "{}", first[290]);
    // At most a third of a decibel in a tenth of a second.
    for (at, pair) in first.windows(2).enumerate() {
        let step = db(pair[1] / pair[0]);
        assert!((-0.01..0.034).contains(&step), "{step} dB at {at}");
    }
    // The second track had not started yet, so its gain is right from the start.
    let up = gain(2.0);
    let right = second[1..95].iter().all(|level| (level - up).abs() < 1e-3);
    assert!(right, "{second:?}");
}

/// A deck that sleeps for too long would never wake up, because no time passes
/// while the device waits for it.
#[test]
fn a_fast_track_does_not_run_dry() {
    let whole = tone(TONE, RATE, 0.5, 0, 6 * RATE as usize);
    let (first, second) = whole.split_at(2 * 5 * RATE as usize);
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.set_speed(3.0);
    let next = track(2, wav(RATE, second));
    rig.line_up(track(1, wav(RATE, first)), next, None);
    rig.until_finished(1);
    rig.until_finished(2);
    let heard = rig.heard();
    let seconds = heard.len() as f32 / 2.0 / RATE as f32;
    assert!((seconds - 2.0).abs() < 0.06, "{seconds}");
    // At the end, it may fade into the silence.
    let heard = left(&heard[..heard.len() - 2 * 2400]);
    for (index, part) in heard.as_chunks::<480>().0.iter().enumerate() {
        let level = rms(part) * 2f64.sqrt();
        let line = format!("{level} after {index} hundredths");
        assert!((level - 0.5).abs() < 0.05, "{line}");
    }
}

#[test]
fn a_fade_out_and_back_in_makes_no_click_and_loses_nothing() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, sound(TONE, 0.5, 5000)), None);
    rig.until_started(1);
    rig.run(Duration::from_millis(300));
    let of_part = |part: &[f32]| rms(&left(part)) * 2f64.sqrt() / 0.5;
    // For a short time, and until the output is closed.
    for closes in [false, true] {
        let start = rig.desk.state.lock().unwrap().recorded.len();
        rig.engine.fade_out();
        if closes {
            rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
        } else {
            rig.run(Duration::from_millis(1500));
        }
        let half = start + RATE as usize;
        let recorded = rig.desk.state.lock().unwrap().recorded.clone();
        let level = of_part(&recorded[half - 2400..half + 2400]);
        assert!((0.4..0.6).contains(&level), "{level}");
        assert!(
            recorded[half + 2 * RATE as usize..]
                .iter()
                .all(|it| *it == 0.0)
        );

        let start = recorded.len();
        rig.engine.fade_in();
        rig.run(Duration::from_millis(1200));
        let recorded = rig.desk.state.lock().unwrap().recorded.clone();
        let half = start + RATE as usize;
        let level = of_part(&recorded[half - 2400..half + 2400]);
        assert!((0.35..0.65).contains(&level), "{level}");
    }
    rig.until_finished(1);
    let recorded = rig.heard();
    check_smooth(&recorded);
    let silent = |frame: &&[f32; 2]| frame.iter().all(|it| *it == 0.0);
    let gaps = recorded.as_chunks::<2>().0.chunk_by(|a, b| a == b);
    let gaps = gaps.filter(|gap| gap.len() > 480 && gap.iter().all(|it| silent(&it)));
    let played = recorded.len() / 2 - gaps.map(<[_]>::len).sum::<usize>();
    // What was in the limiter when the output was closed is played again.
    let whole = 5 * RATE as usize;
    assert!(played.abs_diff(whole) < 300, "{played} of {whole}");
}

#[test]
fn other_programs_only_count_on_the_device_of_the_music() {
    let rig = Rig::new(&[("speakers", RATE), ("headset", RATE)]);
    rig.engine.play(track(1, sound(TONE, 0.5, 60_000)), None);
    rig.until_started(1);
    rig.set_programs(&[("speakers", "video"), ("headset", "game")]);
    rig.run(Duration::from_secs(1));
    assert_eq!(rig.desk.state.lock().unwrap().polls, 0);

    rig.engine.listen(true);
    rig.until_program(Some("video"));
    rig.engine.select_device(Some(DeviceId("headset".into())));
    rig.until_program(Some("game"));
    rig.set_programs(&[]);
    rig.until_program(None);

    // Without a stream there is nothing to poll.
    let polls = || rig.desk.state.lock().unwrap().polls;
    let before = polls();
    rig.run(Duration::from_secs(5));
    assert_eq!(polls(), before);

    // While the music is paused, there is no output, but it still listens.
    rig.engine.fade_out();
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    rig.set_programs(&[("headset", "game")]);
    rig.until_program(Some("game"));
    rig.engine.listen(false);
    rig.until_program(None);
    assert!(rig.desk.state.lock().unwrap().listened.is_none());
}

/// Starts a preview. Both it and the current track are decoded as far as possible
/// before any time passes.
fn play_preview(rig: &Rig, track: Track) {
    rig.engine.play_preview(track);
    rig.time.until_parked(2);
}

fn until_preview(rig: &Rig, id: TrackId, wanted: fn(&PreviewEvent) -> bool) {
    rig.until(|event| match event {
        Event::Preview(track, event) if wanted(event) => {
            assert_eq!(*track, id);
            Some(())
        }
        _ => None,
    });
}

/// A track in which every sample identifies its position, and one that is all
/// below zero.
fn ramp_and_other() -> (Vec<f32>, Vec<u8>, Vec<u8>) {
    let frames = 6 * RATE as usize;
    let samples: Vec<f32> = (0..frames)
        .flat_map(|n| [0.1 + 0.8 * n as f32 / frames as f32; 2])
        .collect();
    let other = wav(RATE, &vec![-0.5; 6 * RATE as usize]);
    (samples.clone(), wav(RATE, &samples), other)
}

/// The frame of the ramp that is heard at the start of `heard`, if it is played
/// without any fade there.
fn place_in(ramp: &[f64], heard: &[f64]) -> Option<usize> {
    let run = heard.first_chunk::<50>()?;
    let guess = ((run[0] - 0.1) / 0.8 * ramp.len() as f64).round() as usize;
    let mut around = guess.saturating_sub(4)..guess + 5;
    around.find(|at| ramp[(*at).min(ramp.len())..].starts_with(run))
}

#[test]
fn the_current_track_waits_for_a_preview_and_misses_nothing() {
    let (ramp, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    rig.run(Duration::from_millis(700));

    // It keeps playing until the other one is ready.
    let size = other.len();
    let slow = Memory::partial(other, 0);
    rig.engine.play_preview(from_source(2, slow.clone()));
    slow.until_waits(1);
    let before = rig.engine.position().unwrap().at;
    rig.run(Duration::from_millis(200));
    assert!(rig.engine.position().unwrap().at > before);

    slow.arrive(size);
    rig.time.until_parked(2);
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.run(Duration::from_millis(500));
    let held = rig.engine.position().unwrap().at;
    rig.run(Duration::from_millis(1000));
    assert_eq!(rig.engine.position().unwrap().at, held);
    let at = rig.engine.preview_position().unwrap().at;
    assert!(at > Duration::from_millis(1400), "{at:?}");
    rig.engine.end_preview();
    rig.run(Duration::from_millis(900));
    rig.engine.stop();

    let heard = left(&rig.heard());
    let is_other = |sample: &f64| (sample + 0.5).abs() < 1e-6;
    let came = heard.iter().position(is_other).unwrap();
    let left_at = heard.iter().rposition(is_other).unwrap();
    // The last frame before the fade and the first one after it.
    let ramp = left(&ramp);
    let place = |at: usize| place_in(&ramp, &heard[at..]);
    let last = (0..came).rev().find_map(place).unwrap() + 49;
    let next = (left_at..heard.len()).find_map(place).unwrap();
    // The track is also played during both fades, and in the block that the other
    // one starts in.
    let faded = RATE as usize * (300 + 500) / 1000;
    assert!(
        (faded..faded + 130).contains(&(next - last)),
        "{last} to {next}"
    );
}

#[test]
fn a_preview_leaves_a_paused_track_alone() {
    let (_, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    rig.engine.pause();
    rig.until_state(State::Paused);
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    let at = rig.engine.position().unwrap().at;
    rig.desk.state.lock().unwrap().recorded.clear();

    let from = Duration::from_millis(1500);
    let other_track = Track {
        from,
        ..track(2, other)
    };
    // The deck of the first track stops for good once it notices that the output
    // is closed.
    rig.time.pass(RING);
    rig.engine.play_preview(other_track);
    rig.time.until_parked(1);
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Ended));
    rig.run(Duration::from_millis(500));
    assert!(left(&rig.heard()).iter().all(|sample| *sample <= 0.0));
    assert_eq!(rig.engine.position().unwrap().at, at);
}

#[test]
fn a_preview_moves_to_another_device_and_a_failure_ends_it() {
    let (_, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE), ("headset", 44_100)]);
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    let size = other.len();
    let source = Memory::partial(other, size * 2 / 3);
    rig.engine.play_preview(from_source(2, source.clone()));
    // It is read ahead of what is decoded.
    source.until_waits(1);
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.run(Duration::from_millis(500));

    rig.desk.state.lock().unwrap().recorded.clear();
    rig.change_devices(|devices| {
        devices.remove(0);
        devices[0].0.is_default = true;
    });
    rig.until_output("headset");
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.run(Duration::from_millis(200));
    // The current track is not heard in between.
    assert!(left(&rig.heard()).iter().all(|sample| *sample <= 0.0));

    source.fail();
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Failed(_)));
    rig.run(Duration::from_millis(700));
    let recorded = &rig.desk.state.lock().unwrap().recorded;
    assert!(*recorded.last().unwrap() > 0.0);
}

#[test]
fn losing_the_chosen_device_also_ends_a_preview() {
    let (_, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE), ("headset", RATE)]);
    rig.engine.select_device(Some(DeviceId("headset".into())));
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    play_preview(&rig, track(2, other));
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.change_devices(|devices| devices.truncate(1));
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::NoOutput));
    rig.until_state(State::Paused);
    assert!(rig.engine.preview_position().is_none());
}

#[test]
fn a_preview_that_opens_the_output_again_brings_back_the_current_track() {
    // While the engine is about to try again, and after it has given up.
    for gives_up in [false, true] {
        let (_, first, other) = ramp_and_other();
        let rig = Rig::new(&[("speakers", RATE)]);
        rig.engine.play(track(1, first), None);
        rig.until_started(1);
        rig.run(BRIEF);
        let size = other.len();
        let source = Memory::partial(other, 0);
        rig.engine.play_preview(from_source(2, source.clone()));
        source.until_waits(1);

        let failures = if gives_up { u32::MAX } else { 1 };
        rig.desk.panics.store(failures, Ordering::Relaxed);
        let (_, lost) = rig.desk.state.lock().unwrap().open.take().unwrap();
        lost();
        if gives_up {
            rig.until_state(State::NoOutput);
            rig.desk.panics.store(0, Ordering::Relaxed);
        } else {
            // No time passes here, so it is not tried again yet.
            until(|| rig.desk.panics.load(Ordering::Relaxed) == 0);
        }
        if gives_up {
            let other = from_source(2, source.clone());
            rig.engine.play_preview(other);
        }
        source.arrive(size);
        until(|| {
            rig.events
                .try_iter()
                .any(|event| matches!(event, Event::Output(Some(_))))
        });
        rig.time.until_parked(2);
        until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
        rig.run(Duration::from_millis(500));
        rig.engine.end_preview();
        rig.run(Duration::from_secs(1));
        let recorded = &rig.desk.state.lock().unwrap().recorded;
        assert!(*recorded.last().unwrap() > 0.0, "gives up: {gives_up}");
    }
}

#[test]
fn the_current_track_stays_silent_while_a_paused_preview_moves_to_another_device() {
    let (_, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE), ("headset", RATE)]);
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    play_preview(&rig, track(2, other));
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.run(Duration::from_millis(500));
    rig.engine.pause_preview(true);
    rig.run(Duration::from_millis(100));
    rig.desk.state.lock().unwrap().recorded.clear();
    rig.change_devices(|devices| {
        devices.remove(0);
        devices[0].0.is_default = true;
    });
    rig.until_output("headset");
    rig.run(Duration::from_millis(500));
    let is_silent = || {
        let recorded = &rig.desk.state.lock().unwrap().recorded;
        recorded.iter().all(|sample| *sample <= 0.0)
    };
    assert!(is_silent());
    rig.engine.pause_preview(false);
    until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
    rig.run(Duration::from_millis(500));
    assert!(is_silent());
    rig.engine.end_preview();
    rig.run(Duration::from_secs(1));
    assert!(!is_silent());
}

#[test]
fn a_slow_pause_and_start_behind_a_preview_are_not_heard() {
    let (_, first, other) = ramp_and_other();
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.play(track(1, first), None);
    rig.until_started(1);
    let preview = |change: &dyn Fn()| {
        play_preview(&rig, track(2, other.clone()));
        until_preview(&rig, 2, |event| matches!(event, PreviewEvent::Playing));
        rig.run(Duration::from_millis(500));
        rig.desk.state.lock().unwrap().recorded.clear();
        change();
        rig.run(Duration::from_millis(100));
        rig.engine.end_preview();
        rig.run(Duration::from_millis(900));
        let recorded = rig.desk.state.lock().unwrap().recorded.clone();
        left(&recorded)
    };
    let heard = preview(&|| rig.engine.fade_out());
    assert!(heard.iter().all(|sample| *sample <= 0.0));
    let heard = preview(&|| rig.engine.fade_in());
    // It only fades in at the end of the preview.
    let first = heard.iter().position(|sample| *sample > 0.0).unwrap();
    assert!(first >= RATE as usize / 10, "{first}");
    assert!(*heard.last().unwrap() > 0.1);
}

#[test]
fn other_programs_are_noticed_after_the_same_device_is_connected_again() {
    let rig = Rig::new(&[("speakers", RATE)]);
    rig.engine.listen(true);
    rig.engine.play(track(1, sound(TONE, 0.5, 60_000)), None);
    rig.until_started(1);
    let check = || {
        rig.set_programs(&[("speakers", "video")]);
        rig.until_program(Some("video"));
        rig.set_programs(&[]);
        rig.until_program(None);
    };
    check();
    // So fast that the list of devices does not change.
    let reconnect = || {
        let mut state = rig.desk.state.lock().unwrap();
        state.reconnected += 1;
        if let Some((_, lost)) = state.open.take() {
            lost();
        }
        state.changed.as_ref().unwrap()();
    };
    rig.run(BRIEF);
    reconnect();
    rig.until_output("speakers");
    check();
    // No time passes by itself without an output.
    let until_idle = || {
        while let Some(due) = rig.time.settle(&rig.engine.orders) {
            rig.time.pass(due.saturating_duration_since(rig.time.now()));
        }
    };
    // After a while.
    let mut unplugged = Vec::new();
    rig.change_devices(|devices| unplugged.append(devices));
    until_idle();
    rig.desk.state.lock().unwrap().reconnected += 1;
    rig.change_devices(|devices| devices.append(&mut unplugged));
    rig.until_output("speakers");
    check();
    // While the music is paused, no output is open that could be lost.
    rig.engine.fade_out();
    rig.until(|event| matches!(event, Event::Output(None)).then_some(()));
    reconnect();
    until_idle();
    check();
}
