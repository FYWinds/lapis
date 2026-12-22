//! What the player does. Everything here runs under one lock and returns at
//! once; what has to wait is a task, which comes back with its result.
//!
//! A task may finish just when it is no longer wanted. So may an event of the
//! engine be about a track that was replaced in the meantime. That is why both
//! carry a number, which has to be that of something that is still there.

use std::{
    collections::HashMap,
    io,
    ops::Range,
    sync::{Arc, Weak},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use async_executor::{Executor, Task};
use lapis_audio::{
    self as audio, Crossfade, Curve, Device, DeviceId, Engine, Equalizer, MAX_SPEED, MIN_SPEED,
    State, TrackId,
};
use lapis_model::{
    AlbumRef, Error, ErrorKind, Media, MediaRequest, Origin, PlayEnd, PlayReport, PlayState,
    Playability, PlaylistId, Purpose, Quality, Result, Song, SongId, Track,
};

use self::{
    load::Load,
    playing::{By, Now},
    report::{Hearing, Window},
    roam::Disliked,
};
use super::{Fade, Heard, Paused, Position, Setback, Settings, Shared, Snapshot, Timer};
use crate::{
    Listener, LocalFiles,
    clock::Clock,
    fetch::{Fetcher, Kind, Sound},
    queue::{Adding, Candidate, Queue, Refused, Source, Step},
};

/// What all songs are brought to, in LUFS.
const LOUDNESS: f32 = -14.0;
/// How often it is considered to load what comes next.
const TICK: Duration = Duration::from_secs(2);

#[cfg(test)]
mod inspect;
mod load;
mod playing;
mod report;
mod roam;

pub(super) struct Core {
    me: Weak<Shared>,
    executor: Arc<Executor<'static>>,
    clock: Arc<dyn Clock>,
    fetcher: Arc<Fetcher>,
    engine: Engine,
    engine_state: State,
    devices: Arc<[Device]>,
    output: Option<Device>,

    queue: Arc<Queue>,
    settings: Settings,
    listener: Option<Listener>,
    details: HashMap<Track, Detail>,
    /// Where tracks start that do not start at the beginning.
    starts: HashMap<Track, Duration>,

    now: Now,
    /// What plays after the current track, once it makes sense to load it.
    next: Option<Load>,
    /// Where the current track starts, and later where it was last seen.
    from: Duration,
    paused: bool,
    jobs: HashMap<Errand, Job>,

    timer: Option<Timer>,

    /// What the songs that are asked for are to be like.
    asked_like: Vec<SongId>,
    /// Songs that came with an answer of the service, not with a list.
    picked: HashMap<SongId, Song>,
    setback: Option<Setback>,
    /// What can be taken back, and telling the service of it.
    disliked: Vec<Disliked>,

    hearing: Option<Hearing>,
    /// Not told yet.
    heard: Vec<Heard>,
    /// This playlist was started, and nothing of it was heard yet.
    uncounted: Option<PlaylistId>,
    window: Window,
    reports: Sender<PlayReport>,
    /// The other end, to take back what is still there.
    unreported: Receiver<PlayReport>,

    last_number: u64,
    /// What everybody was told last.
    told: Option<Snapshot>,
}

/// What is under way at most once.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Errand {
    /// Seeing now and then what is worth loading.
    Tick,
    /// Going on after a failure.
    Skip,
    /// Stopping when the time of the timer has come.
    Alarm,
    /// Asking for more songs to roam.
    Songs,
    /// Asking for the songs of the heartbeat mode.
    Heartbeat,
}

struct Job {
    number: u64,
    _task: Task<()>,
}

/// What is known about a song.
struct Detail {
    album: AlbumRef,
    duration: Duration,
    play: Playability,
}

impl Core {
    #[expect(clippy::too_many_arguments, reason = "called once")]
    pub fn new(
        me: Weak<Shared>,
        executor: Arc<Executor<'static>>,
        clock: Arc<dyn Clock>,
        fetcher: Fetcher,
        engine: Engine,
        listener: Option<Listener>,
        Paused { mut queue, at }: Paused,
        mut settings: Settings,
        (reports, unreported): (Sender<PlayReport>, Receiver<PlayReport>),
    ) -> Self {
        settings.podcast_speed = speed_within_limits(settings.podcast_speed);
        engine.set_volume(settings.volume);
        engine.set_equalizer(settings.equalizer);
        engine.set_normalization(settings.normalize.then_some(LOUDNESS));
        engine.select_device(settings.device.clone());
        Arc::make_mut(&mut queue).expire_roam(clock.wall());
        Self {
            me,
            executor,
            clock,
            fetcher: Arc::new(fetcher),
            devices: engine.devices().into(),
            engine,
            engine_state: State::Stopped,
            output: None,
            queue,
            settings,
            listener,
            details: HashMap::new(),
            starts: HashMap::new(),
            now: Now::Idle,
            next: None,
            from: at,
            paused: true,
            jobs: HashMap::new(),
            timer: None,
            asked_like: Vec::new(),
            picked: HashMap::new(),
            setback: None,
            disliked: Vec::new(),
            hearing: None,
            heard: Vec::new(),
            uncounted: None,
            window: Window::default(),
            reports,
            unreported,
            last_number: 0,
            told: None,
        }
    }

