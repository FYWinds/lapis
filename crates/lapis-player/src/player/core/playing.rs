//! Playback of the current track and preloading of the next one.

use super::{
    load::{Found, Load, Stage, Turn, Wish},
    *,
};
use crate::{
    cache::length,
    download::{Download, Loader, storage},
    fetch::{Bad, Order, Question},
};

/// How long a failure is shown before the next track starts.
const SHOW_FAILURE: Duration = Duration::from_secs(1);
/// The current track must have this much buffered before the next one is loaded,
/// so that preloading does not slow it down.
const COMFORT: Duration = Duration::from_secs(12);
/// Preloading also waits until this fraction of the current track has played.
const SETTLED: f64 = 0.05;
/// How much of the next track to preload while less than the given fraction of
/// the current one has played. Most skips happen early in a track.
const AHEAD: [(f64, Duration); 3] = [
    (0.3, Duration::from_secs(10)),
    (0.5, Duration::from_secs(20)),
    (0.8, Duration::from_secs(60)),
];
/// The amount to preload after that.
const MOST_AHEAD: Duration = Duration::from_secs(600);
/// The crossfade from the old quality to the new one.
const SWITCH: Crossfade = Crossfade {
    duration: Duration::from_millis(200),
    curve: Curve::EqualPower,
};

/// The state of the current track.
#[expect(clippy::large_enum_variant, reason = "only one instance exists")]
pub(super) enum Now {
    /// Not requested yet.
    Idle,
    Track {
        load: Load,
        /// The same track in another quality.
        switch: Option<Load>,
    },
    Failed {
        error: Error,
        /// The loaded part of the track, kept if the error may be temporary.
        held: Option<Load>,
    },
    /// The last roaming song has ended or was skipped, and there is no other yet.
    /// If `failed` is set, no request is pending either.
    OutOfSongs { failed: Option<Error> },
}

/// What caused a track change.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    User,
    /// The previous track ended or cannot be played.
    Itself,
}

impl Core {
    pub(super) fn load(&self) -> Option<&Load> {
        match &self.now {
            Now::Track { load, .. } => Some(load),
            _ => None,
        }
    }

    pub(super) fn sound(&self) -> Option<&Sound> {
        self.load()?.sound()
    }

    pub(super) fn is_out_of_songs(&self) -> bool {
        matches!(self.now, Now::OutOfSongs { .. })
    }

    pub(super) fn set_now(&mut self, now: Now) {
        self.now = now;
        self.jobs.remove(&Errand::Skip);
        self.recheck_chapter();
    }

