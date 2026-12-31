//! Silent audio files, and a simulated audio output.

use std::{
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use bytes::Bytes;
use lapis_audio::{Device, DeviceId, Host, Listener, MakeRenderer, OutputError, Program, Stream};
#[cfg(feature = "testing")]
use lapis_audio::{Renderer, TestTime};
use lapis_disk::{Signal, Watch};

/// Samples per second in a file.
const RATE: u32 = 8_000;
const HEADER: u64 = 44;

/// Samples per second of an output, and the size of a block.
const OUTPUT_RATE: u32 = 48_000;
const FRAMES: u32 = 480;
const BLOCK: Duration = Duration::from_millis(10);

/// The size in bytes of a file with this duration.
pub fn size(length: Duration) -> u64 {
    HEADER + (length.as_secs_f64() * f64::from(RATE)) as u64 * 2
}

/// Returns part of that file: 16-bit mono samples, all of them zero.
pub fn part(size: u64, range: Range<u64>) -> Bytes {
    let mut header = Vec::with_capacity(HEADER as usize);
    let samples = (size - HEADER) as u32;
    header.extend(b"RIFF");
    header.extend((samples + 36).to_le_bytes());
    header.extend(b"WAVEfmt ");
    header.extend(16_u32.to_le_bytes());
    // PCM, one channel.
    header.extend([1, 0, 1, 0]);
    header.extend(RATE.to_le_bytes());
    header.extend((RATE * 2).to_le_bytes());
    header.extend([2, 0, 16, 0]);
    header.extend(b"data");
    header.extend(samples.to_le_bytes());
    let mut part = vec![0; (range.end - range.start) as usize];
    let header = header.get(range.start as usize..).unwrap_or_default();
    let count = header.len().min(part.len());
    part[..count].copy_from_slice(&header[..count]);
    part.into()
}

/// Outputs that consume samples at playback speed and discard them. One of them
/// can be unplugged, and another program can play sound on all of them.
#[derive(Clone, Default)]
pub struct Silence(Arc<Mutex<Outputs>>);

#[derive(Default)]
struct Outputs {
    /// Notified after each played block.
    played: Arc<Signal>,
    is_unplugged: bool,
    changed: Option<Arc<dyn Fn() + Send + Sync>>,
    /// The name of the other program that plays sound.
    program: Option<&'static str>,
    program_changed: Option<Arc<dyn Fn() + Send + Sync>>,
    #[cfg(feature = "testing")]
    time: Option<Arc<TestTime>>,
}

impl Silence {
    fn outputs(&self) -> MutexGuard<'_, Outputs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notifies after each block, whether or not a track was playing.
    pub fn watch(&self) -> Watch {
        self.outputs().played.watch()
    }

    pub fn is_unplugged(&self) -> bool {
        self.outputs().is_unplugged
    }

    /// Returns a clock for the player. Outputs opened after that play only 100 ms
    /// of each track, and again after every seek. The clock advances meanwhile,
    /// and otherwise only when the test advances it.
    #[cfg(feature = "testing")]
    pub fn test_time(&self) -> Arc<TestTime> {
        let mut outputs = self.outputs();
        outputs.time.get_or_insert_with(TestTime::new).clone()
    }

    /// Unplugs the headphones, or plugs them back in.
    pub fn set_unplugged(&self, is_unplugged: bool) {
        let changed = {
            let mut outputs = self.outputs();
            outputs.is_unplugged = is_unplugged;
            outputs.changed.clone()
        };
        if let Some(changed) = changed {
            changed();
        }
    }

    pub fn program(&self) -> Option<&'static str> {
        self.outputs().program
    }

    /// Makes another program with this name play sound without a pause.
    pub fn set_program(&self, name: Option<&'static str>) {
        let changed = {
            let mut outputs = self.outputs();
            outputs.program = name;
            outputs.program_changed.clone()
        };
        if let Some(changed) = changed {
            changed();
        }
    }
}

impl Listener for Silence {
    fn set_device(&mut self, _: Option<&DeviceId>) -> bool {
        true
    }

    fn poll(&mut self, heard: &mut dyn FnMut(&Program)) -> bool {
        let program = self.program();
        if let Some(name) = program {
            heard(&Program {
                file: format!("{name}.exe").into(),
                name: name.into(),
            });
        }
        program.is_some()
    }
}

/// Plays the start of each track, see [`Silence::test_time`].
#[cfg(feature = "testing")]
fn play_starts(renderer: &mut Renderer, time: &TestTime, played: &Signal, goes_on: &AtomicBool) {
    const START: Duration = Duration::from_millis(100);
    /// How often to check for another track.
    const LOOK: Duration = Duration::from_millis(1);
    let mut block = [0.0; 2 * FRAMES as usize];
    while goes_on.load(Ordering::Relaxed) {
        // This also processes the commands of the engine.
        let is_ready = renderer.is_ready(FRAMES as usize) && !renderer.awaits_start();
        let before = renderer.played();
        if is_ready && before.is_none_or(|before| before < START) {
            renderer.render(&mut block, 2, Duration::ZERO);
            if renderer.played().is_some_and(|now| Some(now) != before) {
                time.pass(BLOCK);
                played.notify();
                continue;
            }
        }
        thread::sleep(LOOK);
    }
}

struct Running(Arc<AtomicBool>);

impl Stream for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl Host for Silence {
    fn devices(&mut self) -> Result<Vec<Device>, OutputError> {
        let device = |id: &str, name: &str| Device {
            id: DeviceId(id.into()),
            name: name.into(),
            is_default: id == "speakers",
        };
        let mut devices = vec![
            device("speakers", "扬声器（板载声卡）"),
            device("headphones", "耳机（HP-210）"),
            device("converter", "USB 解码器（DA-3）"),
        ];
        if self.outputs().is_unplugged {
            devices.retain(|device| &*device.id.0 != "headphones");
        }
        Ok(devices)
    }

    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>) {
        self.outputs().changed = Some(changed.into());
    }

    fn open(
        &mut self,
        _: &DeviceId,
        renderer: MakeRenderer<'_>,
        _: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn Stream>, OutputError> {
        let mut renderer = renderer(OUTPUT_RATE);
        let running = Arc::new(AtomicBool::new(true));
        let goes_on = running.clone();
        let played = self.outputs().played.clone();
        #[cfg(feature = "testing")]
        if let Some(time) = self.outputs().time.clone() {
            thread::spawn(move || play_starts(&mut renderer, &time, &played, &goes_on));
            return Ok(Box::new(Running(running)));
        }
        thread::spawn(move || {
            let mut block = [0.0; 2 * FRAMES as usize];
            let mut due = Instant::now();
            while goes_on.load(Ordering::Relaxed) {
                renderer.render(&mut block, 2, Duration::ZERO);
                played.notify();
                // Do not catch up after a delay, so that playback is never
                // faster than real time.
                due = (due + BLOCK).max(Instant::now());
                thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        });
        Ok(Box::new(Running(running)))
    }

    fn listener(&mut self, changed: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Listener>> {
        self.outputs().program_changed = Some(changed.into());
        Some(Box::new(self.clone()))
    }
}
