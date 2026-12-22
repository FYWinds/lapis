//! What plays now and what plays after it.
//!
//! [`Queue`] holds no sound and asks nobody for anything. Whoever plays tells
//! it what happened (a track ended, a button was pressed) and does the [`Step`]
//! it answers with. It holds two things to play from: a list, gone through in
//! one of the play modes, and [`Roam`], which the service feeds.
//!
//! What it says comes next is what will play: every choice, random ones too, is
//! made before the interface can ask for it.
//!
//! Times are milliseconds since the epoch.

mod lineup;
mod roam;
mod save;
#[cfg(test)]
mod tests;
mod track;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    mem,
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, Pick, PlayMode, Playability, Scene, SongId, Track};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use roam::Roam;
pub use track::{Candidate, Entry, Source};

use lineup::{Blocked, Lineup, Note, Order};
use roam::{Stopover, Waiting};

/// How far back "previous" remembers what was played.
const PAST: usize = 500;
/// Playing gives up after this many failures in a row, or after as many as
/// there are tracks.
const FAILURES: usize = 100;

/// What to do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Step {
    /// Play this from the start, even if it is what played before.
    Play(Track),
    /// Ask for more songs to roam and hand the answer to [`Queue::restock`],
    /// which says what to do then. The track, if there is one, plays from the
    /// start in the meantime. Without one, whatever plays goes on, unless the
    /// roaming [is exhausted](Roam::is_exhausted): then there is nothing to
    /// play.
    Restock(Option<Track>),
    /// Go on with whatever is going on.
    Stay,
    Stop(Stop),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// Nothing comes after the last track.
    End,
    /// Too many tracks in a row failed.
    Failures,
}

/// Why a list was not started. The queue is as it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// There is nothing in the list.
    Empty,
    /// The track asked for does not play, or none in the list does; then this
    /// is what is wrong with the first.
    Blocked(Block),
}

/// The liked song that recommendations are asked for by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seed {
    pub song: SongId,
    /// It was playing when the mode was turned on. Otherwise that song is not a
    /// liked one, and this is a random one that does not get played.
    pub was_playing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Heartbeat {
    Started,
    /// No usable recommendations. The queue is as it was, in
    /// [`PlayMode::LoopAll`].
    Failed,
    /// Nobody waits for this answer any more.
    Outdated,
}

/// A queue can be saved and loaded with serde; it goes on where it was, except
/// that questions still open when it was saved are forgotten. After loading,
/// call [`Queue::expire_roam`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Queue {
    /// The user's choice. It stays while something plays that has modes of its
    /// own or none.
    order: Order,
    lineup: Lineup,
    heart: Option<Heart>,
    /// The heartbeat mode is turned on and its songs are on their way.
    #[serde(skip)]
    asked: Option<Seed>,
    roam: Roam,
    /// Whether `roam` is what plays, and not `lineup`.
    roaming: bool,
    /// What was played from the lineup, the latest last. May hold tracks that
    /// have left it since.
    past: VecDeque<Track>,
    #[serde(with = "save::pairs")]
    blocked: Blocked,
    /// In a row.
    #[serde(skip)]
    failures: usize,
    #[serde(with = "save::rng")]
    rng: Rng,
}

/// The heartbeat mode. Its songs are a lineup of their own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Heart {
    seed: Seed,
    /// What comes back when the mode ends, at the track that played when it
    /// began.
    before: Lineup,
}

impl Serialize for Queue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        Self::serialize(self, serializer)
    }
}

impl<'de> Deserialize<'de> for Queue {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let mut queue = Self::deserialize(deserializer)?;
        queue.repair();
        Ok(queue)
    }
}

/// What there is to see.
impl Queue {
    /// An empty queue. The same seed makes the same random choices.
    pub fn new(seed: u64) -> Self {
        Self {
            order: Order::default(),
            lineup: Lineup::default(),
            heart: None,
            asked: None,
            roam: Roam::default(),
            roaming: false,
            past: VecDeque::new(),
            blocked: Blocked::new(),
            failures: 0,
            rng: Rng::with_seed(seed),
        }
    }

