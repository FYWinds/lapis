//! What plays now and what plays after it.
//!
//! [`Queue`] holds no sound and asks nobody for anything. Whoever plays tells
//! it what happened (a track ended, a button was pressed) and does the [`Step`]
//! it answers with. It holds two things to play from: a list, gone through in
//! one of the play modes, and [`Roam`], which the service feeds. Before either
//! goes on comes the line: tracks the user put there one by one, see
//! [`Queue::line_up`].
//!
//! What it says comes next is what will play: every choice, random ones too, is
//! made before the interface can ask for it.
//!
//! Times are milliseconds since the epoch.

mod line;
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
use lapis_model::{Block, Pick, PlayMode, Playability, PodcastId, Scene, SongId, Track};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use roam::Roam;
pub use track::{Candidate, Entry, Source};

use line::{Added, Line};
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

/// What "play next" does with tracks. What was added stays where it is when
/// this changes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Adding {
    /// They come right after the current track, the latest ones first; see
    /// [`Queue::play_next`].
    #[default]
    Next,
    /// They wait in line, the latest ones last; see [`Queue::line_up`].
    Line,
}

/// The two parts of what is to come. The same track can be in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// What [`Queue::line`] shows.
    Line,
    /// What [`Queue::upcoming`] shows.
    List,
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
    /// Plays before the lineup or the roaming goes on, whichever it is.
    #[serde(default)]
    line: Line,
    heart: Option<Heart>,
    /// The heartbeat mode is turned on and its songs are on their way.
    #[serde(skip)]
    asked: Option<Seed>,
    roam: Roam,
    /// Whether `roam` is what plays, and not `lineup`.
    roaming: bool,
    /// What was played from the lineup and in between, the latest last. May
    /// hold tracks that have left the lineup since. Not for roaming.
    past: VecDeque<Past>,
    #[serde(with = "save::pairs")]
    blocked: Blocked,
    /// Of the episodes that came with one.
    #[serde(default, with = "save::pairs")]
    podcasts: HashMap<Track, PodcastId>,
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
enum Past {
    List(Track),
    Line(Added),
}

