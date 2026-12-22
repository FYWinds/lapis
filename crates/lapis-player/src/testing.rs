//! A service, a sound device and a clock that do what a test tells them.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    ops::Range,
    pin::Pin,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    thread::{self, JoinHandle, sleep},
    time::{Duration, Instant},
};

use bytes::Bytes;
use futures_core::Stream;
use lapis_audio::{self as audio, Device, DeviceId, Host, MakeRenderer, OutputError};
use lapis_model::{
    Account, Answer, AudioRequest, AudioStream, Backend, Error, ErrorKind, LoginCode, LoginStep,
    Media, MediaRequest, Playlist, PlaylistId, PlaylistSummary, Purpose, Quality, Result, Scene,
    SessionEnd, Song, SongId, Trial,
};

use crate::{cache::digest, clock::Clock};

/// Long enough for a busy machine. Only waited for when a test fails.
const PATIENCE: Duration = Duration::from_secs(20);

/// A value that can be waited for.
pub struct Watched<T> {
    value: Mutex<T>,
    changed: Condvar,
}

impl<T> Watched<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: Mutex::new(value),
            changed: Condvar::new(),
        }
    }

    pub fn get(&self) -> MutexGuard<'_, T> {
        self.value.lock().unwrap()
    }

    pub fn change<R>(&self, change: impl FnOnce(&mut T) -> R) -> R {
        let result = change(&mut self.get());
        self.changed.notify_all();
        result
    }

    #[track_caller]
    pub fn until(&self, what: &str, is: impl Fn(&T) -> bool) {
        let value = self.get();
        let (value, late) = self
            .changed
            .wait_timeout_while(value, PATIENCE, |value| !is(value))
            .unwrap();
        // Without the lock: others would only see that it is poisoned.
        drop(value);
        assert!(!late.timed_out(), "never came: {what}");
    }
}

// The clock.

pub struct TestClock {
    start: Instant,
    state: Watched<Sleepers>,
}

#[derive(Default)]
struct Sleepers {
    passed: Duration,
    asleep: Vec<Sleeper>,
    last: u64,
}

struct Sleeper {
    number: u64,
    until: Duration,
    length: Duration,
    waker: Option<Waker>,
}

impl TestClock {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            state: Watched::new(Sleepers::default()),
        })
    }

    /// Makes time pass.
    pub fn pass(&self, time: Duration) {
        self.state.change(|state| {
            state.passed += time;
            for sleeper in &mut state.asleep {
                if sleeper.until <= state.passed
                    && let Some(waker) = sleeper.waker.take()
                {
                    waker.wake();
                }
            }
        });
    }

    /// Waits until somebody sleeps for this long.
    #[track_caller]
    pub fn until_asleep(&self, length: Duration) {
        let what = format!("somebody who sleeps for {length:?}");
        self.state.until(&what, |state| {
            let mut asleep = state.asleep.iter();
            asleep.any(|sleeper| sleeper.length == length && sleeper.until > state.passed)
        });
    }

    /// The same, and makes that time pass.
    #[track_caller]
    pub fn sleep_over(&self, time: Duration) {
        self.until_asleep(time);
        self.pass(time);
    }
}

struct Sleep {
    clock: Arc<TestClock>,
    number: u64,
}

impl Future for Sleep {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        self.clock.state.change(|state| {
            let mut asleep = state.asleep.iter_mut();
            match asleep.find(|sleeper| sleeper.number == self.number) {
                Some(sleeper) if sleeper.until > state.passed => {
                    sleeper.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
                _ => Poll::Ready(()),
            }
        })
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        let state = &self.clock.state;
        state.change(|state| state.asleep.retain(|sleeper| sleeper.number != self.number));
    }
}

pub struct ClockHandle(pub Arc<TestClock>);

impl Clock for ClockHandle {
    fn now(&self) -> Instant {
        self.0.start + self.0.state.get().passed
    }

    fn wall(&self) -> i64 {
        1_700_000_000_000 + self.0.state.get().passed.as_millis() as i64
    }

    fn sleep(&self, time: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let number = self.0.state.change(|state| {
            state.last += 1;
            state.asleep.push(Sleeper {
                number: state.last,
                until: state.passed + time,
                length: time,
                waker: None,
            });
            state.last
        });
        Box::pin(Sleep {
            clock: self.0.clone(),
            number,
        })
    }
}

// The service.

#[derive(Debug, Clone, PartialEq)]
pub enum Call {
    Media(u64, Quality, Scene),
    /// An answer was given up before it came.
    Dropped(u64),
    Audio {
        song: u64,
        range: Range<u64>,
        purpose: Purpose,
    },
}

