//! Shared test utilities: sources, tones, and an allocator that counts
//! allocations where they are not allowed.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    f64::consts::TAU,
    io,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    task::{Context, Poll, Waker},
    thread::{self, Thread},
    time::{Duration, Instant},
};

use crate::{ByteSource, engine::Message, time::Time};

pub const TONE: f64 = 1000.0;
/// The sample at which the tone in the files `first.*` and `second.*` is cut.
pub const CUT: usize = 33333;

/// Reads one of the files in `tests/audio`.
pub fn audio(name: &str) -> Vec<u8> {
    let path = format!("{}/tests/audio/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|error| panic!("{path}: {error}"))
}

/// Creates a stereo WAV file.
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

/// Returns stereo samples of a tone, starting at sample `from`. Both channels
/// are the same.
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

/// A tone detected in samples.
#[derive(Debug, Clone, Copy)]
pub struct Tone {
    pub amplitude: f64,
    /// The phase at the first sample.
    pub phase: f64,
    /// RMS of the signal without the tone.
    pub rest: f64,
}

/// Finds the best fit for a tone of a known frequency.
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

/// Only a broken test takes this long.
pub const LIMIT: Duration = Duration::from_secs(10);

/// Waits for something that another thread does without a notification.
pub fn until(mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < LIMIT, "timed out");
        thread::yield_now();
    }
}

/// A clock that only advances when told to.
pub struct MadeUpTime {
    start: Instant,
    /// Nanoseconds since `start`.
    gone: AtomicU64,
    state: Mutex<Waiting>,
    told: Condvar,
}

#[derive(Default)]
struct Waiting {
    parked: Vec<(Instant, Thread)>,
    /// When the engine wants to be woken.
    engine: Option<Instant>,
    /// The last probe the engine received, and the last one it finished.
    taken: u64,
    done: u64,
}

/// Probes are output numbers from here on, which no real output has. The engine
/// finishes all pending work for such a message and does nothing else.
const PROBES: u64 = 1 << 63;

impl MadeUpTime {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            gone: AtomicU64::new(0),
            state: Mutex::default(),
            told: Condvar::new(),
        })
    }

    pub fn pass(&self, time: Duration) {
        self.gone
            .fetch_add(time.as_nanos() as u64, Ordering::Relaxed);
        let now = self.now();
        let mut state = self.state.lock().unwrap();
        for (_, thread) in state.parked.extract_if(.., |(until, _)| *until <= now) {
            thread.unpark();
        }
    }

    /// Waits until this many decks have decoded as far as they can.
    pub fn until_parked(&self, decks: usize) {
        let state = self.state.lock().unwrap();
        let less = |state: &mut Waiting| state.parked.len() < decks;
        let (_state, late) = self.told.wait_timeout_while(state, LIMIT, less).unwrap();
        assert!(!late.timed_out(), "a deck is stuck");
    }

    /// Waits until the engine has processed all messages and everything that is
    /// due by now. Returns when it has something to do next.
    pub fn settle(&self, engine: &Sender<Message>) -> Option<Instant> {
        let mut state = self.state.lock().unwrap();
        let probe = state.done.max(PROBES) + 1;
        engine.send(Message::OutputLost(probe)).unwrap();
        let busy = |state: &mut Waiting| state.done < probe;
        let late;
        (state, late) = self.told.wait_timeout_while(state, LIMIT, busy).unwrap();
        assert!(!late.timed_out(), "the engine is stuck");
        state.engine
    }
}

impl Time for MadeUpTime {
    fn now(&self) -> Instant {
        self.start + Duration::from_nanos(self.gone.load(Ordering::Relaxed))
    }

    fn park(&self, until: Instant) {
        let me = thread::current();
        let mut state = self.state.lock().unwrap();
        if until <= self.now() {
            return;
        }
        state.parked.push((until, me.clone()));
        self.told.notify_all();
        drop(state);
        thread::park();
        let mut state = self.state.lock().unwrap();
        state.parked.retain(|(_, thread)| thread.id() != me.id());
    }

    fn receive(
        &self,
        inbox: &Receiver<Message>,
        longest: Option<Duration>,
    ) -> Result<Message, RecvTimeoutError> {
        let mut state = self.state.lock().unwrap();
        state.engine = longest.map(|longest| self.now() + longest);
        state.done = state.taken;
        self.told.notify_all();
        drop(state);
        let message = inbox.recv().map_err(|_| RecvTimeoutError::Disconnected)?;
        if let Message::OutputLost(probe @ PROBES..) = message {
            self.state.lock().unwrap().taken = probe;
        }
        Ok(message)
    }
}

/// A file in memory. Possibly only the first bytes have arrived so far.
pub struct Memory {
    data: Vec<u8>,
    state: Mutex<Loading>,
    /// Notified when a reader has to wait for data.
    told: Condvar,
}

struct Loading {
    there: usize,
    broken: bool,
    waker: Option<Waker>,
    /// Bytes read since the last call of `given`.
    given: u64,
    waits: u32,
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
                waits: 0,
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

    /// Whether a reader is waiting for data that has not arrived.
    pub fn is_waited_for(&self) -> bool {
        self.state.lock().unwrap().waker.is_some()
    }

    /// How often a reader has had to wait for data so far.
    pub fn waits(&self) -> u32 {
        self.state.lock().unwrap().waits
    }

    /// Blocks until readers have had to wait this often. By then, all available
    /// data has been used.
    pub fn until_waits(&self, count: u32) {
        let state = self.state.lock().unwrap();
        let less = |state: &mut Loading| state.waits < count;
        let (_state, late) = self.told.wait_timeout_while(state, LIMIT, less).unwrap();
        assert!(!late.timed_out(), "nothing reads the file");
    }

    /// Returns the number of bytes read since the last call.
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
            state.waits += 1;
            self.told.notify_all();
            return Poll::Pending;
        }
        // The reader may have been interrupted while it was waiting.
        state.waker = None;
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

// SAFETY: everything is passed on to the system allocator unchanged.
unsafe impl GlobalAlloc for Watchful {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: the caller meets the same requirements.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        note();
        // SAFETY: as above.
        unsafe { System.dealloc(memory, layout) }
    }
}

/// Runs `f` and returns how often it allocated or freed memory.
pub fn allocations<T>(f: impl FnOnce() -> T) -> (T, u32) {
    ALLOCATIONS.set(0);
    FORBIDDEN.set(true);
    let result = f();
    FORBIDDEN.set(false);
    (result, ALLOCATIONS.get())
}