    pub fn current(&self) -> Option<Entry<'_>> {
        if self.roaming {
            return self.roam.current();
        }
        self.lineup.current().map(|track| self.lineup.entry(track))
    }

    /// What plays after the current track, in that order, if nobody
    /// interferes. The current track is not in it, although it may play again:
    /// when the list goes round, or over and over in [`PlayMode::LoopOne`],
    /// where this is what pressing next leads to.
    ///
    /// Shuffled, it ends with the round, and a new round shows up with the last
    /// track of the old one. While roaming it is empty: nobody is to know.
    pub fn upcoming(&self) -> impl Iterator<Item = Entry<'_>> {
        (!self.roaming)
            .then(|| self.lineup.upcoming(self.flow(), &self.blocked))
            .into_iter()
            .flatten()
            .map(|track| self.lineup.entry(track))
    }

    /// What plays when the current track ends, for getting it ready in time.
    /// Not for showing while roaming.
    pub fn following(&self) -> Option<Track> {
        if self.starts_over() {
            return self.track();
        }
        if self.roaming {
            return self.roam.next_track(&self.blocked);
        }
        self.next_track().or_else(|| self.wraps_to_itself())
    }

    /// Where pressing previous leads. Shuffled, that is what really played
    /// before; otherwise it is the track before in the list.
    pub fn preceding(&self) -> Option<Track> {
        if self.roaming {
            return None;
        }
        let current = self.lineup.current()?;
        match self.flow() {
            Order::Shuffle => self.past.iter().rev().copied().find(|track| {
                *track != current
                    && !self.blocked.contains_key(track)
                    && self.lineup.position(*track).is_some()
            }),
            order => self.lineup.before(order != Order::Sequence, &self.blocked),
        }
    }

    /// The list that plays. `None` while roaming, or with nothing to play.
    pub fn source(&self) -> Option<&Source> {
        self.lineup.source.as_deref()
    }

    /// What the mode button shows. [`PlayMode::Heartbeat`] from the moment it is
    /// turned on, although the queue changes only when the songs arrive. It has
    /// no effect on episodes and on roaming.
    pub fn mode(&self) -> PlayMode {
        if self.heartbeat().is_some() {
            PlayMode::Heartbeat
        } else {
            self.order.mode()
        }
    }

    /// Where a track in the queue comes from, as the service sees it.
    pub fn scene(&self, track: Track) -> Scene {
        if self.roaming {
            let source = self.roam.source(track);
            return source.map_or(Scene::Roam, |source| source.scene);
        }
        let note = self.lineup.notes.get(&track);
        let added = note.is_some_and(|note| note.source.is_some());
        if self.heart.is_some() && !added {
            // The song it began with included.
            return Scene::Heartbeat;
        }
        let source = self.lineup.entry(track).source;
        source.map_or(Scene::default(), |source| source.scene)
    }

    /// The song the heartbeat mode was turned on with.
    pub fn heartbeat(&self) -> Option<Seed> {
        self.asked.or(self.heart.as_ref().map(|heart| heart.seed))
    }

    pub fn is_roaming(&self) -> bool {
        self.roaming
    }

    pub fn roam(&self) -> &Roam {
        &self.roam
    }
}