    /// All loads the engine may know about.
    fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        let (load, switch) = match &mut self.now {
            Now::Track { load, switch } => (Some(load), switch.as_mut()),
            _ => (None, None),
        };
        [load, switch, self.next.as_mut()].into_iter().flatten()
    }

    fn wish(&self, track: Track) -> Wish {
        Wish {
            track,
            quality: self.settings.quality,
            by: self.listener,
        }
    }

    // The current track.

    pub(super) fn obey(&mut self, step: Step, by: By) {
        let track = match step {
            Step::Play(track) => track,
            Step::PlayAndRestock(track) => {
                self.ask_for_songs();
                track
            }
            Step::Restock => return self.ask_for_songs(),
            Step::RunDry => {
                self.ask_for_songs();
                // The song the user wants to skip plays until there is another.
                if by == By::Itself || !self.is_audible() {
                    self.wait_for_songs(by);
                }
                return;
            }
            Step::Stay => return,
            Step::Stop => {
                self.close();
                self.from = Duration::ZERO;
                self.paused = true;
                self.stay_paused();
                return;
            }
        };
        match by {
            By::User => self.reporter.ended(PlayEnd::Skipped),
            By::Itself if self.follow(track) => return,
            By::Itself => {}
        }
        self.start(track, self.start_of(track), by);
    }

    pub(super) fn is_audible(&self) -> bool {
        !self.paused && self.engine_state == State::Playing
    }

    /// The default start position of a track.
    fn start_of(&self, track: Track) -> Duration {
        self.starts.get(&track).copied().unwrap_or_default()
    }

    /// Plays a track, replacing the current one.
    pub(super) fn start(&mut self, track: Track, from: Duration, by: By) {
        let mut fade = None;
        if by == By::User {
            let fades = self.settings.fade.on_skip && self.is_audible();
            fade = fades.then(|| self.crossfade());
            self.start_afresh();
            self.unpause();
        }
        let wish = self.wish(track);
        let fits = |load: &Load| load.fits(wish);
        let old = match mem::replace(&mut self.now, Now::Idle) {
            Now::Track { load, .. } if load.is_complete() => Some(load).filter(fits),
            // Data loaded before the network failed can be reused.
            Now::Failed { held, .. } => {
                let held = held.filter(fits);
                if let Some(found) = held.as_ref().and_then(Load::found) {
                    found.revive();
                }
                held
            }
            _ => None,
        };
        let load = match self.next.take().filter(fits).or(old) {
            Some(load) => load,
            None => self.open(track, None),
        };
        self.put_on(load, from, fade);
    }

    fn put_on(&mut self, mut load: Load, from: Duration, fade: Option<Crossfade>) {
        load.take_back();
        load.fade = fade;
        self.from = from;
        let is_ready = load.sound().is_some();
        self.set_now(Now::Track { load, switch: None });
        if is_ready {
            self.hand_over();
        } else if fade.is_some() {
            // The old track plays until the new one is ready, but the engine must
            // not advance past it.
            self.engine.set_next(None);
        } else {
            self.engine.stop();
        }
    }

    /// Starts opening a track without making it the current one.
    fn open(&mut self, track: Track, bad: Option<Bad>) -> Load {
        let number = self.number();
        let wish = self.wish(track);
        let scene = self.queue.scene(track);
        let detail = self.knowledge.detail(track);
        let fetcher = self.fetcher.clone();
        let request = MediaRequest {
            track: self.knowledge.sound_of(track),
            quality: wish.quality,
            scene,
        };
        let by = wish.by;
        let order = Order {
            track,
            question: Question { request, by },
            worth: self.knowledge.worth(track, wish.quality),
            duration: detail.map(|detail| detail.duration),
        };
        let work = async move { fetcher.open(order, bad).await };
        let _asking = self.spawn(work, move |core, result| core.opened(number, result));
        Load::new(number, wish, Stage::Opening { _asking })
    }

    /// Requests the current track again. The old audio keeps playing until the
    /// new one is ready.
    pub(super) fn reopen(&mut self) {
        let Some(track) = self.load().map(|load| load.wish.track) else {
            return;
        };
        let mut new = self.open(track, None);
        if let Now::Track { load, switch } = &mut self.now {
            if load.sound().is_some() {
                *switch = Some(new);
            } else {
                new.fade = load.fade;
                *load = new;
            }
        }
    }

    fn opened(&mut self, number: u64, result: Result<(Sound, Option<Loader>)>) {
        let is = |load: Option<&Load>| load.is_some_and(|load| load.number == number);
        let is_current = is(self.load());
        let is_switch = matches!(&self.now, Now::Track { switch, .. } if is(switch.as_ref()));
        if !is_current && !is_switch && !is(self.next.as_ref()) {
            return;
        }
        let stage = match result {
            Ok((sound, loader)) => {
                let transfer = loader.map(|loader| self.load_file(number, loader));
                let measuring = self.await_loudness(&sound);
                let mut found = Found::new(sound, transfer);
                found.measuring = measuring;
                Stage::Ready(found)
            }
            Err(error) if is_current => return self.fail(error),
            Err(error) => {
                log::warn!("failed to preload a track: {error}");
                Stage::Broken
            }
        };
        if let Some(load) = self.loads().find(|load| load.number == number) {
            load.stage = stage;
        }
        if is_current {
            self.hand_over();
        } else if is_switch {
            self.switch_over();
        } else {
            self.plan();
        }
    }

    fn load_file(&self, number: u64, loader: Loader) -> Task<()> {
        let download = loader.download.clone();
        let question = loader.question;
        // The engine gets an error from the source once the loaded data has been
        // played.
        self.spawn(loader.run(), move |core, media| {
            core.loaded(number, download, media, question);
        })
    }

    fn loaded(&mut self, number: u64, download: Arc<Download>, media: Media, question: Question) {
        let fetcher = self.fetcher.clone();
        // Detached so that it completes even if the next track starts now.
        let keep = async move { fetcher.keep(download, media, question).await };
        self.executor.spawn(keep).detach();
        let is_it = |load: &&mut Load| load.number == number;
        let sound = self
            .loads()
            .find(is_it)
            .and_then(|load| load.sound().cloned());
        let measuring = sound.and_then(|sound| self.await_loudness(&sound));
        if let Some(found) = self.loads().find(is_it).and_then(Load::found_mut) {
            found.measuring = measuring;
        }
        if self.load().is_some_and(|load| load.number == number) {
            self.tell_better();
            self.plan();
        }
    }

    /// Waits for the measured loudness and applies it. `None` if nothing is being
    /// measured, or if the audio is not complete yet.
    fn await_loudness(&self, sound: &Sound) -> Option<Task<()>> {
        let measuring = match (&sound.measuring, &sound.kind) {
            (Some(measuring), _) => measuring.clone(),
            // The provider of the file has nothing more to offer.
            (None, Kind::File(_)) => return None,
            (None, _) if sound.loudness.is_some() || !sound.is_complete() => return None,
            (None, _) => {
                let files = self.fetcher.files.as_ref()?;
                files.measure(sound.source.clone())?
            }
        };
        let source = sound.source.clone();
        let known = async move { measuring.recv().await.ok() };
        Some(self.spawn(known, move |core, loudness| {
            if let Some(loudness) = loudness {
                core.measured(&source, loudness);
            }
        }))
    }

    fn measured(&mut self, source: &Arc<dyn ByteSource>, loudness: Loudness) {
        // A repeated track is loaded twice.
        let mut given = Vec::new();
        for found in self.loads().filter_map(Load::found_mut) {
            if Arc::ptr_eq(&found.sound.source, source) {
                found.sound.loudness = Some(loudness);
                let alone = found.given.as_ref().filter(|given| given.album.is_none());
                given.extend(alone.map(|given| given.id));
            }
        }
        for id in given {
            self.engine.set_loudness(id, Some(loudness));
        }
    }

    /// Queues the callback if the current track is fully loaded and better than
    /// its local file.
    fn tell_better(&mut self) {
        let Now::Track { load, .. } = &mut self.now else {
            return;
        };
        if !load.has_started() || !load.is_complete() {
            return;
        }
        let track = load.wish.track;
        if let Some(found) = load.found_mut()
            && let Some(file) = found.sound.over.take()
        {
            self.better.push(Better::new(track, file, &found.sound));
        }
    }

    /// Passes the current track to the engine.
    fn hand_over(&mut self) {
        let id = self.number();
        let speed = self.speed();
        let load = self.load().filter(|_| !self.queue.is_from_line());
        let album = load.and_then(|load| self.album_loudness(load.wish.track));
        let Now::Track { load, .. } = &mut self.now else {
            return;
        };
        let Stage::Ready(found) = &mut load.stage else {
            return;
        };
        found.give(id, album);
        found.allow(u64::MAX, Purpose::Play);
        let track = engine_track(id, found, self.from, false);
        self.engine.set_speed(speed);
        let fade = load.fade.take();
        if self.paused {
            self.engine.load(track);
        } else {
            self.engine.play(track, fade);
        }
        if let Some(next) = &mut self.next {
            // The engine also discards the next track.
            next.take_back();
        }
    }

    /// Continues in the other quality once it is ready.
    fn switch_over(&mut self) {
        let Now::Track { load: old, switch } = &mut self.now else {
            return;
        };
        // If the new quality failed to load, keep playing the old one.
        let Some(mut new) = switch.take().filter(|new| new.sound().is_some()) else {
            return;
        };
        let file = |load: &Load| load.sound().map(|sound| (sound.stream, sound.size));
        if file(old) == file(&new) {
            // The service returned the same file for both qualities.
            old.wish = new.wish;
            // The requested quality does not matter for a local file.
            let is_file = |sound: &Sound| matches!(sound.kind, Kind::File(_));
            if !old.sound().is_some_and(is_file) {
                self.reporter.outdate();
            }
            return self.plan();
        }
        new.fade = self.is_audible().then_some(SWITCH);
        self.from = self.at();
        self.set_now(Now::Track {
            load: new,
            switch: None,
        });
        self.hand_over();
    }

    fn finished(&mut self) {
        self.reporter.ended(PlayEnd::Finished);
        if self.take_track_end() {
            self.paused = true;
            self.stay_paused();
        }
        let step = self.queue().finished();
        self.obey(step, By::Itself);
    }

    /// Updates the state if the engine advances to this track without a command.
    fn follow(&mut self, track: Track) -> bool {
        let is_given = |next: &mut Load| next.wish.track == track && next.id().is_some();
        let Some(mut load) = self.next.take_if(is_given) else {
            return false;
        };
        if let Some(found) = load.found_mut() {
            found.allow(u64::MAX, Purpose::Play);
            if let Some(given) = &mut found.given {
                given.turn = Turn::ComesByItself;
            }
        }
        self.from = load.from;
        self.set_now(Now::Track { load, switch: None });
        true
    }

    /// Called when the current track cannot be played, or not any further.
    fn fail(&mut self, error: Error) {
        self.reporter.ended(PlayEnd::Failed);
        self.engine.stop();
        if let Some(next) = &mut self.next {
            next.take_back();
        }
        // With these errors, the following tracks would fail as well.
        let holds = matches!(
            error.kind,
            ErrorKind::Offline | ErrorKind::SignedOut | ErrorKind::Verification
        );
        self.note_loss(&error);
        let held = match mem::replace(&mut self.now, Now::Idle) {
            Now::Track { load, .. } if holds && load.sound().is_some() => Some(load),
            _ => None,
        };
        self.set_now(Now::Failed { error, held });
        if holds || self.paused || self.take_track_end() {
            return;
        }
        self.later(Errand::Skip, self.clock.sleep(SHOW_FAILURE), |core, ()| {
            // On `Step::Stop`, keep showing the error.
            match core.queue().failed() {
                Step::Stop => {}
                step => core.obey(step, By::Itself),
            }
        });
    }

    /// Call this with the error that stopped playback.
    pub(super) fn note_loss(&mut self, error: &Error) {
        self.cut_off = match error.kind {
            ErrorKind::Offline => self.cut_off.or_else(|| Some(self.clock.now())),
            _ => None,
        };
    }

    // Engine events.

    pub fn heard_from_engine(&mut self, event: audio::Event) {
        match event {
            audio::Event::State(state) => self.engine_state = state,
            audio::Event::Opened { track, format } => {
                let mut loads = self.loads();
                if let Some(load) = loads.find(|load| load.id() == Some(track))
                    && let Some(found) = load.found_mut()
                {
                    found.length = format.duration;
                }
            }
            audio::Event::Started(track) => self.started(track),
            audio::Event::Finished(track) if self.is_current(track) => self.finished(),
            audio::Event::Failed { track, error, at } => self.broken(track, &error, at),
            audio::Event::Devices => {
                self.devices = self.engine.devices().into();
                self.check_paused_device();
            }
            audio::Event::Output(device) => self.output = device,
            audio::Event::DeviceLost => {
                self.from = self.at();
                self.paused = true;
            }
            audio::Event::OutputFailed(error) => log::warn!("{error}"),
            audio::Event::Program(program) => {
                self.other = program.filter(|_| self.listens);
            }
            audio::Event::Finished(_) => {}
        }
    }

    fn is_current(&self, id: TrackId) -> bool {
        self.load().is_some_and(|load| load.id() == Some(id))
    }

    fn started(&mut self, id: TrackId) {
        let Now::Track { load, .. } = &mut self.now else {
            return;
        };
        let Some(given) = load.found_mut().and_then(|found| found.given.as_mut()) else {
            return;
        };
        if given.id == id {
            given.turn = Turn::Started;
            self.cut_off = None;
            self.tell_better();
            self.hear();
            self.plan();
        } else if given.turn == Turn::ComesByItself {
            // The engine advanced before it was told that the next track changed.
            self.hand_over();
        }
    }

    /// `at` is the last audible position.
    fn broken(&mut self, id: TrackId, error: &audio::Error, at: Duration) {
        // The file may have been damaged on disk. If a cached file has an unknown
        // format, downloading it again would not help.
        let is_unknown = matches!(error, audio::Error::Unsupported(_));
        let bad = |load: &Load| match &load.sound()?.kind {
            Kind::Cached(entry) if !is_unknown => Some(Bad::Cached(entry.clone())),
            Kind::File(_) if !matches!(load.wish.track, Track::File(_)) => Some(Bad::File),
            // The local file has a lower quality but does not need the network.
            Kind::Download(_) if load.sound()?.over.is_some() => Some(Bad::Online),
            _ => None,
        };
        let is_it = |load: &&Load| load.id() == Some(id);
        if let Some(load) = self.load().filter(is_it) {
            let (track, bad) = (load.wish.track, bad(load));
            self.from = at;
            if bad.is_none() {
                return self.fail(translate(error));
            }
            log::warn!("switching to another source for the current track: {error}");
            self.reporter.ended(PlayEnd::Failed);
            self.next = None;
            let load = self.open(track, bad);
            self.put_on(load, at, None);
        } else if let Some(next) = self.next.as_ref().filter(is_it) {
            let (track, bad) = (next.wish.track, bad(next));
            log::warn!("the next track cannot be played: {error}");
            if bad.is_some() {
                self.next = Some(self.open(track, bad));
            } else if let Some(next) = &mut self.next {
                next.stage = Stage::Broken;
            }
        }
    }

    // The next track.

    /// Makes sure that the right next track is loaded in time.
    pub(super) fn plan(&mut self) {
        self.arrange();
        let wish = self.queue.following().map(|track| self.wish(track));
        if let Some(mut old) = self.next.take_if(|next| Some(next.wish) != wish)
            && old.take_back()
        {
            self.engine.set_next(None);
        }
        if self.plays_alone()
            && let Some(next) = &mut self.next
            && next.take_back()
        {
            self.engine.set_next(None);
        }
        let Some(load) = self.load().filter(|load| load.has_started()) else {
            return;
        };
        let Some(wish) = wish else {
            return;
        };
        if self.next.is_none() {
            if wish.track == load.wish.track {
                // Two loads can share a file, but only once it is complete.
                let can_share = load.fits(wish) && load.is_complete();
                let Some(sound) = load.sound().filter(|_| can_share).cloned() else {
                    return;
                };
                let stage = Stage::Ready(Found::new(sound, None));
                self.next = Some(Load::new(self.number(), wish, stage));
            } else if self.has_time() {
                self.next = Some(self.open(wish.track, None));
            }
        }
        self.hand_next();
    }

    /// Whether the engine must not advance to the next track on its own, because
    /// the timer stops playback first or the next track has a different speed.
    fn plays_alone(&self) -> bool {
        let next = self.next.as_ref();
        self.stops_at_end()
            || next.is_some_and(|next| self.speed_of(next.wish.track) != self.speed())
    }

    /// Whether loading another track would not disturb the current one.
    fn has_time(&self) -> bool {
        if self.load().is_some_and(Load::is_complete) {
            return true;
        }
        let position = self.position();
        progress(&position) >= SETTLED
            && position.buffered.end.saturating_sub(position.at) > COMFORT.mul_f32(self.speed())
    }

    /// Passes the next track to the engine once it is ready, and sets how much of
    /// it to preload.
    fn hand_next(&mut self) {
        let Some(next) = &self.next else {
            return;
        };
        let track = next.wish.track;
        let progress = progress(&self.position());
        let ahead = AHEAD.iter().find(|(until, _)| progress < *until);
        let ahead = ahead.map_or(MOST_AHEAD, |(_, ahead)| *ahead);
        let plays = self.plays(next).filter(|plays| !plays.is_zero());
        let part = plays.map_or(1.0, |plays| ahead.div_duration_f64(plays));
        let from = self.start_of(track);
        let fade = self.fade_into(track);
        let joins = self.joins(track);
        let is_from_line = self.queue.line().next().is_some();
        let album = (!is_from_line).then(|| self.album_loudness(track));
        let album = album.flatten();
        let (id, alone) = (self.number(), self.plays_alone());
        let Some(next) = &mut self.next else {
            return;
        };
        let Stage::Ready(found) = &mut next.stage else {
            return;
        };
        found.allow((part * found.sound.size as f64) as u64, Purpose::Preload);
        if alone {
            return;
        }
        let how = (fade, from, joins);
        match &mut found.given {
            Some(given) if (next.fade, next.from, next.joins) == how => {
                // The album loudness changes if a track was measured or the order
                // changed. Audio that is already playing is left unchanged.
                if given.album != album {
                    given.album = album;
                    let id = given.id;
                    self.engine.set_loudness(id, Some(found.loudness()));
                }
            }
            _ => {
                found.give(id, album);
                (next.fade, next.from, next.joins) = how;
                let track = engine_track(id, found, from, joins);
                self.engine.set_next(Some((track, fade)));
            }
        }
    }

    /// Whether the next track continues the music of the current one, because both
    /// belong to an album that is played in order.
    fn joins(&self, next: Track) -> bool {
        let is_other = |current: &Track| *current != next;
        let current = self.track().filter(is_other);
        !self.queue.in_order().is_empty()
            && current.and_then(|current| self.compare_albums(current, next)) == Some(true)
    }

    fn crossfade(&self) -> Crossfade {
        Crossfade {
            duration: self.settings.fade.duration,
            curve: self.settings.fade.curve,
        }
    }

    /// The crossfade from the current track to the next one at its end.
    fn fade_into(&self, next: Track) -> Option<Crossfade> {
        let fade = &self.settings.fade;
        let current = self.track()?;
        let keep = current == next || fade.keep_albums && self.is_same_album(current, next);
        (fade.at_end && !keep).then(|| self.crossfade())
    }

    /// The best available estimate of how long the file of a load plays.
    pub(super) fn plays(&self, load: &Load) -> Option<Duration> {
        let sound = load.sound();
        let trial = sound.and_then(|sound| sound.stream.trial);
        load.found()
            .and_then(|found| found.length)
            .or_else(|| trial.and_then(|trial| trial.end.checked_sub(trial.start)))
            .or_else(|| sound?.duration)
            .or_else(|| {
                self.knowledge
                    .detail(load.wish.track)
                    .map(|detail| detail.duration)
            })
            .or_else(|| sound.and_then(|sound| length(sound.size, sound.stream.bitrate)))
    }
}

fn progress(position: &Position) -> f64 {
    let length = position.length.filter(|length| !length.is_zero());
    length.map_or(0.0, |length| position.at.div_duration_f64(length))
}

fn engine_track(id: TrackId, found: &Found, from: Duration, joins: bool) -> audio::Track {
    audio::Track {
        id,
        source: found.sound.source.clone(),
        part: found.sound.part,
        from,
        loudness: Some(found.loudness()),
        joins,
    }
}

/// Extracts the original error that reached the engine through a source.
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