impl Past {
    fn track(&self) -> Track {
        match self {
            Self::List(track) => *track,
            Self::Line(added) => added.track,
        }
    }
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
            line: Line::default(),
            heart: None,
            asked: None,
            roam: Roam::default(),
            roaming: false,
            past: VecDeque::new(),
            blocked: Blocked::new(),
            podcasts: HashMap::new(),
            failures: 0,
            rng: Rng::with_seed(seed),
        }
    }

    pub fn current(&self) -> Option<Entry<'_>> {
        if let Some(added) = &self.line.current {
            return Some(self.with_podcast(added.entry()));
        }
        let entry = if self.roaming {
            self.roam.current()
        } else {
            self.lineup.current().map(|track| self.lineup.entry(track))
        };
        entry.map(|entry| self.with_podcast(entry))
    }

    fn with_podcast<'a>(&self, mut entry: Entry<'a>) -> Entry<'a> {
        if let Some(podcast) = self.podcasts.get(&entry.track) {
            entry.podcast = Some(*podcast);
        }
        entry
    }

    /// Whether the current track is one that waited in [line](Queue::line).
    pub fn is_from_line(&self) -> bool {
        self.line.current.is_some()
    }

    /// Which track of the list given to [`Queue::play`] the current one is,
    /// from 0, and how many were in that, also counting the ones that cannot
    /// play or were taken out since. One that was in it more than once counts
    /// as the first. `None` for what did not come with the list: tracks the
    /// user added, and those of the heartbeat mode and of roaming.
    pub fn place(&self) -> Option<(u32, u32)> {
        self.lineup.place()
    }

    /// The tracks that wait in line, in the order they will play, right after
    /// the current track and before [`Queue::upcoming`]. Also while roaming.
    pub fn line(&self) -> impl Iterator<Item = Entry<'_>> {
        let waiting = self.line.upcoming(&self.blocked);
        waiting.map(|added| self.with_podcast(added.entry()))
    }

    /// What plays of the list after the current track and the
    /// [line](Queue::line), in that order, if nobody interferes. The current
    /// track is not in it, although it may play again: when the list goes
    /// round, or over and over in [`PlayMode::LoopOne`], where this is what
    /// pressing next leads to.
    ///
    /// Shuffled, it ends with the round, and a new round shows up with the last
    /// track of the old one. While roaming it is empty: nobody is to know.
    pub fn upcoming(&self) -> impl Iterator<Item = Entry<'_>> {
        (!self.roaming)
            .then(|| self.lineup.upcoming(self.flow(), &self.blocked))
            .into_iter()
            .flatten()
            .map(|track| self.with_podcast(self.lineup.entry(track)))
    }

    /// What plays when the current track ends, for getting it ready in time.
    /// Not for showing while roaming.
    pub fn following(&self) -> Option<Track> {
        if self.starts_over() {
            return self.track();
        }
        if let Some(track) = self.next_in_line() {
            return Some(track);
        }
        if self.roaming {
            return self.roam.next_track(&self.blocked);
        }
        self.next_track().or_else(|| self.wraps_to_itself())
    }

    /// Where pressing previous leads. Shuffled, that is what really played
    /// before; otherwise it is the track before in the list, unless one from
    /// the line played in between.
    pub fn preceding(&self) -> Option<Track> {
        self.behind().map(|past| past.track())
    }

    fn behind(&self) -> Option<Past> {
        if self.roaming {
            return None;
        }
        let plays = |track: &Track| !self.blocked.contains_key(track);
        let mut past = self.past.iter().rev();
        match self.flow() {
            Order::Shuffle => {
                let current = self.lineup.current();
                let found = past.find(|past| match past {
                    Past::List(track) => {
                        Some(*track) != current
                            && plays(track)
                            && self.lineup.position(*track).is_some()
                    }
                    Past::Line(added) => plays(&added.track),
                });
                found.cloned()
            }
            order => match past.next() {
                Some(past @ Past::Line(added)) if plays(&added.track) => Some(past.clone()),
                _ => {
                    let before = self.lineup.before(order != Order::Sequence, &self.blocked);
                    before.map(Past::List)
                }
            },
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
        let current = self.line.current.as_ref();
        if let Some(added) = current.filter(|added| added.track == track) {
            return added.source.scene;
        }
        if self.stands_at() != Some(track)
            && let Some(added) = self.line.find(track)
        {
            return added.source.scene;
        }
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
    /// Starts a list, in place of everything that played before. What waits in
    /// line stays there, and comes after the first track. The list begins with
    /// the track at `start`; without one, at the beginning, or anywhere when
    /// shuffled.
    pub fn play(
        &mut self,
        list: impl IntoIterator<Item = Candidate>,
        start: Option<usize>,
        source: Source,
    ) -> Result<Step, Refused> {
        let list = list.into_iter();
        let mut tracks = Vec::with_capacity(list.size_hint().0);
        let mut origin = Vec::with_capacity(list.size_hint().0);
        let mut seen = HashSet::with_capacity(list.size_hint().0);
        let mut first = None;
        let mut wrong = None;
        for (index, candidate) in list.enumerate() {
            origin.push(candidate.track);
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
        self.lineup.origin = origin.into();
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
        // One from the line does not come up again, so those need no counting to
        // come to an end.
        if self.line.current.is_none() {
            self.failures += 1;
        }
        let tracks = if self.roaming {
            self.roam.len()
        } else {
            self.lineup.list.len()
        };
        if self.next_in_line().is_none() && self.failures >= tracks.min(FAILURES) {
            Step::Stop(Stop::Failures)
        } else {
            self.advance(false).unwrap_or(Step::Stop(Stop::End))
        }
    }

    /// The user wants the next track. At the end of a list that does not go
    /// round, the last one just goes on.
    pub fn next(&mut self, now: i64) -> Step {
        let is_ready = self.next_in_line().is_some();
        if self.roaming && !self.roam.press(now, is_ready) {
            return Step::Stay;
        }
        self.failures = 0;
        self.advance(true).unwrap_or(Step::Stay)
    }

    /// The user wants the track before. The one that played comes next again
    /// then: one from the line first of all, one of the list after the line.
    pub fn previous(&mut self) -> Step {
        let Some(back) = self.behind() else {
            return Step::Stay;
        };
        self.failures = 0;
        let flow = self.flow();
        if flow == Order::Shuffle {
            while self.past.pop_back().is_some_and(|past| past != back) {}
        } else if self.past.back() == Some(&back) {
            self.past.pop_back();
        }
        match self.line.current.take() {
            Some(current) => self.line.insert(current, 0, &self.blocked),
            None => self.lineup.step_aside(flow),
        }
        let track = back.track();
        match back {
            Past::List(track) => self.lineup.go(track),
            Past::Line(added) => self.line.current = Some(added),
        }
        self.settle();
        Step::Play(track)
    }

    /// The user picks one of the tracks to come, or any other of the list. In
    /// line, those before it are passed over: they leave without having played.
    /// When it is one of the list, all of the line goes on waiting.
    pub fn jump(&mut self, section: Section, track: Track) -> Step {
        let is_there = match section {
            Section::Line => self.line.find(track).is_some(),
            Section::List => !self.roaming && self.lineup.position(track).is_some(),
        };
        if !is_there || self.blocked.contains_key(&track) {
            return Step::Stay;
        }
        self.failures = 0;
        match section {
            Section::Line => {
                self.line.skip_to(track);
                self.go_in_line(track, true);
            }
            Section::List => self.go(track, true),
        }
        Step::Play(track)
    }
}

/// Changing what is in it.
impl Queue {
    /// Puts tracks right behind the current one: into the list, where they stay
    /// after they were played, or to the front of the line if anything waits
    /// there. Ones that are there already move; the current one stays where it
    /// is. With nothing in the queue they are the list, and the first one
    /// plays.
    pub fn play_next(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
    ) -> Step {
        if self.line.waiting.is_empty() {
            return self.add(tracks, source, true);
        }
        let current = self.track();
        let source = Arc::new(source);
        for (at, track) in self.admit(tracks, current).into_iter().enumerate() {
            let added = Added::new(track, source.clone());
            self.line.insert(added, at, &self.blocked);
        }
        Step::Stay
    }

    /// Puts tracks at the end of the list, whether or not others wait in line.
    /// Ones that are in the list already move there. When the list goes round
    /// its beginning comes after that.
    pub fn play_last(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
    ) -> Step {
        self.add(tracks, source, false)
    }

    /// Puts tracks at the end of the line. They play in the order they came,
    /// each once, before the list or the roaming goes on where it is; other
    /// lists and play modes make no difference to them. The list keeps its own
    /// tracks, so one that is taken from there plays there as well. Those that
    /// are in line already stay where they are. With nothing in the queue the
    /// first one plays.
    pub fn line_up(&mut self, tracks: impl IntoIterator<Item = Candidate>, source: Source) -> Step {
        let source = Arc::new(source);
        let mut tracks = self.admit(tracks, None);
        tracks.retain(|track| self.line.find(*track).is_none());
        let new = tracks.iter();
        let new = new.map(|track| Added::new(*track, source.clone()));
        self.line.waiting.extend(new);
        let is_idle = self.track().is_none() || self.roaming && self.roam.is_exhausted();
        match self.next_in_line() {
            Some(first) if is_idle => {
                self.go_in_line(first, false);
                Step::Play(first)
            }
            _ => Step::Stay,
        }
    }

    /// Takes tracks out. The current one stays.
    pub fn remove(&mut self, section: Section, tracks: impl IntoIterator<Item = Track>) {
        let mut tracks: HashSet<_> = tracks.into_iter().collect();
        if section == Section::Line {
            return self.line.take_out(&tracks);
        }
        if let Some(current) = self.stands_at() {
            tracks.remove(&current);
        }
        if self.roaming {
            self.roam.take_out(&tracks);
        } else {
            self.lineup.take_out(&tracks);
            self.settle();
        }
    }

    /// Moves a track to come so that it is number `place` in a section, which
    /// may be the other one: in the line it is one the user added from then on,
    /// and leaves the list. Roaming has no list to move anything to. Shuffled,
    /// the list keeps its own order for when it is no longer.
    pub fn move_upcoming(&mut self, from: Section, track: Track, to: Section, place: usize) {
        let mut shown = match from {
            Section::Line => self.line().any(|entry| entry.track == track),
            Section::List => self.upcoming().any(|entry| entry.track == track),
        };
        // The other one of the same track cannot make room for it.
        shown &= to == Section::Line || !self.roaming && self.stands_at() != Some(track);
        if !shown {
            return;
        }
        match (from, to) {
            (Section::Line, Section::Line) => {
                if let Some(added) = self.line.take(track) {
                    self.line.insert(added, place, &self.blocked);
                }
            }
            (Section::List, Section::Line) => {
                let Some(added) = self.lineup.added(track) else {
                    return;
                };
                self.lineup.take_out(&HashSet::from([track]));
                self.line.insert(added, place, &self.blocked);
            }
            (_, Section::List) => {
                let flow = self.flow();
                if from == Section::Line
                    && let Some(added) = self.line.take(track)
                {
                    self.lineup.source.get_or_insert(added.source.clone());
                    self.lineup
                        .add(vec![(track, added.into_note())], true, flow);
                }
                self.lineup.shift(track, place, flow, &self.blocked);
            }
        }
        self.settle();
    }

    /// Puts a track in the place of another: the same recording under a number
    /// that plays, or a new recommendation for one the user did not like. Tells
    /// to play it if it is the current one.
    pub fn replace(&mut self, old: Track, new: impl Into<Candidate>) -> Step {
        let new = new.into();
        if self.roaming || self.judge(new).is_some() {
            return Step::Stay;
        }
        let was_current = self.track() == Some(old) && old != new.track;
        self.line.replace(old, new.track);
        self.lineup.replace(old, new.track);
        self.settle();
        if was_current {
            Step::Play(new.track)
        } else {
            Step::Stay
        }
    }

    /// Takes everything out of a section, and out of the list also what was
    /// played before. The current track stays. While roaming, other songs are
    /// asked for in place of its own.
    pub fn clear(&mut self, section: Section) {
        match section {
            Section::Line => self.line.waiting.clear(),
            Section::List if self.roaming => self.roam.drop_upcoming(),
            Section::List => {
                self.lineup.keep_current();
                self.past.retain(|past| matches!(past, Past::Line(_)));
            }
        }
    }

    /// Forgets everything but the mode, for a change of account.
    pub fn reset(&mut self) {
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
            let lined_up = self.line.current.iter().chain(&self.line.waiting);
            let tracks = self.lineup.list.iter().chain(before).copied();
            let tracks = tracks.chain(lined_up.map(|added| added.track));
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
        let current @ Track::Song(playing) = self.track()? else {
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
        if self.asked != Some(seed) || self.track().is_none() {
            return Heartbeat::Outdated;
        }
        self.asked = None;
        let picks = answer.unwrap_or_default();
        let mut list = Vec::with_capacity(picks.len() + 1);
        let mut notes = HashMap::with_capacity(picks.len() + 1);
        // One from the line plays, and does not become a part of this.
        let current = self.lineup.current();
        if let Some(current) = current {
            list.push(current);
            if let Some(note) = self.lineup.notes.get(&current) {
                notes.insert(current, note.clone());
            }
        }
        let mut seen: HashSet<_> = list.iter().copied().collect();
        seen.insert(Track::Song(seed.song));
        for pick in picks {
            let track = Track::Song(pick.song);
            let play = pick.play;
            if self
                .judge(Candidate {
                    play,
                    ..track.into()
                })
                .is_none()
                && seen.insert(track)
            {
                list.push(track);
                let note = Note {
                    source: None,
                    recommended: pick.recommended,
                    alg: pick.alg,
                };
                notes.insert(track, note);
            }
        }
        if list.len() == usize::from(current.is_some()) {
            self.set_mode(PlayMode::LoopAll);
            return Heartbeat::Failed;
        }
        let source = self.lineup.source.clone();
        let lineup = Lineup {
            source: source.or_else(|| Some(self.line.current.as_ref()?.source.clone())),
            next: current.is_none().then_some(0),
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
        // What the user put in and did not get to hear yet.
        let added = lineup.ahead().iter().filter_map(|track| {
            let note = lineup.notes.get(track)?;
            note.source.is_some().then(|| (*track, note.clone()))
        });
        let added = added.collect();
        if let Some(current) = lineup.current() {
            if before.position(current).is_none() {
                let note = lineup.notes.remove(&current).unwrap_or_default();
                before.add(vec![(current, note)], true, Order::Sequence);
            }
            before.go(current);
        } else {
            before.leave();
        }
        before.add(added, true, self.order);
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
                if self
                    .judge(Candidate {
                        play,
                        ..track.into()
                    })
                    .is_none()
                {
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
        // What was put in line in the meantime plays before that.
        if waiting == Waiting::Next
            && let Some(track) = self.next_in_line()
        {
            self.go_in_line(track, false);
            return Step::Play(track);
        }
        self.roam.resume(waiting, &self.blocked)
    }

    /// The user does not like the current song: on to the next one. `goes` is
    /// asked about songs that would have come, whether they are to go as well.
    pub fn dislike(&mut self, now: i64, goes: impl Fn(Track) -> bool) -> Step {
        let is_other = !self.roaming || self.line.current.is_some();
        if is_other || !self.roam.press(now, false) {
            return Step::Stay;
        }
        self.failures = 0;
        self.roam.dislike(goes);
        self.advance(false).unwrap_or(Step::Stay)
    }

    /// Goes back to the song disliked last, if it is not too long ago.
    pub fn undo_dislike(&mut self) -> Step {
        match self.roam.undo_dislike() {
            Some(track) if self.roaming => {
                self.line.current = None;
                Step::Play(track)
            }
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
        self.line.current = None;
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
        let added = self.line.current.as_ref();
        added.map(|added| added.track).or_else(|| self.stands_at())
    }

    /// Where the list or the roaming is. While one from the line plays, the
    /// list is between two tracks.
    fn stands_at(&self) -> Option<Track> {
        if self.roaming {
            self.roam.track()
        } else {
            self.lineup.current()
        }
    }

    fn next_in_line(&self) -> Option<Track> {
        let next = self.line.upcoming(&self.blocked).next();
        next.map(|added| added.track)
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
        } else if self.line.current.is_some() {
            self.heart.is_none() && self.order == Order::LoopOne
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
    /// Why a track may not be put in, if so.
    fn judge(&mut self, candidate: Candidate) -> Option<Block> {
        let block = match candidate.play {
            Some(Playability::Blocked(block)) => Some(block),
            Some(Playability::Playable) => {
                self.blocked.remove(&candidate.track);
                None
            }
            None => self.blocked.get(&candidate.track).copied(),
        };
        if block.is_none()
            && is_episode(candidate.track)
            && let Some(podcast) = candidate.podcast
        {
            self.podcasts.insert(candidate.track, podcast);
        }
        block
    }

    /// Those of the tracks that may be put in, each once.
    fn admit(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        but: Option<Track>,
    ) -> Vec<Track> {
        let mut seen: HashSet<_> = but.into_iter().collect();
        let tracks = tracks.into_iter();
        let good = tracks
            .filter(|candidate| self.judge(*candidate).is_none() && seen.insert(candidate.track));
        good.map(|candidate| candidate.track).collect()
    }

    fn start(&mut self, list: Vec<Track>, first: Track, source: Arc<Source>) -> Step {
        self.asked = None;
        self.heart = None;
        self.past.clear();
        self.failures = 0;
        self.roaming = false;
        self.roam.leave();
        let waiting = self.line.waiting.iter().map(|added| added.track);
        let known: HashSet<_> = self.roam.tracks().chain(waiting).collect();
        self.blocked.retain(|track, _| known.contains(track));
        if !self.podcasts.is_empty() {
            let known: HashSet<_> = list.iter().chain(&known).collect();
            self.podcasts.retain(|track, _| known.contains(track));
        }
        self.line.current = None;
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
        let tracks = self.admit(tracks, self.stands_at());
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
        if self.track().is_none() {
            return self.start(tracks, first, source);
        }
        self.lineup.source.get_or_insert_with(|| source.clone());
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
        if let Some(track) = self.next_in_line() {
            self.go_in_line(track, heard);
            return Some(Step::Play(track));
        }
        if self.roaming {
            self.line.current = None;
            return Some(self.roam.advance(&self.blocked));
        }
        let track = match self.next_track() {
            Some(track) => {
                self.go(track, heard);
                track
            }
            None => self.wraps_to_itself().filter(|_| heard)?,
        };
        Some(Step::Play(track))
    }

    /// To a track of the list.
    fn go(&mut self, track: Track, heard: bool) {
        self.pass(heard && self.lineup.current() != Some(track));
        self.lineup.go(track);
        self.settle();
    }

    /// To a track that waits in line.
    fn go_in_line(&mut self, track: Track, heard: bool) {
        self.pass(heard);
        self.line.current = self.line.take(track);
        if self.roaming {
            self.roam.is_helped_out();
        } else {
            self.lineup.leave();
        }
        self.settle();
    }

    /// Leaves the current track.
    fn pass(&mut self, remember: bool) {
        let added = self.line.current.take().map(Past::Line);
        let past = added.or_else(|| self.lineup.current().map(Past::List));
        // There is no way back while roaming.
        if let Some(past) = past.filter(|_| remember && !self.roaming) {
            if self.past.len() >= PAST {
                self.past.pop_front();
            }
            self.past.push_back(past);
        }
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
            && self.line.current.is_none()
            && let Some(heart) = self.heart.take()
        {
            self.lineup = heart.before;
        }
        self.roam.repair();
        self.roaming &= self.roam.track().is_some();
        self.line.repair();
        if !self.roaming {
            if self.line.current.is_some() {
                self.lineup.leave();
            } else if self.lineup.next.take().is_some() {
                self.lineup.at = self.lineup.at.min(self.lineup.list.len().saturating_sub(1));
            }
        }
        if self.track().is_none()
            && let Some(track) = self.next_in_line()
        {
            self.go_in_line(track, false);
        }
        self.settle();
    }
}

fn is_episode(track: Track) -> bool {
    matches!(track, Track::Episode(_))
}
