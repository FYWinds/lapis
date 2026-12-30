//! The implementation of the player. All methods run under one lock and return
//! immediately; anything that has to wait runs as a task that comes back with its
//! result.
//!
//! A task can finish just after its result is no longer needed, and an engine
//! event can refer to a track that has been replaced in the meantime. Both
//! therefore carry a number, and are ignored if nothing with that number exists
//! any more.

use std::{
    collections::HashMap,
    io, mem,
    ops::Range,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use async_executor::{Executor, Task};
use lapis_audio::{
    self as audio, ByteSource, Crossfade, Curve, Device, DeviceId, Engine, Equalizer, Loudness,
    MAX_SPEED, MIN_SPEED, Program, State, TrackId,
};
use lapis_disk::Signal;
use lapis_model::{
    AlbumRef, Error, ErrorKind, Media, MediaRequest, Origin, PlayEnd, PlayReport, PlayState,
    Playability, PlaylistId, Purpose, Quality, Result, Song, SongId, Track,
};

pub(super) use self::report::Reporter;
use self::{
    dimmer::Dimmer,
    knowledge::Knowledge,
    load::Load,
    other_sound::Way,
    playing::{By, Now},
    preview::Preview,
    roam::Disliked,
    timer::Chapters,
};
use super::{
    Fade, Heard, OtherSound, Paused, Position, Replaced, ReplacedBy, Setback, Settings, Shared,
    Snapshot, Timer,
};
use crate::{
    Listener, LocalFiles,
    clock::Clock,
    fetch::{Better, Fetcher, Kind, Sound},
    queue::{
        Adding, Candidate, Picking, Queue, Refused, Removed, Section, Shuffling, Source, Step,
    },
};

/// The target of loudness normalization, in LUFS.
const LOUDNESS: f32 = -16.0;
/// When an album is played in order, its loudest song is played this many LU
/// above the target. The other songs keep their relative loudness.
const LOUDEST: f32 = 2.0;
/// How often to check whether the next track should be loaded.
const TICK: Duration = Duration::from_secs(2);
/// Playback only resumes by itself if the network is back within this time. After
/// that, the user may not expect any sound.
const RESUME_WITHIN: Duration = Duration::from_secs(10 * 60);
/// How long a pause for another program can last before the music no longer
/// resumes by itself, for the same reason.
pub(super) const MAKE_WAY_FOR: Duration = Duration::from_secs(2 * 60 * 60);
/// A list that was played for less than this was only tried out.
const TRIED: Duration = Duration::from_secs(60);

mod dimmer;
#[cfg(test)]
mod inspect;
mod knowledge;
mod load;
mod other_sound;
mod playing;
mod preview;
mod report;
mod roam;
mod timer;

pub(super) struct Core {
    me: Weak<Shared>,
    executor: Arc<Executor<'static>>,
    clock: Arc<dyn Clock>,
    fetcher: Arc<Fetcher>,
    /// For previews. It has its own recent answers, so that those of the queue
    /// are not displaced.
    sampler: Arc<Fetcher>,
    engine: Engine,
    engine_state: State,
    devices: Arc<[Device]>,
    output: Option<Device>,

    queue: Arc<Queue>,
    settings: Settings,
    listener: Option<Listener>,
    knowledge: Knowledge,
    /// The start positions of tracks that do not start at the beginning.
    starts: HashMap<Track, Duration>,

    now: Now,
    /// The track after the current one. Loading starts only when it is likely to
    /// be played.
    next: Option<Load>,
    /// The start position of the current track, later its last known position.
    from: Duration,
    paused: bool,
    /// When playback stopped because the network was lost. Automatic retries keep
    /// it. Cleared when there is sound again, or when the user takes over.
    cut_off: Option<Instant>,
    jobs: HashMap<Errand, Job>,

    preview: Option<Preview>,
    /// The track of a preview that is likely to follow.
    prepared: Option<Load>,
    /// The queue continues after a preview, and watchers have to be notified.
    has_waited: bool,

    timer: Option<Timer>,
    /// Whether the time was up, and only the rest of the track or chapter plays.
    is_time_up: bool,
    /// Of the episode that was played last, if they are known.
    chapters: Option<Chapters>,

    /// Whether the engine listens to other programs.
    listens: bool,
    /// The program that has been playing sound for a while.
    other: Option<Program>,
    /// What is done to the music for it at the moment.
    way: Option<Way>,
    dimmer: Dimmer,

    /// The seed songs of the pending request for more roaming songs.
    asked_like: Vec<SongId>,
    /// Details of songs the service recommended, as opposed to songs from a list.
    picked: HashMap<SongId, Song>,
    setback: Option<Setback>,
    /// Dislikes that can be undone, with the tasks that report them.
    disliked: Vec<Disliked>,

    pub reporter: Reporter,
    /// Not yet passed to the callbacks.
    better: Vec<Better>,
    replaced: Vec<Replaced>,
    /// Set after the user has cleared the list, until they add something else to
    /// the queue. If another list starts first, the tracks are kept with the old
    /// one.
    cleared: Option<Removed>,
    /// Increases with every change of the account. See [`Removed::session`].
    session: u64,

    last_number: u64,
    /// The last snapshot that watchers were notified about.
    told: Option<Snapshot>,
}

/// Background jobs. Only one of each kind runs at a time.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Errand {
    /// Checks periodically whether something should be loaded.
    Tick,
    /// Skips to the next track after a failure.
    Skip,
    /// Pauses when the timer expires, or at the end of the chapter.
    Alarm,
    /// Stops waiting for another program to be quiet.
    GiveUp,
    /// Changes the volume gradually.
    Dim,
    /// Requests more songs for roaming.
    Songs,
    /// Requests the songs for heartbeat mode.
    Heartbeat,
}