/// Going from track to track.
impl Queue {
    /// Starts a list, in place of everything that played before. It begins
    /// with the track at `start`; without one, at the beginning, or anywhere
    /// when shuffled.
    pub fn play(
        &mut self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<Step, Refused> {
        let list = list.into_iter();
        let mut tracks = Vec::with_capacity(list.size_hint().0);
        let mut seen = HashSet::with_capacity(list.size_hint().0);
        let mut first = None;
        let mut wrong = None;
        for (index, candidate) in list.enumerate() {
            match self.judge(candidate) {
                Some(block) if start.is_none_or(|start| start == index) => {
                    wrong.get_or_insert(block);
                }
                Some(_) => {}
                None => {
                    if start == Some(index) {
                        first = Some(candidate.track);
                    }
                    if seen.insert(candidate.track) {
                        tracks.push(candidate.track);
                    }
                }
            }
        }
        if start.is_none() && !tracks.is_empty() {
            first = Some(match self.order {
                Order::Shuffle if !is_episode(tracks[0]) => tracks[self.rng.usize(..tracks.len())],
                _ => tracks[0],
            });
        }
        let Some(first) = first else {
            return Err(wrong.map_or(Refused::Empty, Refused::Blocked));
        };
        let step = self.start(tracks, first, Arc::new(source));
        self.lineup.whole = start.is_none();
        Ok(step)
    }

    /// The current track played to its end.
    pub fn finished(&mut self) -> Step {
        self.failures = 0;
        let Some(track) = self.track() else {
            return Step::Stay;
        };
        if self.starts_over() {
            Step::Play(track)
        } else if self.roaming {
            self.roam.advance(&self.blocked)
        } else {
            self.advance(true).unwrap_or(Step::Stop(Stop::End))
        }
    }

    /// The current track cannot be played, or broke off. Not for a missing
    /// output device: the next track would fail just the same.
    ///
    /// If the track itself is at fault, [`Queue::update`] first: then it does
    /// not come up again.
    pub fn failed(&mut self) -> Step {
        if self.track().is_none() {
            return Step::Stay;
        }
        self.failures += 1;
        let tracks = if self.roaming {
            self.roam.len()
        } else {
            self.lineup.list.len()
        };
        if self.failures >= tracks.min(FAILURES) {
            Step::Stop(Stop::Failures)
        } else if self.roaming {
            self.roam.advance(&self.blocked)
        } else {
            self.advance(false).unwrap_or(Step::Stop(Stop::End))
        }
    }

    /// The user wants the next track. At the end of a list that does not go
    /// round, the last one just goes on.
    pub fn next(&mut self, now: i64) -> Step {
        if self.roaming {
            if !self.roam.press(now) {
                return Step::Stay;
            }
            self.failures = 0;
            return self.roam.advance(&self.blocked);
        }
        self.failures = 0;
        self.advance(true).unwrap_or(Step::Stay)
    }

    /// The user wants the track before.
    pub fn previous(&mut self) -> Step {
        let Some(track) = self.preceding() else {
            return Step::Stay;
        };
        self.failures = 0;
        if self.flow() == Order::Shuffle {
            while self.past.pop_back().is_some_and(|past| past != track) {}
            // Pressing next leads back here.
            if let Some(current) = self.lineup.current() {
                self.lineup.rest.push_front(current);
            }
        } else if self.past.back() == Some(&track) {
            self.past.pop_back();
        }
        self.lineup.go(track);
        self.settle();
        Step::Play(track)
    }

    /// The user picks one of the upcoming tracks.
    pub fn jump(&mut self, track: Track) -> Step {
        let known = !self.roaming
            && self.lineup.position(track).is_some()
            && !self.blocked.contains_key(&track);
        if !known {
            return Step::Stay;
        }
        self.failures = 0;
        self.go(track, true);
        Step::Play(track)
    }
}

/// Changing what is in it.
impl Queue {
    /// Puts tracks right behind the current one. Ones that are already in the
    /// queue move there; the current one stays where it is. With nothing in the
    /// queue the first one plays.
    pub fn play_next(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
    ) -> Step {
        self.add(tracks, source, true)
    }

    /// Like [`Queue::play_next`], at the end of the list. When the list goes
    /// round its beginning comes after that.
    pub fn play_last(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
    ) -> Step {
        self.add(tracks, source, false)
    }

    /// Takes tracks out. The current one stays.
    pub fn remove(&mut self, tracks: impl IntoIterator<Item = Track>) {
        let mut tracks: HashSet<_> = tracks.into_iter().collect();
        if let Some(current) = self.track() {
            tracks.remove(&current);
        }
        if self.roaming {
            self.roam.take_out(&tracks);
        } else {
            self.lineup.take_out(&tracks);
            self.settle();
        }
    }

    /// Moves an upcoming track so that it is number `to` of them. Shuffled, the
    /// list keeps its own order for when it is no longer.
    pub fn move_upcoming(&mut self, track: Track, to: usize) {
        if !self.roaming {
            self.lineup.shift(track, to, self.flow(), &self.blocked);
        }
    }

    /// Puts a track in the place of another: the same recording under a number
    /// that plays, or a new recommendation for one the user did not like. Tells
    /// to play it if it is the current one.
    pub fn replace(&mut self, old: Track, new: impl Into<Candidate>) -> Step {
        let new = new.into();
        if self.roaming || self.judge(new).is_some() {
            return Step::Stay;
        }
        let was_current = self.lineup.current() == Some(old) && old != new.track;
        self.lineup.replace(old, new.track);
        self.settle();
        if was_current {
            Step::Play(new.track)
        } else {
            Step::Stay
        }
    }

    /// Leaves only the current track. While roaming, other songs are asked for
    /// when it is over.
    pub fn clear_upcoming(&mut self) {
        if self.roaming {
            self.roam.drop_upcoming();
        } else {
            self.lineup.keep_current();
            self.past.clear();
        }
    }

    /// Forgets everything but the mode, for a change of account.
    pub fn clear(&mut self) {
        *self = Self {
            order: self.order,
            rng: self.rng.clone(),
            ..Self::new(0)
        };
    }

