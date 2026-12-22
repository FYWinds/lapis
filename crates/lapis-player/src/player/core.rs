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
    report::{Hearing, Window},
    roam::Disliked,
};
use super::{Fade, Heard, Paused, Position, Setback, Settings, Shared, Snapshot, Timer};
use crate::{
    Listener, LocalFiles,
    cache::length,
    clock::Clock,
    download::{Download, Loader, storage},
    fetch::{Bad, Fetcher, Kind, Question, Sound},
    queue::{Adding, Candidate, Queue, Refused, Source, Step},
};

/// What all songs are brought to, in LUFS.
const LOUDNESS: f32 = -14.0;
/// How long a failure is shown before the next track starts.
const SHOW_FAILURE: Duration = Duration::from_secs(1);
/// How often it is considered to load what comes next.
const TICK: Duration = Duration::from_secs(2);
/// Loading the next track must not take the network from the current one, so
/// this much of that has to be there first.
const COMFORT: Duration = Duration::from_secs(12);
/// Nor is it worth it before somebody has listened for this part of a track.
const SETTLED: f64 = 0.05;
/// The old quality goes over into the new one.
const SWITCH: Crossfade = Crossfade {
    duration: Duration::from_millis(200),
    curve: Curve::EqualPower,
};

#[cfg(test)]
mod inspect;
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

    /// The current track, unless it still has to be asked for.
    load: Option<Load>,
    /// What plays after it, once it makes sense to load it.
    next: Option<Load>,
    /// The current track in another quality.
    switch: Option<Load>,
    /// The current track, when it cannot go on for a reason that may pass.
    held: Option<Load>,
    /// Where the current track starts, and later where it was last seen.
    from: Duration,
    paused: bool,
    failed: Option<Error>,
    jobs: HashMap<Errand, Job>,
    /// The current or the next track did not play from this file. Is seen to
    /// with the next load.
    bad: Option<Bad>,

    timer: Option<Timer>,

    /// The last song to roam is over, or was left, and no other is there yet.
    out_of_songs: bool,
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

/// A track on its way to the engine. Dropping it ends the loading.
struct Load {
    number: u64,
    track: Track,
    /// The one that was asked for, and for whom.
    quality: Quality,
    by: Option<Listener>,
    sound: Option<Sound>,
    /// What the engine knows it by.
    id: Option<TrackId>,
    /// How it takes over from the track before.
    fade: Option<Crossfade>,
    started: bool,
    /// The engine goes over to it without being told.
    by_itself: bool,
    /// It failed before its turn. That is told when it comes.
    broken: bool,
    length: Option<Duration>,
    /// Where the engine was told to start it, for one that comes next.
    from: Duration,
    _opening: Option<Task<()>>,
    _transfer: Option<Task<()>>,
}

impl Load {
    fn new(number: u64, track: Track, quality: Quality, by: Option<Listener>) -> Self {
        Self {
            number,
            track,
            quality,
            by,
            sound: None,
            id: None,
            fade: None,
            started: false,
            by_itself: false,
            broken: false,
            length: None,
            from: Duration::ZERO,
            _opening: None,
            _transfer: None,
        }
    }

    fn allow(&self, limit: u64, purpose: Purpose) {
        if let Some(Sound {
            kind: Kind::Download(download),
            ..
        }) = &self.sound
        {
            download.allow(limit, purpose);
        }
    }

    fn is_complete(&self) -> bool {
        self.sound.as_ref().is_some_and(Sound::is_complete)
    }