struct Job {
    number: u64,
    _task: Task<()>,
}

impl Core {
    #[expect(clippy::too_many_arguments, reason = "only called in one place")]
    pub fn new(
        me: Weak<Shared>,
        executor: Arc<Executor<'static>>,
        clock: Arc<dyn Clock>,
        fetcher: Fetcher,
        engine: Engine,
        listener: Option<Listener>,
        Paused { mut queue, at }: Paused,
        mut settings: Settings,
        reporter: Reporter,
    ) -> Self {
        settings.podcast_speed = speed_within_limits(settings.podcast_speed);
        engine.set_volume(settings.volume);
        engine.set_equalizer(settings.equalizer);
        engine.set_normalization(settings.normalize.then_some(LOUDNESS));
        engine.select_device(settings.device.clone());
        if settings.other_sound != OtherSound::Ignore {
            engine.set_own_ducking(true);
        }
        engine.ignore_programs(settings.ignored_programs.clone());
        Arc::make_mut(&mut queue).expire_roam(clock.wall());
        let knowledge = Knowledge::new(fetcher.files.clone());
        let dimmer = Dimmer::new(clock.now());
        let sampler = Fetcher {
            recent: Arc::default(),
            ..fetcher.clone()
        };
        Self {
            me,
            executor,
            clock,
            fetcher: Arc::new(fetcher),
            sampler: Arc::new(sampler),
            devices: engine.devices().into(),
            engine,
            engine_state: State::Stopped,
            output: None,
            queue,
            settings,
            listener,
            knowledge,
            starts: HashMap::new(),
            now: Now::Idle,
            next: None,
            from: at,
            paused: true,
            cut_off: None,
            jobs: HashMap::new(),
            preview: None,
            prepared: None,
            has_waited: false,
            timer: None,
            is_time_up: false,
            chapters: None,
            listens: false,
            other: None,
            way: None,
            dimmer,
            asked_like: Vec::new(),
            picked: HashMap::new(),
            setback: None,
            disliked: Vec::new(),
            reporter,
            better: Vec::new(),
            replaced: Vec::new(),
            cleared: None,
            session: 0,
            last_number: 0,
            told: None,
        }
    }

    /// Stops playback and accepts no further reports. The end of the current
    /// track is not reported, because the service does not expect that on exit.
    pub fn quit(&mut self) {
        self.replace_preview();
        self.reporter.close();
        self.from = self.at();
        self.close();
    }