    /// Stops, and takes no more reports than there are. The service is not told
    /// that the current track is over: it does not expect that.
    pub fn quit(&mut self) {
        self.tell_heard();
        self.hearing = None;
        self.close();
        self.reports.close();
    }

    /// Drops everything that has to do with playing.
    pub fn close(&mut self) {
        self.engine.stop();
        self.next = None;
        self.set_now(Now::Idle);
        self.jobs.remove(&Errand::Tick);
    }

    /// To be called after every change. True if there is something to tell.
    pub fn settle(&mut self) -> bool {
        self.count();
        self.note_mode();
        // Everybody goes by whether it is another one: they draw it anew, and
        // write all of it to the disk.
        if let Some(told) = &self.told
            && !Arc::ptr_eq(&told.queue, &self.queue)
            && told.queue == self.queue
        {
            self.queue = told.queue.clone();
        }
        let snapshot = self.snapshot();
        if snapshot.state != PlayState::Playing {
            self.jobs.remove(&Errand::Tick);
        } else if !self.jobs.contains_key(&Errand::Tick) {
            self.later(Errand::Tick, self.clock.sleep(TICK), |core, ()| {
                core.from = core.at();
                core.plan();
            });
        }
        if snapshot.state == PlayState::Playing {
            self.hear_change();
        }
        let changed = self.told.as_ref() != Some(&snapshot);
        self.told = Some(snapshot);
        changed
    }

    pub fn snapshot(&self) -> Snapshot {
        let state = if self.track().is_none() {
            PlayState::Empty
        } else {
            match &self.now {
                Now::Failed { error, .. }
                | Now::OutOfSongs {
                    failed: Some(error),
                } => PlayState::Failed(error.clone()),
                _ if self.paused => PlayState::Paused,
                _ if self.engine_state == State::NoOutput => {
                    PlayState::Failed(Error::new(ErrorKind::NoOutput, "no device to play on"))
                }
                Now::Track { load, .. }
                    if load.has_started() && self.engine_state == State::Playing =>
                {
                    PlayState::Playing
                }
                _ => PlayState::Loading,
            }
        };
        let sound = self.sound();
        Snapshot {
            state,
            queue: self.queue.clone(),
            stream: sound.map(|sound| sound.stream),
            setback: self.setback.clone(),
            settings: self.settings.clone(),
            devices: self.devices.clone(),
            output: self.output.clone(),
            speed: self.speed(),
            timer: self.timer,
        }
    }

    pub fn position(&self) -> Position {
        let at = self.at();
        let length = self.length();
        let sound = self.sound();
        let buffered = match (sound, length) {
            (Some(sound), Some(length)) => buffered(sound, at, length),
            _ => at..at,
        };
        Position {
            at,
            length,
            buffered,
        }
    }

    fn at(&self) -> Duration {
        let id = self.load().and_then(Load::id);
        self.engine
            .position()
            .filter(|position| Some(position.track) == id)
            .map_or(self.from, |position| position.at)
    }

    fn length(&self) -> Option<Duration> {
        match self.load() {
            Some(load) => self.plays(load),
            None => self.detail(self.track()?).map(|detail| detail.duration),
        }
    }

    fn track(&self) -> Option<Track> {
        self.queue.current().map(|entry| entry.track)
    }

    fn detail(&self, track: Track) -> Option<&Detail> {
        self.details.get(&track)
    }

    fn queue(&mut self) -> &mut Queue {
        Arc::make_mut(&mut self.queue)
    }