    fn revive(&self) {
        if let Some(Sound {
            kind: Kind::Download(download),
            ..
        }) = &self.sound
        {
            download.revive();
        }
    }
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
            load: None,
            next: None,
            switch: None,
            held: None,
            from: at,
            paused: true,
            failed: None,
            jobs: HashMap::new(),
            bad: None,
            timer: None,
            out_of_songs: false,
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
        self.load = None;
        self.next = None;
        self.switch = None;
        self.held = None;
        self.out_of_songs = false;
        self.jobs.remove(&Errand::Skip);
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
        let sounds = self.engine_state == State::Playing;
        let state = if self.track().is_none() {
            PlayState::Empty
        } else if let Some(error) = &self.failed {
            PlayState::Failed(error.clone())
        } else if self.paused {
            PlayState::Paused
        } else if self.engine_state == State::NoOutput {
            PlayState::Failed(Error::new(ErrorKind::NoOutput, "no device to play on"))
        } else if sounds && self.load.as_ref().is_some_and(|load| load.started) {
            PlayState::Playing
        } else {
            PlayState::Loading
        };
        let sound = self.load.as_ref().and_then(|load| load.sound.as_ref());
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
        let sound = self.load.as_ref().and_then(|load| load.sound.as_ref());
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
        let id = self.load.as_ref().and_then(|load| load.id);
        self.engine
            .position()
            .filter(|position| Some(position.track) == id)
            .map_or(self.from, |position| position.at)
    }

    fn length(&self) -> Option<Duration> {
        match &self.load {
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
        self.obey(step, true);
        Ok(())
    }

    pub fn step(&mut self, step: impl FnOnce(&mut Queue) -> Step) {
        let step = step(self.queue());
        self.obey(step, true);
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
        self.obey(step, true);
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
        self.failed = None;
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
        let waits = self.load.as_ref().is_some_and(|load| load.sound.is_none());
        if waits || self.switch.is_some() {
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
        if self.out_of_songs {
            // Unless they are still on their way.
            if self.failed.take().is_some() {
                let step = self.queue().finished();
                self.obey(step, false);
            }
            return;
        }
        if self.failed.is_some() {
            return self.start(track, self.from, false);
        }
        match &self.load {
            Some(load) if load.id.is_some() => self.engine.resume(),
            // It plays as soon as it is there.
            Some(_) => {}
            None => self.start(track, self.from, false),
        }
    }

    pub fn seek(&mut self, to: Duration) {
        self.from = to;
        if self.load.as_ref().is_some_and(|load| load.id.is_some()) {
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
        self.switch = None;
        if self
            .load
            .as_ref()
            .is_some_and(|load| load.quality != quality)
        {
            self.reopen();
        }
        self.plan();
    }

    /// Asks for the current track once more. What there is of it goes on until
    /// the answer is there.
    fn reopen(&mut self) {
        let Some(load) = &self.load else {
            return;
        };
        let (track, goes_on, fade) = (load.track, load.sound.is_some(), load.fade);
        let mut new = self.open(track);
        new.fade = fade;
        let new = Some(new);
        if goes_on {
            self.switch = new;
        } else {
            self.load = new;
        }
    }

    // The current track.

    fn obey(&mut self, step: Step, by_hand: bool) {
        if let Step::Restock(_) = step {
            self.ask_for_songs();
        }
        let track = match step {
            Step::Play(track) | Step::Restock(Some(track)) => track,
            Step::Restock(None) if self.queue.roam().is_exhausted() => {
                // The song that was to be left goes on until there is another.
                if by_hand && !self.paused && self.engine_state == State::Playing {
                    return;
                }
                return self.wait_for_songs(by_hand);
            }
            Step::Restock(None) | Step::Stay => return,
            Step::Stop(_) => {
                self.close();
                self.from = Duration::ZERO;
                self.paused = true;
                return;
            }
        };
        if by_hand {
            self.end(PlayEnd::Skipped);
        } else if self.follow(track) {
            return;
        }
        self.start(track, self.start_of(track), by_hand);
    }

    /// Where a track starts when it is not told.
    fn start_of(&self, track: Track) -> Duration {
        self.starts.get(&track).copied().unwrap_or_default()
    }

    /// Plays a track in place of whatever there is now.
    fn start(&mut self, track: Track, from: Duration, by_hand: bool) {
        let fades = by_hand && self.settings.fade.on_skip;
        let audible = !self.paused && self.engine_state == State::Playing;
        let fade = (fades && audible).then(|| self.crossfade());
        self.jobs.remove(&Errand::Skip);
        self.switch = None;
        self.failed = None;
        self.out_of_songs = false;
        self.from = from;
        if by_hand {
            self.paused = false;
        }

        let (quality, by) = (self.settings.quality, self.listener);
        let fits = |load: &Load| {
            (load.track, load.quality, load.by) == (track, quality, by) && !load.broken
        };
        let again = self
            .load
            .take()
            .filter(|old| fits(old) && old.is_complete());
        // What was loaded before the network was gone need not be loaded again.
        let held = self.held.take().filter(fits).inspect(Load::revive);
        let ahead = self.next.take().filter(fits);
        let mut load = match ahead.or(again).or(held) {
            Some(load) => load,
            None => self.open(track),
        };
        load.id = None;
        load.started = false;
        load.by_itself = false;
        load.fade = fade;
        let ready = load.sound.is_some();
        self.load = Some(load);
        if ready {
            self.hand_over();
        } else if fade.is_some() {
            // The old one goes on until this one is there, but not further.
            self.engine.set_next(None);
        } else {
            self.engine.stop();
        }
    }

    /// Asks for the sound of a track.
    fn open(&mut self, track: Track) -> Load {
        let number = self.number();
        let (quality, by) = (self.settings.quality, self.listener);
        let scene = self.queue.scene(track);
        let duration = self.detail(track).map(|detail| detail.duration);
        let bad = self.bad.take();
        let fetcher = self.fetcher.clone();
        let request = MediaRequest {
            track,
            quality,
            scene,
        };
        let question = Question { request, by };
        let work = async move { fetcher.open(question, duration, bad).await };
        let mut load = Load::new(number, track, quality, by);
        load._opening = Some(self.spawn(work, move |core, result| core.opened(number, result)));
        load
    }

    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        let loads = [&mut self.load, &mut self.next, &mut self.switch];
        loads.into_iter().flatten()
    }

    fn opened(&mut self, number: u64, result: Result<(Sound, Option<Loader>)>) {
        let is = |load: &Option<Load>| load.as_ref().is_some_and(|load| load.number == number);
        let (is_current, is_switch) = (is(&self.load), is(&self.switch));
        if !is_current && !is_switch && !is(&self.next) {
            return;
        }
        let result = result.map(|(sound, loader)| {
            let transfer = loader.map(|loader| self.load_file(number, loader));
            (sound, transfer)
        });
        let Some(load) = self.loads().find(|load| load.number == number) else {
            return;
        };
        match result {
            Ok((sound, transfer)) => {
                load.sound = Some(sound);
                load._transfer = transfer;
                if is_current {
                    self.hand_over();
                } else if is_switch {
                    self.switch_over();
                } else {
                    self.plan();
                }
            }
            Err(error) if is_current => self.fail(error),
            // The old quality is better than none.
            Err(_) if is_switch => self.switch = None,
            Err(_) => load.broken = true,
        }
    }

    fn load_file(&self, number: u64, loader: Loader) -> Task<()> {
        let download = loader.download.clone();
        let question = loader.question;
        // An error reaches the engine through the source, when there is nothing
        // left to play.
        self.spawn(loader.run(), move |core, media| {
            core.loaded(number, download, media, question);
        })
    }

    fn loaded(&mut self, number: u64, download: Arc<Download>, media: Media, question: Question) {
        let fetcher = self.fetcher.clone();
        // Not lost when the next track starts at this moment.
        let keep = async move { fetcher.keep(download, media, question).await };
        self.executor.spawn(keep).detach();
        if self.load.as_ref().is_some_and(|load| load.number == number) {
            self.plan();
        }
    }

    /// Gives the current track to the engine.
    fn hand_over(&mut self) {
        let id = self.number();
        let (from, paused, speed) = (self.from, self.paused, self.speed());
        let Some(load) = &mut self.load else {
            return;
        };
        let fade = load.fade.take();
        load.id = Some(id);
        load.allow(u64::MAX, Purpose::Play);
        let Some(sound) = &load.sound else {
            return;
        };
        self.engine.set_speed(speed);
        self.engine.play(engine_track(id, sound, from), fade);
        if paused {
            self.engine.pause();
        }
        if let Some(next) = &mut self.next {
            // The engine has forgotten it.
            next.id = None;
        }
    }

    /// Goes on in the other quality, now that it is there.
    fn switch_over(&mut self) {
        let Some(mut new) = self.switch.take() else {
            return;
        };
        let file = |load: &Load| Some((load.sound.as_ref()?.stream, load.sound.as_ref()?.size));
        if let Some(old) = &mut self.load
            && file(old) == file(&new)
        {
            // There is no other one.
            old.quality = new.quality;
            old.by = new.by;
            // Which quality is asked for makes no difference to a file that is
            // on this machine.
            let is_file = |sound: &Sound| matches!(sound.kind, Kind::File(_));
            if !old.sound.as_ref().is_some_and(is_file)
                && let Some(hearing) = &mut self.hearing
            {
                hearing.changed = true;
            }
            return self.plan();
        }
        let audible = !self.paused && self.engine_state == State::Playing;
        new.fade = audible.then_some(SWITCH);
        self.from = self.at();
        self.load = Some(new);
        self.hand_over();
    }

    fn finished(&mut self) {
        self.end(PlayEnd::Finished);
        if self.take_track_end() {
            self.paused = true;
        }
        let step = self.queue().finished();
        self.obey(step, false);
    }

    /// Goes along with the engine if that goes over to this track by itself.
    fn follow(&mut self, track: Track) -> bool {
        let ready = |next: &mut Load| next.track == track && next.id.is_some();
        let Some(mut next) = self.next.take_if(ready) else {
            return false;
        };
        next.by_itself = true;
        next.allow(u64::MAX, Purpose::Play);
        self.switch = None;
        self.from = next.from;
        self.load = Some(next);
        true
    }

    /// The current track does not play, or not any further.
    fn fail(&mut self, error: Error) {
        self.end(PlayEnd::Failed);
        self.engine.stop();
        self.switch = None;
        if let Some(next) = &mut self.next {
            next.id = None;
        }
        // With these the next track would fail as well, and the one after it.
        let holds = matches!(
            error.kind,
            ErrorKind::Offline | ErrorKind::SignedOut | ErrorKind::Verification
        );
        let load = self.load.take();
        self.held = load.filter(|load| holds && load.sound.is_some());
        self.failed = Some(error);
        if holds || self.paused || self.take_track_end() {
            return;
        }
        self.later(Errand::Skip, self.clock.sleep(SHOW_FAILURE), |core, ()| {
            core.leave_failed();
        });
    }

    fn leave_failed(&mut self) {
        // What is wrong stays to be seen.
        match self.queue().failed() {
            Step::Stop(_) => {}
            step => self.obey(step, false),
        }
    }

    // What the engine tells.

    pub fn heard_from_engine(&mut self, event: audio::Event) {
        match event {
            audio::Event::State(state) => self.engine_state = state,
            audio::Event::Opened { track, format } => {
                let mut loads = self.loads();
                if let Some(load) = loads.find(|load| load.id == Some(track)) {
                    load.length = format.duration;
                }
            }
            audio::Event::Started(track) => self.started(track),
            audio::Event::Finished(track) if self.is_current(track) => self.finished(),
            audio::Event::Failed { track, error, at } => self.broken(track, &error, at),
            audio::Event::Devices => self.devices = self.engine.devices().into(),
            audio::Event::Output(device) => self.output = device,
            audio::Event::DeviceLost => {
                self.from = self.at();
                self.paused = true;
            }
            audio::Event::OutputFailed(error) => log::warn!("{error}"),
            audio::Event::Finished(_) => {}
        }
    }

    fn is_current(&self, id: TrackId) -> bool {
        self.load.as_ref().is_some_and(|load| load.id == Some(id))
    }

    fn started(&mut self, id: TrackId) {
        let Some(load) = &mut self.load else {
            return;
        };
        if load.id == Some(id) {
            load.started = true;
            load.by_itself = false;
            self.hear();
            self.plan();
        } else if load.by_itself {
            // The engine went on before it heard that something else is next.
            load.by_itself = false;
            self.hand_over();
        }
    }

    /// `at` is where it was heard last.
    fn broken(&mut self, id: TrackId, error: &audio::Error, at: Duration) {
        // A file may have been damaged since it was put there. If the one in the
        // cache is of an unknown kind, another one of the service would be, too.
        let is_unknown = matches!(error, audio::Error::Unsupported(_));
        let bad = |load: &Load| match &load.sound.as_ref()?.kind {
            Kind::Cached(entry) if !is_unknown => Some(Bad::Cached(entry.clone())),
            Kind::File(_) if !matches!(load.track, Track::File(_)) => {
                Some(Bad::Downloaded(load.track))
            }
            _ => None,
        };
        if self.is_current(id) {
            self.from = at;
            self.bad = self.load.as_ref().and_then(bad);
            if self.bad.is_none() {
                return self.fail(translate(error));
            }
            self.end(PlayEnd::Failed);
            self.engine.stop();
            self.load = None;
            self.next = None;
            if let Some(track) = self.track() {
                self.start(track, self.from, false);
            }
        } else if let Some(next) = &mut self.next
            && next.id == Some(id)
        {
            next.id = None;
            next.broken = true;
            self.bad = bad(next);
            if self.bad.is_some() {
                self.next = None;
                self.plan();
            }
        }
    }

    // What comes next.

    /// Sees to it that the next track is loaded in time, and is the right one.
    fn plan(&mut self) {
        let (quality, by) = (self.settings.quality, self.listener);
        let following = self.queue.following();
        let outdated = |next: &mut Load| {
            Some(next.track) != following || (next.quality, next.by) != (quality, by)
        };
        if let Some(old) = self.next.take_if(outdated)
            && old.id.is_some()
        {
            self.engine.set_next(None);
        }
        if self.plays_alone()
            && let Some(next) = &mut self.next
            && next.id.take().is_some()
        {
            self.engine.set_next(None);
        }
        let Some(load) = self.load.as_ref().filter(|load| load.started) else {
            return;
        };
        let Some(track) = following else {
            return;
        };
        if self.next.is_none() {
            if track == load.track {
                // Two can read the same file, but only once it is complete.
                if !load.is_complete() || (load.quality, load.by) != (quality, by) {
                    return;
                }
                let sound = load.sound.clone();
                let number = self.number();
                let mut next = Load::new(number, track, quality, by);
                next.sound = sound;
                self.next = Some(next);
            } else if self.has_time() {
                self.next = Some(self.open(track));
            }
        }
        self.hand_next();
    }

    /// The engine must not go on to the next track by itself: it is time to
    /// stop then, or that plays at another speed.
    fn plays_alone(&self) -> bool {
        let next = self.next.as_ref();
        self.timer == Some(Timer::TrackEnd)
            || next.is_some_and(|next| self.speed_of(next.track) != self.speed())
    }

    /// Whether loading something else does not disturb the current track.
    fn has_time(&self) -> bool {
        if self.load.as_ref().is_some_and(Load::is_complete) {
            return true;
        }
        let position = self.position();
        self.progress(&position) >= SETTLED
            && position.buffered.end.saturating_sub(position.at) > COMFORT.mul_f32(self.speed())
    }

    fn progress(&self, position: &Position) -> f64 {
        let length = position.length.filter(|length| !length.is_zero());
        length.map_or(0.0, |length| position.at.div_duration_f64(length))
    }

    /// Tells the engine what comes next, once that is there, and lets as much
    /// of it load as is worth it.
    fn hand_next(&mut self) {
        let ahead = match self.progress(&self.position()) {
            ..0.3 => 10,
            ..0.5 => 20,
            ..0.8 => 60,
            _ => 600,
        };
        let Some(next) = &self.next else {
            return;
        };
        let plays = self.plays(next).filter(|plays| !plays.is_zero());
        let from = self.start_of(next.track);
        let fade = self.fade_into(next.track);
        let (id, alone) = (self.number(), self.plays_alone());
        let Some(next) = &mut self.next else {
            return;
        };
        let Some(sound) = next.sound.as_ref().filter(|_| !next.broken) else {
            return;
        };
        let part = plays.map_or(1.0, |plays| f64::from(ahead) / plays.as_secs_f64());
        next.allow((part * sound.size as f64) as u64, Purpose::Preload);
        if !alone && (next.id.is_none() || (next.fade, next.from) != (fade, from)) {
            next.id = Some(id);
            next.fade = fade;
            next.from = from;
            let track = engine_track(id, sound, from);
            self.engine.set_next(Some((track, fade)));
        }
    }

    fn crossfade(&self) -> Crossfade {
        Crossfade {
            duration: self.settings.fade.duration,
            curve: self.settings.fade.curve,
        }
    }

    /// How the current track goes over into this one at its end.
    fn fade_into(&self, next: Track) -> Option<Crossfade> {
        let fade = &self.settings.fade;
        let current = self.track()?;
        let keep = current == next || fade.keep_albums && self.is_same_album(current, next);
        (fade.at_end && !keep).then(|| self.crossfade())
    }

    /// How long the file of a load plays, as well as that is known.
    fn plays(&self, load: &Load) -> Option<Duration> {
        let sound = load.sound.as_ref();
        let trial = sound.and_then(|sound| sound.stream.trial);
        load.length
            .or_else(|| trial.and_then(|trial| trial.end.checked_sub(trial.start)))
            .or_else(|| sound?.duration)
            .or_else(|| self.detail(load.track).map(|detail| detail.duration))
            .or_else(|| sound.and_then(|sound| length(sound.size, sound.stream.bitrate)))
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

fn engine_track(id: TrackId, sound: &Sound, from: Duration) -> audio::Track {
    audio::Track {
        id,
        source: sound.source.clone(),
        part: sound.part,
        from,
        loudness: sound.loudness,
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

/// Finds the reason that was given to the engine through a source.
fn translate(error: &audio::Error) -> Error {
    let audio::Error::Source(source) = error else {
        return Error::new(ErrorKind::Protocol, error.to_string());
    };
    let reason = source.get_ref().and_then(|error| error.downcast_ref());
    let reason: Option<&Error> = reason;
    reason
        .cloned()
        .unwrap_or_else(|| storage(source as &io::Error))
}