/// What the service does; everything by the number of the song.
#[derive(Default)]
pub struct Shop {
    pub calls: Vec<Call>,
    files: HashMap<(u64, Quality), Arc<[u8]>>,
    /// The next answers to a question for the address; then it works.
    pub refuse: HashMap<u64, VecDeque<ErrorKind>>,
    /// Answers nothing about these.
    pub held: HashSet<u64>,
    /// The transfer stops here until that is changed.
    pub stop_at: HashMap<u64, u64>,
    /// The transfer breaks here, once for each.
    pub break_at: HashMap<u64, VecDeque<u64>>,
    /// Addresses handed out up to this number do not work (any more).
    pub expired: u64,
    pub offline: bool,
    /// Held ones that are answered all the same, once for each.
    pub answer_once: Vec<u64>,
    /// Address and digest of another file from now on.
    pub replaced: HashSet<u64>,
    pub trial: Option<Trial>,
    pub gain: Option<f32>,
    addresses: u64,
    /// Bytes given out, in the order they were.
    pub given: Vec<(u64, Range<u64>)>,
    wakers: Vec<Waker>,
}

impl Shop {
    pub fn media(&self) -> Vec<u64> {
        let calls = self.calls.iter();
        calls
            .filter_map(|call| match call {
                Call::Media(song, ..) => Some(*song),
                _ => None,
            })
            .collect()
    }