    fn number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Does something that takes time and comes back with the result.
    fn spawn<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T) + Send + 'static,
    ) -> Task<()> {
        let me = self.me.clone();
        self.executor.spawn(async move {
            let result = work.await;
            if let Some(shared) = me.upgrade() {
                shared.update(|core| done(core, result));
            }
        })
    }

    /// Like [`spawn`](Self::spawn), in place of the errand of this kind there
    /// is. `done` is only for one that is still wanted: a task that waits for
    /// its turn here already goes on although it was dropped.
    fn later<T: Send + 'static>(
        &mut self,
        errand: Errand,
        work: impl Future<Output = T> + Send + 'static,
        done: impl FnOnce(&mut Self, T) + Send + 'static,
    ) {
        let number = self.number();
        let task = self.spawn(work, move |core, result| {
            let job = core.jobs.get(&errand);
            if job.is_some_and(|job| job.number == number) {
                core.jobs.remove(&errand);
                done(core, result);
            }
        });
        let job = Job {
            number,
            _task: task,
        };
        self.jobs.insert(errand, job);
    }

    // Commands.

    pub fn play(
        &mut self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<(), Refused> {
        let (details, files) = (&self.details, &self.fetcher.files);
        let list = list.into_iter();
        let list = list.map(|candidate| judged(details, files, candidate));
        let origin = source.origin;
        let step = Arc::make_mut(&mut self.queue).play(list, start, source)?;
        // Another track of the playlist that plays is no new start of it.
        let goes_on = start.is_some() && self.plays_from(origin);
        self.end_for(origin);
        self.uncounted = match origin {
            Origin::Playlist(id) if !goes_on => Some(id),
            _ => None,
        };
        self.obey(step, By::User);
        Ok(())
    }

    pub fn step(&mut self, step: impl FnOnce(&mut Queue) -> Step) {
        let step = step(self.queue());
        self.obey(step, By::User);
        self.plan();
    }

    pub fn add(&mut self, tracks: impl IntoIterator<Item = Candidate>, source: Source) {
        let (details, files) = (&self.details, &self.fetcher.files);
        let tracks = tracks.into_iter();
        let tracks = tracks.map(|track| judged(details, files, track));
        let queue = Arc::make_mut(&mut self.queue);
        let step = match self.settings.adding {
            Adding::Next => queue.play_next(tracks, source),
            Adding::Line => queue.line_up(tracks, source),
        };
        self.obey(step, By::User);
        self.plan();
    }

    pub fn edit(&mut self, edit: impl FnOnce(&mut Queue)) {
        edit(self.queue());
        self.plan();
    }

    pub fn learn<'a>(&mut self, songs: impl IntoIterator<Item = (Track, &'a Song)>) {
        let mut known = Vec::new();
        for (track, song) in songs {
            let play = Some(song.access.play);
            let play = playable(&self.fetcher.files, track, play);
            known.push(Candidate {
                play,
                ..track.into()
            });
            self.know(track, song);
        }
        self.queue().update(known);
        self.plan();
    }

    fn know(&mut self, track: Track, song: &Song) {
        let detail = Detail {
            album: song.album.clone(),
            duration: song.duration,
            play: song.access.play,
        };
        self.details.insert(track, detail);
    }

    pub fn set_start(&mut self, track: Track, start: Option<Duration>) {
        match start {
            Some(start) => self.starts.insert(track, start),
            None => self.starts.remove(&track),
        };
        self.plan();
    }

    pub fn switch_account(&mut self, listener: Option<Listener>, new: Paused) -> Paused {
        self.drop_reports();
        self.hearing = None;
        let left = Paused {
            queue: self.queue.clone(),
            at: self.at(),
        };
        self.close();
        self.queue = new.queue;
        let now = self.clock.wall();
        self.queue().expire_roam(now);
        self.listener = listener;
        self.details.clear();
        self.fetcher.recent.clear();
        self.from = new.at;
        self.paused = true;
        self.timer = None;
        self.jobs.clear();
        self.picked.clear();
        self.starts.clear();
        self.setback = None;
        self.disliked.clear();
        left
    }

    pub fn set_listener(&mut self, listener: Option<Listener>) {
        let user = |listener: Option<Listener>| listener.map(|listener| listener.user);
        if user(listener) != user(self.listener) {
            self.drop_reports();
        }
        if listener == self.listener {
            return;
        }
        self.listener = listener;
        // The answers that are still to come would be those to somebody else.
        if let Now::Track { load, switch } = &self.now
            && (load.sound().is_none() || switch.is_some())
        {
            self.reopen();
        }
        self.plan();
    }

    pub fn set_timer(&mut self, timer: Timer) {
        self.timer = Some(timer);
        self.jobs.remove(&Errand::Alarm);
        self.plan();
    }

    pub fn stop_in(&mut self, time: Duration) {
        let Some(at) = self.clock.now().checked_add(time) else {
            // That is never.
            return self.cancel_timer();
        };
        self.set_timer(Timer::At(at));
        self.later(Errand::Alarm, self.clock.sleep(time), |core, ()| {
            core.pause();
            core.cancel_timer();
        });
    }

    pub fn cancel_timer(&mut self) {
        self.timer = None;
        self.jobs.remove(&Errand::Alarm);
        self.plan();
    }

    /// The current track is over. Whether the timer waited for that.
    fn take_track_end(&mut self) -> bool {
        self.timer
            .take_if(|timer| *timer == Timer::TrackEnd)
            .is_some()
    }

    pub fn pause(&mut self) {
        self.from = self.at();
        self.paused = true;
        self.jobs.remove(&Errand::Skip);
        self.engine.pause();
    }

    pub fn resume(&mut self) {
        let Some(track) = self.track() else {
            return;
        };
        if self.engine_state == State::NoOutput {
            // The engine looks for a device again only when it starts to play.
            self.engine.pause();
        }
        self.paused = false;
        match &mut self.now {
            Now::Track { load, .. } => {
                // Otherwise it plays as soon as it is there.
                if load.id().is_some() {
                    self.engine.resume();
                }
            }
            Now::Idle | Now::Failed { .. } => self.start(track, self.from, By::Itself),
            Now::OutOfSongs { failed } => {
                // Unless they are still on their way.
                if failed.take().is_some() {
                    let step = self.queue().finished();
                    self.obey(step, By::Itself);
                }
            }
        }
    }

    pub fn seek(&mut self, to: Duration) {
        self.from = to;
        if self.load().is_some_and(|load| load.id().is_some()) {
            self.engine.seek(to);
        }
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.settings.volume = volume;
        self.engine.set_volume(volume);
    }

    pub fn set_equalizer(&mut self, equalizer: Equalizer) {
        self.settings.equalizer = equalizer;
        self.engine.set_equalizer(equalizer);
    }

    pub fn set_normalize(&mut self, normalize: bool) {
        self.settings.normalize = normalize;
        self.engine.set_normalization(normalize.then_some(LOUDNESS));
    }

    pub fn set_fade(&mut self, fade: Fade) {
        self.settings.fade = fade;
        self.plan();
    }

    pub fn set_adding(&mut self, adding: Adding) {
        self.settings.adding = adding;
    }

    pub fn set_podcast_speed(&mut self, speed: f32) {
        self.settings.podcast_speed = speed_within_limits(speed);
        self.engine.set_speed(self.speed());
        self.plan();
    }

    fn speed(&self) -> f32 {
        self.track().map_or(1.0, |track| self.speed_of(track))
    }

    fn speed_of(&self, track: Track) -> f32 {
        match track {
            Track::Episode(_) => self.settings.podcast_speed,
            Track::Song(_) | Track::File(_) => 1.0,
        }
    }

    pub fn select_device(&mut self, device: Option<DeviceId>) {
        self.settings.device = device.clone();
        self.engine.select_device(device);
    }

    pub fn set_quality(&mut self, quality: Quality) {
        self.settings.quality = quality;
        if let Now::Track { load, switch } = &mut self.now {
            *switch = None;
            if load.wish.quality != quality {
                self.reopen();
            }
        }
        self.plan();
    }

    fn is_same_album(&self, one: Track, other: Track) -> bool {
        match (self.detail(one), self.detail(other)) {
            (Some(one), Some(other)) => {
                let (one, other) = (&one.album, &other.album);
                // Zero is no album of the catalogue. Then only the name tells.
                one.id == other.id
                    && (one.id.0 != 0 || one.name == other.name && !one.name.is_empty())
            }
            _ => {
                // Then the list tells, for what is of the list.
                let source = self.queue.source();
                let current = self.queue.current().and_then(|current| current.source);
                source.is_some_and(|source| matches!(source.origin, Origin::Album(_)))
                    && current == source
                    && self.queue.line().next().is_none()
            }
        }
    }
}

