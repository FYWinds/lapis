//! A fake service, sound device and clock that are controlled by the tests.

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
use lapis_audio::{
    self as audio, Device, DeviceId, Host, Listener, MakeRenderer, OutputError, Program, Renderer,
    TestTime,
};
use lapis_model::{
    Answer, AudioRequest, AudioStream, DailySong, DislikeReason, Download, Error, ErrorKind, Media,
    MediaRequest, MetIn, Picks, PlayReport, PlaylistId, Purpose, Quality, Recommendations,
    Reporting, Result, Roamed, Scene, SongId, Sound, Track, Trial,
};

use crate::{cache::digest, clock::Clock};

/// Long enough for a busy machine. Only reached when a test fails.
const PATIENCE: Duration = Duration::from_secs(20);
/// The polling interval for conditions without a notification.
const LOOK: Duration = Duration::from_micros(200);

/// Polls for a condition that has no notification, such as the work of the
/// engine and the disk on their own threads.
#[track_caller]
pub fn until(mut is: impl FnMut() -> bool, what: impl FnOnce() -> String) {
    let start = Instant::now();
    while !is() {
        assert!(
            start.elapsed() < PATIENCE,
            "timed out waiting for: {}",
            what()
        );
        sleep(LOOK);
    }
}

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

    /// Waits without a timeout.
    fn until_told(&self, is: impl Fn(&T) -> bool) {
        let value = self.get();
        drop(self.changed.wait_while(value, |value| !is(value)).unwrap());
    }

    #[track_caller]
    pub fn until(&self, what: &str, is: impl Fn(&T) -> bool) {
        let value = self.get();
        let (value, late) = self
            .changed
            .wait_timeout_while(value, PATIENCE, |value| !is(value))
            .unwrap();
        // Release the lock first: a panic would poison it for the other threads.
        drop(value);
        assert!(!late.timed_out(), "timed out waiting for: {what}");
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
    pub fn now(&self) -> Instant {
        self.start + self.state.get().passed
    }

    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            start: Instant::now(),
            state: Watched::new(Sleepers::default()),
        })
    }

    /// Advances the clock.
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

    /// Waits until something sleeps for exactly this long.
    #[track_caller]
    pub fn until_asleep(&self, length: Duration) {
        let what = format!("a timer of {length:?}");
        self.state.until(&what, |state| {
            let mut asleep = state.asleep.iter();
            asleep.any(|sleeper| sleeper.length == length && sleeper.until > state.passed)
        });
    }

    /// Waits for such a sleeper, then advances the clock by that time.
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
        self.0.now()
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
    /// A request was dropped before it was answered.
    Dropped(u64),
    Audio {
        song: u64,
        range: Range<u64>,
        purpose: Purpose,
    },
    Roam(Vec<u64>),
    Heartbeat(u64),
    Skipped(Roamed, Duration),
    Disliked(Roamed, Arc<str>),
    Undone(u64, Arc<str>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Halt {
    Awaited,
    Reached,
    Over,
}

/// The state and behavior of the fake service, by song ID.
#[derive(Default)]
pub struct Shop {
    pub calls: Vec<Call>,
    files: HashMap<(u64, Quality), Arc<[u8]>>,
    /// Errors for the next address requests. Later requests succeed.
    pub refuse: HashMap<u64, VecDeque<ErrorKind>>,
    /// Address requests for these songs are not answered.
    pub held: HashSet<u64>,
    /// The byte at which transfers stall until this is changed.
    pub stop_at: HashMap<u64, u64>,
    /// The bytes at which transfers fail, once each.
    pub break_at: HashMap<u64, VecDeque<u64>>,
    /// Addresses up to this number have expired.
    pub expired: u64,
    pub offline: bool,
    /// New addresses for these songs come with the digest of a different file.
    pub replaced: HashSet<u64>,
    pub trial: Option<Trial>,
    pub duration: Option<Duration>,
    pub gain: Option<f32>,
    /// Reported as the size of all files, regardless of the real one.
    pub size: Option<u64>,
    addresses: u64,
    /// The transferred byte ranges in order.
    pub given: Vec<(u64, Range<u64>)>,
    /// Responses to requests for roaming and heartbeat songs. Requests wait while
    /// there are none.
    pub roams: VecDeque<Result<Picks>>,
    pub hearts: VecDeque<Result<Picks>>,
    /// Blocks the next roaming response at a point where it can no longer be
    /// canceled, until the test releases it.
    pub halt: Option<Arc<Watched<Halt>>>,
    pub refuse_dislike: Option<ErrorKind>,
    /// Dislikes are not answered while this is set.
    pub hold_dislikes: bool,
    pub reports: Vec<PlayReport>,
    pub refuse_reports: Option<ErrorKind>,
    /// Reports are not answered while this is set.
    pub hold_reports: bool,
    /// The playlists whose play count was increased.
    pub counted: Vec<u64>,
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

/// The sample value of a song. Distinguishable from other songs and silence.
pub fn level(song: u64) -> f32 {
    song as f32 * 0.02
}

/// A WAV file in which every sample has the same value.
pub fn wav(level: f32, rate: u32, seconds: f64) -> Vec<u8> {
    let frames = (f64::from(rate) * seconds) as usize;
    let data = frames as u32 * 8;
    let mut file = Vec::with_capacity(data as usize + 44);
    file.extend(b"RIFF");
    file.extend((36 + data).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Format 3 (floating point), two channels.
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

    /// Adds a song to the catalog.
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

    /// Waits until `ready` returns a value.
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
    Error::new(kind, "test error")
}

fn media(shop: &mut Shop, request: MediaRequest) -> Result<Media> {
    let song = number(request.track);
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
        track: request.track,
        url: shop.addresses.to_string().into(),
        quality: *quality,
        container: None,
        size: shop.size.unwrap_or(file.len() as u64),
        bitrate: 8 * file[28..32]
            .iter()
            .rev()
            .fold(0, |n, b| n << 8 | u32::from(*b)),
        gain: shop.gain,
        peak: None,
        md5: Some(digest.into()),
        valid_for: Duration::from_secs(1200),
        duration: shop.duration,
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

impl Sound for TestBackend {
    fn media(&self, request: MediaRequest) -> Answer<Media> {
        let song = number(request.track);
        self.change(|shop| {
            let call = Call::Media(song, request.quality, request.scene);
            shop.calls.push(call);
        });
        let unanswered = Unanswered {
            shop: self.clone(),
            song,
            answered: false,
        };
        let answer =
            self.when(move |shop| (!shop.held.contains(&song)).then(|| media(shop, request)));
        Box::pin(async move {
            // Move the whole struct into the future, not only the field that is set.
            let mut unanswered = unanswered;
            let answer = answer.await;
            unanswered.answered = true;
            answer
        })
    }

    fn audio(&self, request: AudioRequest) -> Answer<AudioStream> {
        let song = number(request.media.track);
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

    fn download(&self, _: Track, _: Quality) -> Answer<Download> {
        unused()
    }
}

impl Recommendations for TestBackend {
    fn roam(&self, like: Vec<SongId>) -> Answer<Picks> {
        let like = like.into_iter().map(|song| song.0).collect();
        self.change(|shop| shop.calls.push(Call::Roam(like)));
        let answer = self.when(|shop| Some((shop.roams.pop_front()?, shop.halt.take())));
        Box::pin(async {
            let (answer, halt) = answer.await;
            if let Some(halt) = halt {
                halt.change(|halt| *halt = Halt::Reached);
                halt.until("the halt to end", |halt| *halt == Halt::Over);
            }
            answer
        })
    }

    fn heartbeat(&self, seed: SongId) -> Answer<Picks> {
        self.change(|shop| shop.calls.push(Call::Heartbeat(seed.0)));
        Box::pin(self.when(|shop| shop.hearts.pop_front()))
    }

    fn skip_roamed(&self, skipped: Roamed, listened: Duration) -> Answer<()> {
        self.change(|shop| shop.calls.push(Call::Skipped(skipped, listened)));
        Box::pin(async { Ok(()) })
    }

    fn dislike_roamed(&self, song: Roamed, reason: DislikeReason) -> Answer<()> {
        let answer = self.change(|shop| {
            shop.calls.push(Call::Disliked(song, reason.key));
            shop.refuse_dislike.map_or(Ok(()), |kind| Err(error(kind)))
        });
        let taken = self.when(|shop| (!shop.hold_dislikes).then_some(()));
        Box::pin(async {
            taken.await;
            answer
        })
    }

    fn undo_dislike(&self, song: SongId, reason: DislikeReason) -> Answer<()> {
        self.change(|shop| shop.calls.push(Call::Undone(song.0, reason.key)));
        Box::pin(async { Ok(()) })
    }

    fn dislike_reasons(&self, _: SongId, _: MetIn) -> Answer<Vec<DislikeReason>> {
        unused()
    }

    fn dislike_daily(
        &self,
        _: SongId,
        _: MetIn,
        _: Option<Arc<str>>,
        _: DislikeReason,
    ) -> Answer<Option<DailySong>> {
        unused()
    }
}

impl Reporting for TestBackend {
    fn report(&self, report: PlayReport) -> Answer<()> {
        let answer = self.change(|shop| {
            shop.reports.push(report);
            shop.refuse_reports.map_or(Ok(()), |kind| Err(error(kind)))
        });
        let taken = self.when(|shop| (!shop.hold_reports).then_some(()));
        Box::pin(async {
            taken.await;
            answer
        })
    }

    fn count_playlist_play(&self, id: PlaylistId) -> Answer<()> {
        self.change(|shop| shop.counted.push(id.0));
        Box::pin(async { Ok(()) })
    }

    fn set_reporting(&self, _: bool) -> Answer<()> {
        unused()
    }
}

fn unused<T>() -> T {
    unreachable!("not used by the player")
}

/// The ID of any kind of track.
pub fn number(track: Track) -> u64 {
    match track {
        Track::Song(id) => id.0,
        Track::Episode(id) => id.0,
        Track::File(id) => id.0,
    }
}

// The sound device.

pub const RATE: u32 = 48_000;
const BLOCK: usize = 480;
/// Number of zero samples after which the output counts as silent.
const SILENCE: usize = 2 * BLOCK;

/// A sound device that plays only as much as the test allows, and only when the
/// decoders are ready.
pub struct Desk {
    pub sound: Watched<Heard>,
    state: Mutex<DeskState>,
    /// The clock of the engine. It only advances while a sound is played.
    pub time: Arc<TestTime>,
}

#[derive(Default)]
pub struct Heard {
    /// The left channel. Long silences are shortened.
    pub samples: Vec<f32>,
    /// The length of `samples` when the current device was opened.
    pub opened_at: usize,
    /// The number of non-silent frames played, and the maximum allowed.
    pub count: u64,
    pub allowed: u64,
    is_rendering: bool,
}

#[derive(Default)]
struct DeskState {
    devices: Vec<Device>,
    changed: Option<Box<dyn Fn() + Send + Sync>>,
    lost: Option<Box<dyn Fn() + Send>>,
    listens: bool,
}

impl Desk {
    pub fn new(devices: &[&str]) -> Arc<Self> {
        let desk = Arc::new(Self {
            sound: Watched::new(Heard::default()),
            state: Mutex::default(),
            time: TestTime::new(),
        });
        desk.state.lock().unwrap().devices = devices.iter().map(|name| device(name)).collect();
        desk
    }

    /// Allows this much more audio to be played.
    pub fn allow(&self, time: Duration) {
        let frames = (time.as_secs_f64() * f64::from(RATE)) as u64;
        self.sound.change(|sound| sound.allowed += frames);
    }

    /// Revokes what was allowed but has not been played yet.
    pub fn forbid(&self) {
        self.sound.change(|sound| sound.allowed = sound.count);
        self.sound
            .until("the end of the block", |sound| !sound.is_rendering);
        self.sound.change(|sound| sound.allowed = sound.count);
    }

    /// Allows this much more audio and waits until it has been played.
    #[track_caller]
    pub fn hear(&self, time: Duration) {
        self.allow(time);
        self.sound
            .until("enough audio", |sound| sound.count >= sound.allowed);
    }

    /// Whether the engine listens to other programs.
    pub fn is_listened_to(&self) -> bool {
        self.state.lock().unwrap().listens
    }

    /// Whether everything that was allowed has been played.
    pub fn is_done(&self) -> bool {
        let sound = self.sound.get();
        sound.count >= sound.allowed
    }

    /// Waits until the output is silent.
    #[track_caller]
    pub fn until_silent(&self) {
        self.sound.until("silence", |sound| {
            let last = sound.samples.last_chunk::<SILENCE>();
            last.is_some_and(|last| last.iter().all(|sample| *sample == 0.0))
        });
    }

    /// The samples from the first non-silent one to the last.
    pub fn heard(&self) -> Vec<f32> {
        let samples = &self.sound.get().samples;
        let first = samples.iter().position(|sample| *sample != 0.0);
        let last = samples.iter().rposition(|sample| *sample != 0.0);
        first.map_or(Vec::new(), |first| samples[first..=last.unwrap()].to_vec())
    }

    /// Replaces the devices and reports the current one as lost. Without one, the
    /// engine looks up the new ones after a moment, see [`Desk::time`].
    pub fn set_devices(&self, devices: &[&str]) {
        let mut state = self.state.lock().unwrap();
        state.devices = devices.iter().map(|name| device(name)).collect();
        if let Some(lost) = state.lost.take() {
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
    desk: Arc<Desk>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl audio::Stream for DeskStream {}

impl Drop for DeskStream {
    fn drop(&mut self) {
        let stop = &self.stop;
        let sound = &self.desk.sound;
        sound.change(|_| stop.store(true, Ordering::Relaxed));
        self.thread.take().unwrap().join().unwrap();
    }
}

impl Host for DeskHost {
    fn devices(&mut self) -> Result<Vec<Device>, OutputError> {
        Ok(self.0.state.lock().unwrap().devices.clone())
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
        self.0
            .sound
            .change(|sound| sound.opened_at = sound.samples.len());
        let mut renderer = renderer(RATE);
        let stop = Arc::new(AtomicBool::new(false));
        let (desk, stopped) = (self.0.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut block = [0.0; 2 * BLOCK];
            let mut silence = 0;
            while !stopped.load(Ordering::Relaxed) {
                // This also processes pending engine commands.
                let is_ready =
                    |renderer: &mut Renderer| renderer.is_ready(BLOCK) && !renderer.awaits_start();
                let ready = is_ready(&mut renderer);
                desk.sound.until_told(|sound| {
                    sound.count < sound.allowed || stopped.load(Ordering::Relaxed)
                });
                if !ready || !is_ready(&mut renderer) {
                    silence = 0;
                    sleep(LOOK);
                    continue;
                }
                let is_allowed = desk.sound.change(|sound| {
                    sound.is_rendering = sound.count < sound.allowed;
                    sound.is_rendering
                });
                if !is_allowed {
                    continue;
                }
                renderer.render(&mut block, 2, Duration::ZERO);
                let left = block.iter().step_by(2).copied();
                let count = left.clone().filter(|sample| *sample != 0.0).count();
                silence = if count == 0 { silence + BLOCK } else { 0 };
                let is_long = silence > SILENCE;
                if !is_long {
                    desk.time.pass(Duration::from_secs(BLOCK as u64) / RATE);
                }
                desk.sound.change(|sound| {
                    if !is_long {
                        sound.samples.extend(left);
                        sound.count += count as u64;
                    }
                    sound.is_rendering = false;
                });
                if is_long {
                    sleep(LOOK);
                }
            }
        });
        Ok(Box::new(DeskStream {
            desk: self.0.clone(),
            stop,
            thread: Some(thread),
        }))
    }

    fn listener(&mut self, _: Box<dyn Fn() + Send + Sync>) -> Option<Box<dyn Listener>> {
        self.0.state.lock().unwrap().listens = true;
        Some(Box::new(DeskListener(self.0.clone())))
    }
}

/// Hears nothing. The tests report the programs to the player themselves.
struct DeskListener(Arc<Desk>);

impl Listener for DeskListener {
    fn set_device(&mut self, _: Option<&DeviceId>) -> bool {
        true
    }

    fn poll(&mut self, _: &mut dyn FnMut(&Program)) -> bool {
        false
    }
}

impl Drop for DeskListener {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().listens = false;
    }
}