    pub fn audio(&self, song: u64) -> Vec<Range<u64>> {
        let calls = self.calls.iter();
        calls
            .filter_map(|call| match call {
                Call::Audio {
                    song: of, range, ..
                } if *of == song => Some(range.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn given(&self, song: u64) -> u64 {
        let given = self.given.iter().filter(|(of, _)| *of == song);
        given.map(|(_, range)| range.end - range.start).sum()
    }
}

#[derive(Clone)]
pub struct TestBackend(pub Arc<Watched<Shop>>);

/// Loud enough to tell from others and from silence.
pub fn level(song: u64) -> f32 {
    song as f32 * 0.02
}

/// A song of one constant sample, as a WAV file.
pub fn wav(level: f32, rate: u32, seconds: f64) -> Vec<u8> {
    let frames = (f64::from(rate) * seconds) as usize;
    let data = frames as u32 * 8;
    let mut file = Vec::with_capacity(data as usize + 44);
    file.extend(b"RIFF");
    file.extend((36 + data).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Floating point, two channels.
    file.extend([3, 0, 2, 0]);
    file.extend(rate.to_le_bytes());
    file.extend((rate * 8).to_le_bytes());
    file.extend([8, 0, 32, 0]);
    file.extend(b"data");
    file.extend(data.to_le_bytes());
    for _ in 0..2 * frames {
        file.extend(level.to_le_bytes());
    }
    file
}

pub fn md5(bytes: &[u8]) -> String {
    digest(|at, buf| {
        let rest = &bytes[at as usize..];
        let count = rest.len().min(buf.len());
        buf[..count].copy_from_slice(&rest[..count]);
        Ok(count)
    })
    .unwrap()
}

impl TestBackend {
    pub fn new() -> Self {
        Self(Arc::new(Watched::new(Shop::default())))
    }

    /// Puts a song into the catalogue.
    pub fn sell(&self, song: u64, quality: Quality, file: Vec<u8>) {
        self.change(|shop| {
            shop.files.insert((song, quality), file.into());
        });
    }

    pub fn change<R>(&self, change: impl FnOnce(&mut Shop) -> R) -> R {
        self.0.change(|shop| {
            let result = change(shop);
            shop.wakers.drain(..).for_each(Waker::wake);
            result
        })
    }

    /// Waits for the song to be there in the way `ready` says.
    fn when<T: Send + 'static>(
        &self,
        ready: impl Fn(&mut Shop) -> Option<T> + Send + 'static,
    ) -> impl Future<Output = T> + Send + 'static {
        let shop = self.0.clone();
        std::future::poll_fn(move |cx| {
            shop.change(|shop| match ready(shop) {
                Some(value) => Poll::Ready(value),
                None => {
                    shop.wakers.push(cx.waker().clone());
                    Poll::Pending
                }
            })
        })
    }
}

struct Unanswered {
    shop: TestBackend,
    song: u64,
    answered: bool,
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if !self.answered {
            let song = self.song;
            self.shop
                .change(|shop| shop.calls.push(Call::Dropped(song)));
        }
    }
}

fn error(kind: ErrorKind) -> Error {
    Error::new(kind, "as the test wants it")
}

fn media(shop: &mut Shop, request: MediaRequest) -> Result<Media> {
    let song = request.song.0;
    if shop.offline {
        return Err(error(ErrorKind::Offline));
    }
    if let Some(kind) = shop.refuse.get_mut(&song).and_then(VecDeque::pop_front) {
        return Err(error(kind));
    }
    let best = shop
        .files
        .iter()
        .filter(|((of, quality), _)| *of == song && *quality <= request.quality)
        .max_by_key(|((_, quality), _)| *quality);
    let ((_, quality), file) = best.ok_or(error(ErrorKind::NotFound))?;
    shop.addresses += 1;
    let digest = if shop.replaced.contains(&song) {
        md5(b"another one")
    } else {
        md5(file)
    };
    Ok(Media {
        song: request.song,
        url: shop.addresses.to_string().into(),
        quality: *quality,
        container: None,
        size: file.len() as u64,
        bitrate: 8 * file[28..32]
            .iter()
            .rev()
            .fold(0, |n, b| n << 8 | u32::from(*b)),
        gain: shop.gain,
        peak: None,
        md5: Some(digest.into()),
        valid_for: Duration::from_secs(1200),
        trial: shop.trial,
    })
}

struct Transfer {
    shop: TestBackend,
    song: u64,
    file: Arc<[u8]>,
    range: Range<u64>,
}

impl Stream for Transfer {
    type Item = Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        const CHUNK: u64 = 16 * 1024;
        let this = &mut *self;
        let (song, at) = (this.song, this.range.start);
        if this.range.is_empty() {
            return Poll::Ready(None);
        }
        this.shop.0.change(|shop| {
            if shop.offline {
                return Poll::Ready(Some(Err(error(ErrorKind::Offline))));
            }
            let mut end = this.range.end.min(at + CHUNK);
            let breaks = shop.break_at.entry(song).or_default();
            if let Some(broken) = breaks.front().copied().filter(|b| (at..end).contains(b)) {
                if broken == at {
                    breaks.pop_front();
                    return Poll::Ready(Some(Err(error(ErrorKind::Server))));
                }
                end = broken;
            }
            if let Some(stop) = shop
                .stop_at
                .get(&song)
                .filter(|stop| (at..end).contains(stop))
            {
                if *stop == at {
                    shop.wakers.push(cx.waker().clone());
                    return Poll::Pending;
                }
                end = *stop;
            }
            this.range.start = end;
            shop.given.push((song, at..end));
            let bytes = &this.file[at as usize..end as usize];
            Poll::Ready(Some(Ok(Bytes::copy_from_slice(bytes))))
        })
    }
}

impl Backend for TestBackend {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        let song = request.song.0;
        self.change(|shop| {
            let call = Call::Media(song, request.quality, request.scene);
            shop.calls.push(call);
        });
        let unanswered = Unanswered {
            shop: self.clone(),
            song,
            answered: false,
        };
        let answer = self.when(move |shop| {
            if shop.held.contains(&song) {
                let once = shop.answer_once.iter().position(|of| *of == song)?;
                shop.answer_once.remove(once);
            }
            Some(media(shop, request))
        });
        Box::pin(async move {
            // All of it, not only the field that is set.
            let mut unanswered = unanswered;
            let answer = answer.await;
            unanswered.answered = true;
            answer
        })
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let song = request.media.song.0;
        let answer = self.change(|shop| {
            shop.calls.push(Call::Audio {
                song,
                range: request.range.clone(),
                purpose: request.purpose,
            });
            if shop.offline {
                return Err(error(ErrorKind::Offline));
            }
            if request.media.url.parse::<u64>().unwrap() <= shop.expired {
                return Err(error(ErrorKind::Expired));
            }
            Ok(shop.files[&(song, request.media.quality)].clone())
        });
        let shop = self.clone();
        Box::pin(async move {
            let stream: AudioStream = Box::pin(Transfer {
                shop,
                song,
                file: answer?,
                range: request.range,
            });
            Ok(stream)
        })
    }

    fn account(&self) -> Answer<Option<Account>> {
        unused()
    }

    fn login_code(&self) -> Answer<LoginCode> {
        unused()
    }

    fn login_step(&self, _: &LoginCode) -> Answer<LoginStep> {
        unused()
    }

    fn sign_out(&self) -> Answer<()> {
        unused()
    }

    fn session_ended(&self) -> Answer<SessionEnd> {
        unused()
    }

    fn my_playlists(&self) -> Answer<Vec<PlaylistSummary>> {
        unused()
    }

    fn playlist(&self, _: PlaylistId) -> Answer<Playlist> {
        unused()
    }

    fn songs(&self, _: Vec<SongId>) -> Answer<Vec<Song>> {
        unused()
    }
}

fn unused<T>() -> T {
    unreachable!("the player has no use for this")
}

// The sound device.

pub const RATE: u32 = 48_000;
const BLOCK: usize = 480;

/// A sound device that plays only as much as it is told to, and never before
/// the decoders are ready.
pub struct Desk {
    pub sound: Watched<Heard>,
    state: Mutex<DeskState>,
}

