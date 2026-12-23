//! What the tests of several modules need: sources, tones and an allocator that
//! knows when it must not be used.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    f64::consts::TAU,
    io,
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use crate::ByteSource;

pub const TONE: f64 = 1000.0;
/// Where the tone in the files `first.*` and `second.*` is cut.
pub const CUT: usize = 33333;

/// One of the files in `tests/audio`.
pub fn audio(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/audio/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// A stereo WAV file.
pub fn wav(rate: u32, samples: &[f32]) -> Vec<u8> {
    let data = samples.len() as u32 * 4;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + data).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // IEEE float, two channels.
    file.extend([3, 0, 2, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 8).to_le_bytes());
    file.extend([8, 0, 32, 0]);
    file.extend(b"data");
    file.extend(data.to_le_bytes());
    file.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    file
}

/// Stereo, both channels alike, from sample `from` of an endless tone.
pub fn tone(frequency: f64, rate: u32, amplitude: f64, from: usize, frames: usize) -> Vec<f32> {
    (from..from + frames)
        .flat_map(|n| {
            let sample = amplitude * (TAU * frequency * n as f64 / f64::from(rate)).sin();
            [sample as f32; 2]
        })
        .collect()
}

pub fn left(samples: &[f32]) -> Vec<f64> {
    samples.iter().step_by(2).map(|&s| f64::from(s)).collect()
}

pub fn right(samples: &[f32]) -> Vec<f64> {
    left(&samples[1..])
}

pub fn rms(samples: &[f64]) -> f64 {
    (samples.iter().map(|s| s * s).sum::<f64>() / samples.len() as f64).sqrt()
}

pub fn db(ratio: f64) -> f64 {
    20.0 * ratio.log10()
}

/// A tone found in samples.
#[derive(Debug, Clone, Copy)]
pub struct Tone {
    pub amplitude: f64,
    /// At the first sample.
    pub phase: f64,
    /// RMS of what is left without it.
    pub rest: f64,
}

/// The tone of a known frequency that fits best.
pub fn fit(samples: &[f64], frequency: f64, rate: u32) -> Tone {
    let step = TAU * frequency / f64::from(rate);
    let (mut ss, mut sc, mut cc, mut xs, mut xc) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (n, x) in samples.iter().enumerate() {
        let (s, c) = (step * n as f64).sin_cos();
        ss += s * s;
        sc += s * c;
        cc += c * c;
        xs += x * s;
        xc += x * c;
    }
    let determinant = ss * cc - sc * sc;
    let a = (xs * cc - xc * sc) / determinant;
    let b = (xc * ss - xs * sc) / determinant;
    let rest: Vec<f64> = samples
        .iter()
        .enumerate()
        .map(|(n, x)| {
            let (s, c) = (step * n as f64).sin_cos();
            x - a * s - b * c
        })
        .collect();
    Tone {
        amplitude: a.hypot(b),
        phase: b.atan2(a),
        rest: rms(&rest),
    }
}

/// Only a broken test waits this long.
pub const LIMIT: Duration = Duration::from_secs(10);

/// For what another thread does without telling.
pub fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LIMIT, "it is stuck");
        thread::yield_now();
    }
}

/// A file of which only the first bytes have arrived so far, or a complete one.
pub struct Memory {
    data: Vec<u8>,
    state: Mutex<Loading>,
    /// Somebody waits for bytes.
    told: Condvar,
}

struct Loading {
    there: usize,
    broken: bool,
    waker: Option<Waker>,
    /// Bytes given out so far.
    given: u64,
}

impl Memory {
    pub fn complete(data: Vec<u8>) -> Arc<Self> {
        let there = data.len();
        Self::partial(data, there)
    }

    pub fn partial(data: Vec<u8>, there: usize) -> Arc<Self> {
        Arc::new(Self {
            data,
            state: Mutex::new(Loading {
                there,
                broken: false,
                waker: None,
                given: 0,
            }),
            told: Condvar::new(),
        })
    }

    pub fn arrive(&self, there: usize) {
        let mut state = self.state.lock().unwrap();
        state.there = there.min(self.data.len());
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    pub fn fail(&self) {
        let mut state = self.state.lock().unwrap();
        state.broken = true;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    /// Whether a reader is waiting for bytes that are not there.
    pub fn is_waited_for(&self) -> bool {
        self.state.lock().unwrap().waker.is_some()
    }

    /// Blocks until a reader has taken all that is there and waits for more.
    pub fn until_waited_for(&self) {
        let state = self.state.lock().unwrap();
        let there = |state: &mut Loading| state.waker.is_none();
        let (_state, late) = self.told.wait_timeout_while(state, LIMIT, there).unwrap();
        assert!(!late.timed_out(), "nobody reads");
    }

    /// How many bytes were read since this was asked last.
    pub fn given(&self) -> u64 {
        std::mem::take(&mut self.state.lock().unwrap().given)
    }
}

impl ByteSource for Memory {
    fn size(&self) -> u64 {
        self.data.len() as u64
    }

    fn poll_read_at(
        &self,
        cx: &mut Context<'_>,
        offset: u64,
        buf: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut state = self.state.lock().unwrap();
        let start = offset as usize;
        if start >= state.there {
            if state.broken {
                return Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()));
            }
            state.waker = Some(cx.waker().clone());
            self.told.notify_all();
            return Poll::Pending;
        }
        let end = (start + buf.len()).min(state.there);
        buf[..end - start].copy_from_slice(&self.data[start..end]);
        state.given += (end - start) as u64;
        Poll::Ready(Ok(end - start))
    }
}

struct Watchful;

thread_local! {
    static FORBIDDEN: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<u32> = const { Cell::new(0) };
}

#[global_allocator]
static ALLOCATOR: Watchful = Watchful;

fn note() {
    if FORBIDDEN.get() {
        ALLOCATIONS.set(ALLOCATIONS.get() + 1);
    }
}

// SAFETY: everything is passed on to the system's allocator unchanged.
unsafe impl GlobalAlloc for Watchful {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: the caller's promise is passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        note();
        // SAFETY: as above.
        unsafe { System.dealloc(memory, layout) }
    }
}

/// Runs `f` and tells how often it allocated or freed memory.
pub fn allocations<T>(f: impl FnOnce() -> T) -> (T, u32) {
    ALLOCATIONS.set(0);
    FORBIDDEN.set(true);
    let result = f();
    FORBIDDEN.set(false);
    (result, ALLOCATIONS.get())
}
