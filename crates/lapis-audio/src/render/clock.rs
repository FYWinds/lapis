use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering, fence},
    },
    time::Instant,
};

use crate::time::Time;

/// State that the output thread shares with other threads for the lifetime of
/// the engine.
pub(crate) struct Shared {
    volume: AtomicU32,
    dimming: AtomicU32,
    speed: AtomicU32,
    clock: Clock,
    /// The same for the preview.
    preview: Clock,
    pub starved: AtomicU32,
    pub underruns: AtomicU32,
}

impl Shared {
    pub fn new(time: Arc<dyn Time>) -> Self {
        Self {
            volume: AtomicU32::new(1f32.to_bits()),
            dimming: AtomicU32::new(1f32.to_bits()),
            speed: AtomicU32::new(1f32.to_bits()),
            clock: Clock::new(time.clone()),
            preview: Clock::new(time),
            starved: AtomicU32::new(0),
            underruns: AtomicU32::new(0),
        }
    }

    /// Returns the volume with the dimming applied.
    pub fn volume(&self) -> f32 {
        let volume = f32::from_bits(self.volume.load(Ordering::Relaxed));
        volume * f32::from_bits(self.dimming.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }

    pub fn set_dimming(&self, level: f32) {
        self.dimming.store(level.to_bits(), Ordering::Relaxed);
    }

    pub fn speed(&self) -> f32 {
        f32::from_bits(self.speed.load(Ordering::Relaxed))
    }

    pub fn set_speed(&self, speed: f32) {
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
    }

    pub fn clock(&self) -> &Clock {
        &self.clock
    }

    pub fn preview_clock(&self) -> &Clock {
        &self.preview
    }

    pub fn time(&self) -> &dyn Time {
        &*self.clock.time
    }
}

/// The voice that is heard and its position. The output thread writes it without
/// ever blocking. A read that overlaps with a write is repeated.
pub(crate) struct Clock {
    time: Arc<dyn Time>,
    epoch: Instant,
    /// Odd while the other fields are being written.
    sequence: AtomicU64,
    serial: AtomicU64,
    /// `position`, in nanoseconds, is reached at the time `at`.
    position: AtomicI64,
    speed: AtomicU32,
    at: AtomicI64,
}

impl Clock {
    fn new(time: Arc<dyn Time>) -> Self {
        Self {
            epoch: time.now(),
            time,
            sequence: AtomicU64::new(0),
            serial: AtomicU64::new(0),
            position: AtomicI64::new(0),
            speed: AtomicU32::new(1f32.to_bits()),
            at: AtomicI64::new(0),
        }
    }

    /// Records that `position` will be heard in `ahead` nanoseconds. Until then
    /// the position moves at `speed`.
    pub fn write(&self, serial: u64, position: i64, speed: f32, ahead: i64) {
        let at = self.now() + ahead;
        let sequence = self.sequence.load(Ordering::Relaxed);
        self.sequence.store(sequence + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        self.serial.store(serial, Ordering::Relaxed);
        self.position.store(position, Ordering::Relaxed);
        self.speed.store(speed.to_bits(), Ordering::Relaxed);
        self.at.store(at, Ordering::Relaxed);
        self.sequence.store(sequence + 2, Ordering::Release);
    }

    /// Returns the serial of the voice and its current position in nanoseconds.
    pub fn read(&self) -> (u64, i64) {
        loop {
            let before = self.sequence.load(Ordering::Acquire);
            let serial = self.serial.load(Ordering::Relaxed);
            let position = self.position.load(Ordering::Relaxed);
            let speed = f32::from_bits(self.speed.load(Ordering::Relaxed));
            let at = self.at.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            if before.is_multiple_of(2) && before == self.sequence.load(Ordering::Relaxed) {
                let ahead = (at - self.now()).max(0);
                return (serial, position - (ahead as f64 * f64::from(speed)) as i64);
            }
            std::hint::spin_loop();
        }
    }

    fn now(&self) -> i64 {
        let since = self.time.now().duration_since(self.epoch);
        since.as_nanos() as i64
    }
}
