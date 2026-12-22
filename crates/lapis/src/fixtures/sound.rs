//! Recordings of nothing, and an output that plays them to nobody.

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
use lapis_audio::{Device, DeviceId, Host, MakeRenderer, OutputError, Stream};

/// Samples per second in a file.
const RATE: u32 = 8_000;
const HEADER: u64 = 44;

/// The size of the file of something this long, in bytes.
pub fn size(length: Duration) -> u64 {
    HEADER + (length.as_secs_f64() * f64::from(RATE)) as u64 * 2
}

/// A part of that file: 16-bit samples of one channel, all of them zero.
pub fn part(size: u64, range: Range<u64>) -> Bytes {
    let mut header = Vec::with_capacity(HEADER as usize);
    let samples = (size - HEADER) as u32;
    header.extend(b"RIFF");
    header.extend((samples + 36).to_le_bytes());
    header.extend(b"WAVEfmt ");
    header.extend(16_u32.to_le_bytes());
    // Plain samples, one channel.
    header.extend([1, 0, 1, 0]);
    header.extend(RATE.to_le_bytes());
    header.extend((RATE * 2).to_le_bytes());
    header.extend([2, 0, 16, 0]);
    header.extend(b"data");
    header.extend(samples.to_le_bytes());
    let byte = |at: u64| header.get(at as usize).copied().unwrap_or(0);
    range.map(byte).collect()
}

/// Outputs that take the samples as fast as they would be heard and throw them
/// away. One of them can be pulled out.
#[derive(Clone, Default)]
pub struct Silence(Arc<Mutex<Outputs>>);

#[derive(Default)]
struct Outputs {
    is_unplugged: bool,
    changed: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Silence {
    fn outputs(&self) -> MutexGuard<'_, Outputs> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(feature = "devtools")]
    pub fn is_unplugged(&self) -> bool {
        self.outputs().is_unplugged
    }

    /// Pulls the headphones out, or puts them back.
    #[cfg(feature = "devtools")]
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
        const RATE: u32 = 48_000;
        const FRAMES: u32 = 480;
        let mut renderer = renderer(RATE);
        let running = Arc::new(AtomicBool::new(true));
        let goes_on = running.clone();
        thread::spawn(move || {
            let mut block = [0.0; 2 * FRAMES as usize];
            let mut due = Instant::now();
            while goes_on.load(Ordering::Relaxed) {
                renderer.render(&mut block, 2, Duration::ZERO);
                due += Duration::from_secs(1) * FRAMES / RATE;
                thread::sleep(due.saturating_duration_since(Instant::now()));
            }
        });
        Ok(Box::new(Running(running)))
    }
}