fn judged(
    details: &HashMap<Track, Detail>,
    files: &Option<Arc<dyn LocalFiles>>,
    mut candidate: Candidate,
) -> Candidate {
    let track = candidate.track;
    let play = candidate.play;
    let play = play.or_else(|| details.get(&track).map(|detail| detail.play));
    candidate.play = playable(files, track, play);
    candidate
}

/// What was downloaded plays, whatever the service says about it.
fn playable(
    files: &Option<Arc<dyn LocalFiles>>,
    track: Track,
    play: Option<Playability>,
) -> Option<Playability> {
    let is_here = files
        .as_ref()
        .is_some_and(|files| files.has_download(track));
    if is_here {
        Some(Playability::Playable)
    } else {
        play
    }
}

fn speed_within_limits(speed: f32) -> f32 {
    if speed.is_nan() {
        1.0
    } else {
        speed.clamp(MIN_SPEED, MAX_SPEED)
    }
}

/// The part of a track that is there, going by the average bitrate.
fn buffered(sound: &Sound, at: Duration, length: Duration) -> Range<Duration> {
    let Kind::Download(download) = &sound.kind else {
        return Duration::ZERO..length;
    };
    if length.is_zero() || sound.size == 0 {
        return at..at;
    }
    let size = sound.size as f64;
    let byte = at.div_duration_f64(length).min(1.0) * size;
    let there = download.buffered(byte as u64);
    if there.is_empty() {
        return at..at;
    }
    let time = |byte: u64| length.mul_f64(byte as f64 / size);
    time(there.start)..time(there.end)
}