    /// What became known about playing some tracks. Blocked ones stay in the
    /// queue but do not come up, until they are said to be playable. The
    /// current one is not left: that is what [`Queue::failed`] is for.
    pub fn update(&mut self, known: impl IntoIterator<Item = Candidate>) {
        let mut bad = HashMap::new();
        for candidate in known {
            match candidate.play {
                Some(Playability::Playable) => {
                    self.blocked.remove(&candidate.track);
                }
                Some(Playability::Blocked(block)) => {
                    bad.insert(candidate.track, block);
                }
                None => {}
            }
        }
        if !bad.is_empty() {
            let before = self.heart.iter().flat_map(|heart| &heart.before.list);
            let tracks = self.lineup.list.iter().chain(before).copied();
            let blocked = tracks
                .chain(self.roam.tracks())
                .filter_map(|track| Some((track, *bad.get(&track)?)));
            self.blocked.extend(blocked);
        }
        self.settle();
    }
}

/// The play modes.
impl Queue {
    /// Goes on from the current track in another mode. Leaves the heartbeat
    /// mode: the queue from before comes back behind the current track.
    ///
    /// Setting [`PlayMode::Heartbeat`] does nothing. That one needs songs:
    /// [`Queue::start_heartbeat`].
    pub fn set_mode(&mut self, mode: PlayMode) {
        let Some(order) = Order::of(mode) else {
            return;
        };
        self.asked = None;
        self.end_heartbeat();
        if order != self.order {
            self.order = order;
            self.lineup.rest.clear();
        }
        self.settle();
    }

    /// Turns the heartbeat mode on. Ask for recommendations by the seed and
    /// hand the answer to [`Queue::finish_heartbeat`]; the queue goes on as it
    /// is until then. `liked` is the playlist of liked songs.
    ///
    /// `None` if the mode is on already or cannot be: without a song playing,
    /// with episodes, while roaming, and without a liked song to go by.
    pub fn start_heartbeat(&mut self, liked: impl IntoIterator<Item = Candidate>) -> Option<Seed> {
        if self.roaming || self.lineup.episodes || self.heartbeat().is_some() {
            return None;
        }
        let current @ Track::Song(playing) = self.lineup.current()? else {
            return None;
        };
        let mut songs = Vec::new();
        let mut was_playing = false;
        for candidate in liked {
            was_playing |= candidate.track == current;
            if let (Track::Song(song), None) = (candidate.track, self.judge(candidate)) {
                songs.push(song);
            }
        }
        let song = if was_playing {
            playing
        } else if songs.is_empty() {
            return None;
        } else {
            songs[self.rng.usize(..songs.len())]
        };
        self.asked = Some(Seed { song, was_playing });
        self.asked
    }

    /// The recommendations for a seed, or `None` if they could not be had. They
    /// follow whatever is the current track by now.
    pub fn finish_heartbeat(&mut self, seed: Seed, answer: Option<Vec<Pick>>) -> Heartbeat {
        let Some(current) = self.lineup.current().filter(|_| self.asked == Some(seed)) else {
            return Heartbeat::Outdated;
        };
        self.asked = None;
        let picks = answer.unwrap_or_default();
        let mut list = Vec::with_capacity(picks.len() + 1);
        list.push(current);
        let mut notes = HashMap::with_capacity(picks.len() + 1);
        if let Some(note) = self.lineup.notes.get(&current) {
            notes.insert(current, note.clone());
        }
        let mut seen = HashSet::from([current, Track::Song(seed.song)]);
        for pick in picks {
            let track = Track::Song(pick.song);
            let play = pick.play;
            if self.judge(Candidate { track, play }).is_none() && seen.insert(track) {
                list.push(track);
                let note = Note {
                    source: None,
                    recommended: pick.recommended,
                    alg: pick.alg,
                };
                notes.insert(track, note);
            }
        }
        if list.len() == 1 {
            self.set_mode(PlayMode::LoopAll);
            return Heartbeat::Failed;
        }
        let lineup = Lineup {
            source: self.lineup.source.clone(),
            list,
            notes,
            ..Lineup::default()
        };
        let before = mem::replace(&mut self.lineup, lineup);
        self.heart = Some(Heart { seed, before });
        Heartbeat::Started
    }

    /// Goes back to the mode and the queue from before the heartbeat mode. The
    /// current track plays on.
    pub fn leave_heartbeat(&mut self) {
        self.set_mode(self.order.mode());
    }

