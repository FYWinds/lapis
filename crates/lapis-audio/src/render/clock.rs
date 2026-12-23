use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering, fence},
    },
    time::Instant,
};

use crate::time::Time;

/// What the output thread shares with everybody, for as long as the engine
/// lives.
pub(crate) struct Shared {
    volume: AtomicU32,
    speed: AtomicU32,
    clock: Clock,
    pub starved: AtomicU32,
    pub underruns: AtomicU32,
}

impl Shared {
    pub fn new(time: Arc<dyn Time>) -> Self {
        Self {
            volume: AtomicU32::new(1f32.to_bits()),
            speed: AtomicU32::new(1f32.to_bits()),
            clock: Clock {
                epoch: time.now(),
                time,
                sequence: AtomicU64::new(0),
                serial: AtomicU64::new(0),
                position: AtomicI64::new(0),
                speed: AtomicU32::new(1f32.to_bits()),
                at: AtomicI64::new(0),
            },
            starved: AtomicU32::new(0),
            underruns: AtomicU32::new(0),
        }
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, volume: f32) {
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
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

    pub fn time(&self) -> &dyn Time {
        &*self.clock.time
    }
}

/// Which voice is heard and how far it is. Written by the output thread
/// without ever waiting; a reader that gets in the way tries again.
pub(crate) struct Clock {
    time: Arc<dyn Time>,
    epoch: Instant,
    /// Odd while the rest is being written.
    sequence: AtomicU64,
    serial: AtomicU64,
    /// `position`, in nanoseconds, is reached at the time `at`.
    position: AtomicI64,
    speed: AtomicU32,
    at: AtomicI64,
}

impl Clock {
    /// `position` will be heard in `ahead` nanoseconds, and until then it moves
    /// at `speed`.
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

    /// The serial of the voice and its position in nanoseconds right now.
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
