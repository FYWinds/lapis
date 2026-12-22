//! Recordings of nothing, and an output that plays them to nobody.

use std::{
    ops::Range,
    sync::{
        Arc,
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

/// An output that takes the samples as fast as they would be heard and throws
/// them away.
pub struct Silence;

struct Running(Arc<AtomicBool>);

impl Stream for Running {}

impl Drop for Running {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

impl Host for Silence {
    fn devices(&mut self) -> Vec<Device> {
        vec![Device {
            id: DeviceId("silence".into()),
            name: "不出声".into(),
            is_default: true,
        }]
    }

    fn watch(&mut self, _: Box<dyn Fn() + Send + Sync>) {}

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