#[derive(Default)]
pub struct Heard {
    /// The left channel, silence included.
    pub samples: Vec<f32>,
    /// Frames that were not silent, and how many there may be.
    pub count: u64,
    pub allowed: u64,
}

#[derive(Default)]
struct DeskState {
    devices: Vec<Device>,
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    lost: Option<Box<dyn Fn() + Send>>,
}

impl Desk {
    pub fn new(devices: &[&str]) -> Arc<Self> {
        let desk = Arc::new(Self {
            sound: Watched::new(Heard::default()),
            state: Mutex::default(),
        });
        desk.state.lock().unwrap().devices = devices.iter().map(|name| device(name)).collect();
        desk
    }

    /// Lets it play for this long, beyond what it was allowed before.
    pub fn allow(&self, time: Duration) {
        let frames = (time.as_secs_f64() * f64::from(RATE)) as u64;
        self.sound.change(|sound| sound.allowed += frames);
    }

    /// The same, and waits until it has.
    #[track_caller]
    pub fn hear(&self, time: Duration) {
        self.allow(time);
        self.sound
            .until("enough sound", |sound| sound.count >= sound.allowed);
    }

    /// Whether it has played as much as it was allowed to.
    pub fn is_done(&self) -> bool {
        let sound = self.sound.get();
        sound.count >= sound.allowed
    }

    /// Waits until the last sound has faded away.
    #[track_caller]
    pub fn until_silent(&self) {
        self.sound.until("silence", |sound| {
            let last = sound.samples.last_chunk::<1000>();
            last.is_some_and(|last| last.iter().all(|sample| *sample == 0.0))
        });
    }

    /// What was heard from the first sound to the last.
    pub fn heard(&self) -> Vec<f32> {
        let samples = &self.sound.get().samples;
        let first = samples.iter().position(|sample| *sample != 0.0);
        let last = samples.iter().rposition(|sample| *sample != 0.0);
        first.map_or(Vec::new(), |first| samples[first..=last.unwrap()].to_vec())
    }

    /// Whether anything of a song was heard at its full level.
    pub fn has_heard(&self, song: u64) -> bool {
        self.sound
            .get()
            .samples
            .iter()
            .any(|sample| is_level(*sample, song))
    }

    pub fn set_devices(&self, devices: &[&str]) {
        let mut state = self.state.lock().unwrap();
        state.devices = devices.iter().map(|name| device(name)).collect();
        if devices.is_empty()
            && let Some(lost) = state.lost.take()
        {
            lost();
        }
        if let Some(changed) = &state.changed {
            changed();
        }
    }
}

pub fn is_level(sample: f32, song: u64) -> bool {
    (sample - level(song)).abs() < 1e-3
}

fn device(name: &str) -> Device {
    Device {
        id: DeviceId(name.into()),
        name: name.into(),
        is_default: true,
    }
}

pub struct DeskHost(pub Arc<Desk>);

struct DeskStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl audio::Stream for DeskStream {}

impl Drop for DeskStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().unwrap().join().unwrap();
    }
}

impl Host for DeskHost {
    fn devices(&mut self) -> Vec<Device> {
        self.0.state.lock().unwrap().devices.clone()
    }

    fn watch(&mut self, changed: Box<dyn Fn() + Send + Sync>) {
        self.0.state.lock().unwrap().changed = Some(changed);
    }

    fn open(
        &mut self,
        _: &DeviceId,
        renderer: MakeRenderer<'_>,
        lost: Box<dyn Fn() + Send>,
    ) -> Result<Box<dyn audio::Stream>, OutputError> {
        self.0.state.lock().unwrap().lost = Some(lost);
        let mut renderer = renderer(RATE);
        let stop = Arc::new(AtomicBool::new(false));
        let (desk, stopped) = (self.0.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut block = [0.0; 2 * BLOCK];
            let mut waited = 0;
            while !stopped.load(Ordering::Relaxed) {
                // Also takes in what the engine wants. A track that is cut off
                // before much of it was decoded never gets ready, so there is
                // an end to waiting, as with a real device.
                let ready = renderer.is_ready(BLOCK) || waited > 300;
                waited = if ready { 0 } else { waited + 1 };
                let may = {
                    let sound = desk.sound.get();
                    sound.count < sound.allowed
                };
                let mut silent = true;
                if ready && may {
                    renderer.render(&mut block, 2, Duration::ZERO);
                    let left = block.iter().step_by(2).copied();
                    let count = left.clone().filter(|sample| *sample != 0.0).count();
                    silent = count == 0;
                    desk.sound.change(|sound| {
                        sound.samples.extend(left);
                        sound.count += count as u64;
                    });
                }
                if silent {
                    sleep(Duration::from_millis(1));
                }
            }
        });
        Ok(Box::new(DeskStream {
            stop,
            thread: Some(thread),
        }))
    }
}