    /// Stops playback and drops everything that belongs to it.
    pub fn close(&mut self) {
        self.engine.stop();
        self.next = None;
        self.set_now(Now::Idle);
        self.jobs.remove(&Errand::Tick);
    }

    /// Must be called after every change. Returns true if watchers need to be
    /// notified.
    pub fn settle(&mut self) -> bool {
        self.arrange();
        self.mind_other_sound();
        let is_playing = self.engine_state == State::Playing && !self.paused;
        let sounds = is_playing && !self.is_held();
        self.reporter.follow(sounds, self.queue.mode());
        if self.reporter.since_start >= TRIED && !self.queue.is_heard() {
            self.queue().set_heard();
        }
        // Watchers compare queues by pointer, and redraw and save the whole queue
        // when it changes. Keep the old one if the content is the same.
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
        self.await_chapter_end(snapshot.state == PlayState::Playing);
        self.fade();
        if snapshot.state == PlayState::Playing && self.reporter.is_outdated() {
            self.hear();
        }
        let has_waited = mem::take(&mut self.has_waited);
        let changed = has_waited || self.told.as_ref() != Some(&snapshot);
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
                    PlayState::Failed(Error::new(ErrorKind::NoOutput, "no audio output device"))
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
            makes_way_for: self.other.clone().filter(|_| self.way.is_some()),
        }
    }

    /// See [`Engine::settled`].
    #[cfg(any(test, feature = "testing"))]
    pub fn engine_settled(&self) -> std::sync::mpsc::Receiver<()> {
        self.engine.settled()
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
            None => {
                let detail = self.knowledge.detail(self.track()?);
                detail.map(|detail| detail.duration)
            }
        }
    }

    fn track(&self) -> Option<Track> {
        self.queue.current().map(|entry| entry.track)
    }

    fn queue(&mut self) -> &mut Queue {
        Arc::make_mut(&mut self.queue)
    }

    fn number(&mut self) -> u64 {
        self.last_number += 1;
        self.last_number
    }

    /// Runs `work` in the background and passes its result to `done`.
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

    /// Like [`spawn`](Self::spawn), but replaces the running job of the same
    /// kind. `done` runs only if the job is still the current one: a task that is
    /// already waiting for the lock continues even after it was dropped.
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
        if let Some(start) = start
            && self.settings.picking != Picking::Replace
            && self.queue.heartbeat().is_some()
        {
            let list = list.into_iter().collect();
            return self.pick(list, start, source);
        }
        self.start_list(list, start, source)
    }

    /// Plays a track of a list without leaving heartbeat mode.
    fn pick(&mut self, list: Vec<Candidate>, at: usize, source: Source) -> Result<(), Refused> {
        let picked = *list.get(at).ok_or(Refused::Empty)?;
        match (picked.track, self.settings.picking) {
            (Track::Song(_), Picking::Restart) => {
                self.start_list(list, Some(at), source)?;
                if let Some(seed) = self.queue().restart_heartbeat() {
                    self.ask_for_heartbeat(seed);
                }
                Ok(())
            }
            // Recommendations cannot be based on a file.
            (Track::Song(_) | Track::File(_), _) => self.cut_in(picked, source),
            (Track::Episode(_), _) => self.start_list(list, Some(at), source),
        }
    }

    pub fn cut_in(&mut self, candidate: Candidate, source: Source) -> Result<(), Refused> {
        let candidate = self.knowledge.judge(candidate);
        let step = self.queue().cut_in(candidate, source)?;
        self.obey(step, By::User);
        self.plan();
        Ok(())
    }

    fn start_list(
        &mut self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<(), Refused> {
        let knowledge = &self.knowledge;
        let list = list.into_iter();
        let list = list.map(|candidate| knowledge.judge(candidate));
        let origin = source.origin;
        let left = self.leaving(ReplacedBy::List, false);
        let step = Arc::make_mut(&mut self.queue).play(list, start, source)?;
        let step = self.arrange().map_or(step, Step::Play);
        self.reporter.list_started(origin, start.is_some());
        self.replaced(left);
        self.obey(step, By::User);
        Ok(())
    }

    /// Must be called after every change that can start a shuffle round, before
    /// its order is used. Returns the new current track if a list was started at
    /// a random one.
    pub(super) fn arrange(&mut self) -> Option<Track> {
        if !self.queue.is_drawn() {
            return None;
        }
        let queue = Arc::make_mut(&mut self.queue);
        match self.settings.shuffling {
            Shuffling::Varied => {
                let (knowledge, now) = (&self.knowledge, self.clock.wall());
                queue.arrange(|tracks| knowledge.about(tracks, now))
            }
            Shuffling::Random => {
                queue.keep_drawn();
                None
            }
        }
    }

    /// The current queue if it has to be kept once another one has replaced it.
    /// Otherwise `None`, unless `keeps` is set and it has more than one track.
    pub(super) fn leaving(&self, by: ReplacedBy, keeps: bool) -> Option<Replaced> {
        let mut left = self.left();
        let cleared = self.cleared.as_ref();
        if let Some(cleared) = cleared.filter(|cleared| self.queue.can_undo(cleared)) {
            Arc::make_mut(&mut left.queue).undo(cleared);
        } else if !self.queue.is_worth_keeping() && !(keeps && self.queue.has_several()) {
            return None;
        }
        Some(Replaced {
            left,
            by,
            user: self.listener.map(|listener| listener.user),
        })
    }

    /// Must be called after another queue has started. `left` is the old one.
    pub(super) fn replaced(&mut self, left: Option<Replaced>) {
        self.replaced.extend(left);
        self.cleared = None;
        self.reporter.since_start = Duration::ZERO;
    }

    fn left(&self) -> Paused {
        Paused {
            queue: self.queue.clone(),
            at: self.at(),
        }
    }

    pub fn restore(&mut self, Paused { queue, at }: Paused, keeps_current: bool) {
        let Some(track) = queue.current().map(|entry| entry.track) else {
            return;
        };
        let at = match track {
            Track::Episode(_) if self.track() == Some(track) => self.at(),
            _ => self.starts.get(&track).copied().unwrap_or(at),
        };
        let left = self.leaving(ReplacedBy::Restoring, keeps_current);
        self.queue().restore(Arc::unwrap_or_clone(queue));
        self.reporter.ended(PlayEnd::Replaced);
        self.replaced(left);
        if self.paused {
            self.cut_off = None;
            self.close();
            self.from = at;
        } else {
            self.start(track, at, By::User);
        }
        // Songs may have become playable or blocked since.
        self.files_changed();
    }

    pub fn step(&mut self, step: impl FnOnce(&mut Queue) -> Step) {
        let step = step(self.queue());
        self.obey(step, By::User);
        self.plan();
    }

    pub fn add(&mut self, tracks: impl IntoIterator<Item = Candidate>, source: Source) {
        let knowledge = &self.knowledge;
        let tracks = tracks.into_iter();
        let tracks = tracks.map(|track| knowledge.judge(track));
        let queue = Arc::make_mut(&mut self.queue);
        let edits = queue.edits();
        let step = match self.settings.adding {
            Adding::Next => queue.play_next(tracks, source),
            Adding::Line => queue.line_up(tracks, source),
        };
        if queue.edits() != edits {
            self.cleared = None;
        }
        self.obey(step, By::User);
        self.plan();
    }

    pub fn clear(&mut self, section: Section) -> Removed {
        self.cut_off = None;
        let before = self.queue.clone();
        self.edit(|queue| queue.clear(section));
        self.stay_paused();
        let removed = self.removed(before, section, true);
        if section == Section::List && !removed.is_empty() {
            self.cleared = Some(removed.clone());
        }
        removed
    }

    pub fn remove(&mut self, section: Section, tracks: impl IntoIterator<Item = Track>) -> Removed {
        let before = self.queue.clone();
        self.edit(|queue| queue.remove(section, tracks));
        self.removed(before, section, false)
    }

    fn removed(&self, before: Arc<Queue>, section: Section, is_clear: bool) -> Removed {
        Removed::new(before, self.queue.clone(), section, is_clear, self.session)
    }

    pub fn undo(&mut self, removed: &Removed) {
        if removed.session == self.session {
            self.queue().undo(removed);
            let queue = &self.queue;
            self.cleared.take_if(|cleared| !queue.can_undo(cleared));
            // The tracks may have become playable or blocked since.
            self.files_changed();
        }
    }

    pub fn can_undo(&self, removed: &Removed) -> bool {
        removed.session == self.session && self.queue.can_undo(removed)
    }

    pub fn edit(&mut self, edit: impl FnOnce(&mut Queue)) {
        edit(self.queue());
        self.plan();
    }

    pub fn learn<'a>(&mut self, songs: impl IntoIterator<Item = (Track, &'a Song)>) {
        let mut known = Vec::new();
        for (track, song) in songs {
            self.knowledge.learn(track, song);
            known.push(self.knowledge.judge(track.into()));
        }
        self.queue().update(known);
        self.plan();
    }

    pub fn take_better(&mut self) -> Vec<Better> {
        mem::take(&mut self.better)
    }

    pub fn take_replaced(&mut self) -> Vec<Replaced> {
        mem::take(&mut self.replaced)
    }

    pub fn files_changed(&mut self) {
        let knowledge = &self.knowledge;
        let queue = Arc::make_mut(&mut self.queue);
        // Blocked tracks without details can only have become playable.
        let blocked: Vec<_> = queue.blocked().collect();
        let blocked = blocked.into_iter();
        let blocked = blocked.map(|track| knowledge.judge(track.into()));
        queue.update(knowledge.judge_all().chain(blocked));
        self.plan();
    }

    pub fn set_start(&mut self, track: Track, start: Option<Duration>) {
        match start {
            Some(start) => self.starts.insert(track, start),
            None => self.starts.remove(&track),
        };
        self.plan();
    }

    pub fn switch_account(&mut self, listener: Option<Listener>, new: Paused) -> Paused {
        self.replace_preview();
        self.prepared = None;
        self.reporter.forget_account();
        self.reporter.stop();
        self.session += 1;
        self.replaced(None);
        let left = self.left();
        self.close();
        self.queue = new.queue;
        let now = self.clock.wall();
        self.queue().expire_roam(now);
        self.listener = listener;
        self.knowledge.forget();
        self.fetcher.recent.clear();
        self.sampler.recent.clear();
        self.from = new.at;
        self.paused = true;
        self.stay_paused();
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
            self.reporter.forget_account();
            self.cut_off = None;
        }
        if listener == self.listener {
            return;
        }
        self.listener = listener;
        // Pending responses were requested for the previous listener.
        if let Now::Track { load, switch } = &self.now
            && (load.sound().is_none() || switch.is_some())
        {
            self.reopen();
        }
        self.plan();
    }

    pub fn pause(&mut self) {
        self.stay_paused();
        self.replace_preview();
        self.from = self.at();
        self.paused = true;
        self.jobs.remove(&Errand::Skip);
        self.engine.pause();
    }

    pub fn resume(&mut self) {
        self.replace_preview();
        self.start_afresh();
        self.play_on(Engine::resume);
    }

    /// Must be called before the user starts the music. Neither another program
    /// nor the sleep timer keep it low.
    fn start_afresh(&mut self) {
        if self.paused {
            self.accept_other_sound();
            self.restart_fade();
        }
    }

    /// Resumes playback with this method of the engine if the track is loaded.
    fn play_on(&mut self, resume: fn(&Engine)) {
        let Some(track) = self.track() else {
            return;
        };
        if self.engine_state == State::NoOutput {
            // The engine only looks for a device again when playback starts.
            self.engine.pause();
        }
        self.unpause();
        match &mut self.now {
            Now::Track { load, .. } => {
                // If it is still loading, it starts playing when it is ready.
                if load.id().is_some() {
                    resume(&self.engine);
                }
            }
            Now::Idle | Now::Failed { .. } => self.start(track, self.from, By::Itself),
            Now::OutOfSongs { failed } => {
                // Unless a request is still pending.
                if failed.take().is_some() {
                    let step = self.queue().finished();
                    self.obey(step, By::Itself);
                }
            }
        }
    }

    pub fn reconnected(&mut self) {
        let Some(at) = self.cut_off.filter(|_| !self.paused) else {
            return;
        };
        if self.clock.now().saturating_duration_since(at) < RESUME_WITHIN {
            self.play_on(Engine::resume);
            self.cut_off = Some(at);
        }
    }

    pub fn seek(&mut self, to: Duration) {
        self.replace_preview();
        self.from = to;
        self.recheck_chapter();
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

    pub fn set_shuffling(&mut self, shuffling: Shuffling) {
        self.settings.shuffling = shuffling;
    }

    pub fn recall_heard(&mut self, heard: impl IntoIterator<Item = (Track, i64)>) {
        for (track, at) in heard {
            self.knowledge.hear(track, at);
        }
    }

    pub fn set_picking(&mut self, picking: Picking) {
        self.settings.picking = picking;
    }

    pub fn set_podcast_speed(&mut self, speed: f32) {
        self.settings.podcast_speed = speed_within_limits(speed);
        self.engine.set_speed(self.speed());
        self.recheck_chapter();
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
        self.compare_albums(one, other).unwrap_or_else(|| {
            // Without details, assume the same album if the list is an album and
            // both tracks come from it.
            let source = self.queue.source();
            let current = self.queue.current().and_then(|current| current.source);
            source.is_some_and(|source| matches!(source.origin, Origin::Album(_)))
                && current == source
                && self.queue.line().next().is_none()
        })
    }

    /// Whether two tracks are on the same album; `None` if details are missing.
    fn compare_albums(&self, one: Track, other: Track) -> Option<bool> {
        let one = &self.knowledge.detail(one)?.album;
        let other = &self.knowledge.detail(other)?.album;
        // Compare the names if the albums are not in the catalog.
        let is_same = one.id == other.id
            && (one.id.is_some() || one.name == other.name && !one.name.is_empty());
        Some(is_same)
    }

    /// The consecutive tracks of the list that belong to the same album as
    /// `track`. Empty if the list is not played in order.
    fn album_around(&self, track: Track) -> &[Track] {
        let list = self.queue.in_order();
        let Some(at) = list.iter().position(|other| *other == track) else {
            return &[];
        };
        let belongs = |other: &&Track| {
            self.queue.is_blocked(**other) || self.compare_albums(track, **other) == Some(true)
        };
        let before = list[..at].iter().rev().take_while(belongs).count();
        let after = list[at + 1..].iter().take_while(belongs).count();
        &list[at - before..=at + after]
    }

    /// The loudness to assume for a track of the list so that the songs of its
    /// album keep their relative loudness. `None` if no other song of the album
    /// is played around it, or if the loudness of one of them is unknown.
    fn album_loudness(&self, track: Track) -> Option<Loudness> {
        let songs = self.album_around(track).iter();
        let mut songs = songs.filter(|song| !self.queue.is_blocked(**song));
        let first = self.known_loudness(*songs.next()?)?;
        let second = self.known_loudness(*songs.next()?)?;
        let louder = |one: Loudness, other: Loudness| Loudness {
            integrated: one.integrated.max(other.integrated),
            peak: one.peak.zip(other.peak).map(|(one, other)| one.max(other)),
        };
        let loudest = songs.try_fold(louder(first, second), |loudest, song| {
            Some(louder(loudest, self.known_loudness(*song)?))
        })?;
        Some(Loudness {
            integrated: loudest.integrated - LOUDEST,
            ..loudest
        })
    }

    /// The loudness of a track that may not have been played yet, measured from
    /// its local file or else taken from the catalog.
    fn known_loudness(&self, track: Track) -> Option<Loudness> {
        let files = self.fetcher.files.as_ref();
        files.and_then(|files| files.loudness(track)).or_else(|| {
            let integrated = self.knowledge.detail(track)?.loudness?;
            let peak = None;
            Some(Loudness { integrated, peak })
        })
    }
}

fn speed_within_limits(speed: f32) -> f32 {
    if speed.is_nan() {
        1.0
    } else {
        speed.clamp(MIN_SPEED, MAX_SPEED)
    }
}

/// The buffered part of a track, estimated from the average bit rate.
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