    fn end_heartbeat(&mut self) {
        let Some(Heart { mut before, .. }) = self.heart.take() else {
            return;
        };
        let mut lineup = mem::take(&mut self.lineup);
        if let Some(current) = lineup.current() {
            if before.position(current).is_none() {
                let note = lineup.notes.remove(&current).unwrap_or_default();
                before.add(vec![(current, note)], true, Order::Sequence);
            }
            before.go(current);
            // What the user put in and did not get to hear yet.
            let added = lineup.list[lineup.at + 1..].iter().filter_map(|track| {
                let note = lineup.notes.get(track)?;
                note.source.is_some().then(|| (*track, note.clone()))
            });
            before.add(added.collect(), true, self.order);
        }
        self.lineup = before;
    }
}

/// Roaming.
impl Queue {
    /// Whether songs have to be asked for to have some when roaming starts with
    /// this `like`. Does nothing while roaming.
    pub fn prepare_roam(&mut self, like: Vec<SongId>) -> bool {
        if !self.roaming {
            self.roam.set_like(like, false);
        }
        self.roam.track().is_none()
    }

    /// Goes on roaming where it was left, in place of the list that plays. If
    /// there are no songs yet, that list goes on until they are there.
    ///
    /// `like` is for [`Playback::roam`](lapis_model::Playback::roam), now and
    /// whenever more songs are asked for. Another one than before drops the
    /// songs that were chosen by that; while roaming, the current song plays on
    /// and what comes after it is asked for anew.
    pub fn start_roam(&mut self, like: Vec<SongId>) -> Step {
        if self.roaming {
            return if self.roam.set_like(like, true) {
                Step::Restock(None)
            } else {
                Step::Stay
            };
        }
        self.roam.set_like(like, false);
        let Some(track) = self.roam.track() else {
            self.roam.wait_to_start();
            return Step::Restock(None);
        };
        self.enter_roam();
        Step::Play(track)
    }

    /// The answer to a question for more songs, `None` if there was none. Also
    /// takes songs nobody waits for: a page can get the first ones ahead of
    /// time.
    pub fn restock(&mut self, answer: Option<Vec<Pick>>, now: i64) -> Step {
        let answer = answer.map(|picks| {
            let given = picks.len();
            let mut songs = Vec::with_capacity(given);
            for pick in picks {
                let track = Track::Song(pick.song);
                let play = pick.play;
                if self.judge(Candidate { track, play }).is_none() {
                    songs.push(Stopover {
                        track,
                        alg: pick.alg,
                        source: None,
                    });
                }
            }
            (given, songs)
        });
        if self.roam.stock(answer, now) {
            return Step::Restock(None);
        }
        let Some(waiting) = self.roam.take_waiting() else {
            return Step::Stay;
        };
        if waiting == Waiting::Start {
            if self.roam.track().is_none() {
                return Step::Stay;
            }
            self.enter_roam();
        }
        self.roam.resume(waiting, &self.blocked)
    }

    /// The user does not like the current song: on to the next one. `goes` is
    /// asked about songs that would have come, whether they are to go as well.
    pub fn dislike(&mut self, now: i64, goes: impl Fn(Track) -> bool) -> Step {
        if !self.roaming || !self.roam.press(now) {
            return Step::Stay;
        }
        self.failures = 0;
        self.roam.dislike(&self.blocked, goes)
    }

    /// Goes back to the song disliked last, if it is not too long ago.
    pub fn undo_dislike(&mut self) -> Step {
        match self.roam.undo_dislike() {
            Some(track) if self.roaming => Step::Play(track),
            _ => Step::Stay,
        }
    }

    /// Whether a roamed song starts over when it ends. Apart from the play
    /// modes, which roaming does not have.
    pub fn set_roam_repeat(&mut self, repeat: bool) {
        self.roam.set_repeat(repeat);
    }

    /// Forgets songs the service chose too long ago. Call it after loading a
    /// saved queue.
    pub fn expire_roam(&mut self, now: i64) {
        self.roam.expire(now, self.roaming);
    }

    fn enter_roam(&mut self) {
        self.lineup = Lineup::default();
        self.heart = None;
        self.asked = None;
        self.past.clear();
        self.failures = 0;
        self.roaming = true;
        self.roam.begin();
    }
}

impl Queue {
    fn track(&self) -> Option<Track> {
        if self.roaming {
            self.roam.track()
        } else {
            self.lineup.current()
        }
    }

    /// The order the lineup is really gone through in.
    fn flow(&self) -> Order {
        if self.heart.is_some() {
            Order::LoopAll
        } else if self.lineup.episodes {
            Order::Sequence
        } else {
            self.order
        }
    }

    fn next_track(&self) -> Option<Track> {
        self.lineup.upcoming(self.flow(), &self.blocked).next()
    }

    /// Whether the current track is repeated when it ends. Episodes never are:
    /// while one plays there is no mode button to stop that with.
    fn starts_over(&self) -> bool {
        let repeats = if self.roaming {
            self.roam.repeats()
        } else {
            self.flow() == Order::LoopOne
        };
        repeats
            && self
                .track()
                .is_some_and(|track| !is_episode(track) && !self.blocked.contains_key(&track))
    }

    /// The current track, if the list goes round and there is no other in it.
    fn wraps_to_itself(&self) -> Option<Track> {
        self.lineup
            .current()
            .filter(|track| self.flow() != Order::Sequence && !self.blocked.contains_key(track))
    }

    /// What is wrong with a track that is about to be put in.
    fn judge(&mut self, candidate: Candidate) -> Option<Block> {
        match candidate.play {
            Some(Playability::Blocked(block)) => Some(block),
            Some(Playability::Playable) => {
                self.blocked.remove(&candidate.track);
                None
            }
            None => self.blocked.get(&candidate.track).copied(),
        }
    }

    fn start(&mut self, list: Vec<Track>, first: Track, source: Arc<Source>) -> Step {
        self.asked = None;
        self.heart = None;
        self.past.clear();
        self.failures = 0;
        self.roaming = false;
        self.roam.leave();
        let roamed: HashSet<_> = self.roam.tracks().collect();
        self.blocked.retain(|track, _| roamed.contains(track));
        self.lineup = Lineup {
            source: Some(source),
            episodes: list.first().copied().is_some_and(is_episode),
            list,
            ..Lineup::default()
        };
        self.lineup.go(first);
        self.settle();
        Step::Play(first)
    }

    fn add(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
        next: bool,
    ) -> Step {
        let mut seen: HashSet<_> = self.track().into_iter().collect();
        let tracks: Vec<_> = tracks
            .into_iter()
            .filter(|candidate| self.judge(*candidate).is_none() && seen.insert(candidate.track))
            .map(|candidate| candidate.track)
            .collect();
        let Some(first) = tracks.first().copied() else {
            return Step::Stay;
        };
        let source = Arc::new(source);
        if self.roaming {
            let songs = tracks.into_iter().map(|track| Stopover {
                track,
                alg: None,
                source: Some(source.clone()),
            });
            self.roam.add(songs.collect(), next);
            return Step::Stay;
        }
        if self.lineup.list.is_empty() {
            return self.start(tracks, first, source);
        }
        let tracks = tracks.into_iter().map(|track| {
            // A recommended song stays one when the user moves it ahead.
            let note = Note {
                source: Some(source.clone()),
                ..self.lineup.notes.get(&track).cloned().unwrap_or_default()
            };
            (track, note)
        });
        let tracks = tracks.collect();
        self.lineup.add(tracks, next, self.flow());
        self.settle();
        Step::Stay
    }

    /// `None` with nowhere to go.
    fn advance(&mut self, heard: bool) -> Option<Step> {
        let track = match self.next_track() {
            Some(track) => {
                self.go(track, heard);
                track
            }
            None => self.wraps_to_itself().filter(|_| heard)?,
        };
        Some(Step::Play(track))
    }

    fn go(&mut self, track: Track, heard: bool) {
        if let Some(current) = self.lineup.current().filter(|current| *current != track)
            && heard
        {
            if self.past.len() >= PAST {
                self.past.pop_front();
            }
            self.past.push_back(current);
        }
        self.lineup.go(track);
        self.settle();
    }

    /// To be called after every change: what comes next must be known.
    fn settle(&mut self) {
        if self.flow() == Order::Shuffle {
            self.lineup.draw(&self.blocked, &mut self.rng);
        }
    }

    fn repair(&mut self) {
        self.lineup.repair();
        if let Some(heart) = &mut self.heart {
            heart.before.repair();
        }
        if self.lineup.list.is_empty()
            && let Some(heart) = self.heart.take()
        {
            self.lineup = heart.before;
        }
        self.roam.repair();
        self.roaming &= self.roam.track().is_some();
        self.settle();
    }
}

fn is_episode(track: Track) -> bool {
    matches!(track, Track::Episode(_))
}
