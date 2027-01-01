//! The playback queue: the current track and the ones after it.
//!
//! [`Queue`] is pure state without audio or I/O. The player tells it what
//! happened (a track ended, a button was pressed) and carries out the [`Step`]
//! it returns. A queue plays from one of two sources: a list, played in one of
//! the play modes, or [`Roam`], a stream of songs chosen by the service. The
//! line takes precedence over both: it holds tracks the user added
//! individually, see [`Queue::line_up`].
//!
//! The upcoming tracks the queue shows are the ones that will be played: all
//! choices, including random ones, are made before the interface can ask for
//! them.
//!
//! Timestamps are milliseconds since the epoch.

mod line;
mod lineup;
mod roam;
mod save;
mod shuffle;
#[cfg(test)]
mod tests;
mod track;
mod undo;

use std::{
    collections::{HashMap, HashSet, VecDeque},
    iter, mem,
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, Pick, PlayMode, Playability, PodcastId, Scene, SongId, Track};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub use roam::Roam;
pub(crate) use shuffle::About;
pub use shuffle::{Artists, Credits, RECENT};
pub use track::{Candidate, Entry, Source};
pub use undo::Removed;

use line::{Added, Line};
use lineup::{Blocked, Drawn, Lineup, Note, Order, Round};
use roam::{Stopover, Waiting};

/// How many played tracks are remembered for "previous".
const PAST: usize = 500;
/// Playback stops after this many consecutive failures, or after as many as
/// there are tracks.
const FAILURES: usize = 100;

/// What the player has to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Step {
    /// Play this track from the start, even if it is already the current one.
    Play(Track),
    /// Play this track and also [request more songs](Self::Restock).
    PlayAndRestock(Track),
    /// Request more songs for roaming and pass the response to
    /// [`Queue::restock`], which returns the next step. Playback continues.
    Restock,
    /// The same, but nothing can be played until the songs arrive.
    RunDry,
    /// Nothing to do.
    Stay,
    /// The last track has ended, or too many tracks in a row failed.
    Stop,
}

/// Why a list was not started. The queue is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The list is empty.
    Empty,
    /// The selected track cannot be played, or none in the list can. In the
    /// latter case, this is the reason for the first one.
    Blocked(Block),
}

/// The song that the recommendations are based on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seed {
    pub song: SongId,
    /// The song was playing when the mode was turned on. If false, the seed is a
    /// random liked song that is not played, because the current one was not
    /// liked.
    pub was_playing: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[must_use]
pub enum Heartbeat {
    Started,
    /// There were no usable recommendations. The queue is unchanged and in
    /// [`PlayMode::LoopAll`].
    Failed,
    /// The response is for a request that is no longer current.
    Outdated,
}

/// What "play next" does. Changing it does not move tracks that were already
/// added.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Adding {
    /// Insert tracks right after the current one, most recently added first; see
    /// [`Queue::play_next`].
    #[default]
    Next,
    /// Append tracks to the line, most recently added last; see
    /// [`Queue::line_up`].
    Line,
}

/// How [`PlayMode::Shuffle`] orders a list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Shuffling {
    /// Recently heard tracks tend to come last, and songs by the same artist and
    /// versions of the same song are kept apart.
    #[default]
    Varied,
    /// Every order is equally likely.
    Random,
}

/// What picking a track from a list does in heartbeat mode. Starting a whole list
/// always replaces the queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Picking {
    /// Play the list and turn off heartbeat mode; see [`Queue::play`].
    #[default]
    Replace,
    /// Play only that track, then continue with the recommendations; see
    /// [`Queue::cut_in`].
    CutIn,
    /// Play the list and turn on heartbeat mode again with that track as the
    /// seed; see [`Queue::restart_heartbeat`].
    Restart,
}

/// The two parts of the upcoming tracks. The same track can be in both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Section {
    /// The tracks returned by [`Queue::line`].
    Line,
    /// The tracks returned by [`Queue::upcoming`].
    List,
}

/// Identifies an upcoming track, see [`Queue::spots`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Spot {
    /// The user can add the same track to the line more than once, so each entry
    /// also has a number.
    Line(Track, u64),
    List(Track),
}

impl Spot {
    pub fn track(self) -> Track {
        match self {
            Self::Line(track, _) | Self::List(track) => track,
        }
    }

    pub fn section(self) -> Section {
        match self {
            Self::Line(..) => Section::Line,
            Self::List(_) => Section::List,
        }
    }
}

/// The position of the current track in the list passed to [`Queue::play`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Starts at 0.
    pub index: u32,
    pub count: u32,
    /// If set, `index` is the position in the current shuffle round, and `count`
    /// the number of tracks in it. Otherwise they refer to the list itself.
    pub shuffled: bool,
}

/// Whether the track being left was audible. "Previous" only returns to audible
/// tracks, and a track that is alone in the queue only repeats if it was
/// audible.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Left {
    Heard,
    Unheard,
}

/// A queue can be saved and loaded with serde. It continues where it was, except
/// that requests that were pending when it was saved are dropped. Call
/// [`Queue::expire_roam`] after loading.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self")]
pub struct Queue {
    /// The mode selected by the user. It is kept while something is playing that
    /// has its own modes or none.
    order: Order,
    lineup: Lineup,
    /// Played before the lineup or roaming continues.
    #[serde(default)]
    line: Line,
    heart: Option<Heart>,
    /// Set while heartbeat mode is turned on but its songs have not arrived.
    #[serde(skip)]
    asked: Option<Seed>,
    roam: Roam,
    /// Whether the queue plays from `roam` instead of `lineup`.
    roaming: bool,
    /// The tracks played from the lineup and the line, latest last. Can contain
    /// tracks that have since been removed from the lineup. Not used for roaming.
    past: VecDeque<Past>,
    #[serde(with = "save::pairs")]
    blocked: Blocked,
    /// The podcasts of episodes that were added with one.
    #[serde(default, with = "save::pairs")]
    podcasts: HashMap<Track, PodcastId>,
    /// Number of consecutive failures.
    #[serde(skip)]
    failures: usize,
    /// How many lists were started, for [`Lineup::number`].
    #[serde(default)]
    lists: u32,
    #[serde(with = "save::rng")]
    rng: Rng,
}

/// Heartbeat mode. Its songs form a separate lineup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Heart {
    seed: Seed,
    /// Restored when the mode ends, positioned at the current track.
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

/// Reading the state.
impl Queue {
    /// Creates an empty queue. The same seed produces the same random choices.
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
            lists: 0,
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

    /// Whether the current track came from the [line](Queue::line).
    pub fn is_from_line(&self) -> bool {
        self.line.current.is_some()
    }

    /// The position of the current track in the list passed to [`Queue::play`].
    /// Tracks that cannot be played or have since been removed count, except when
    /// shuffled. For a track that occurs more than once, returns the first index.
    /// `None` for tracks that were not in the list: those added by the user, and
    /// those from heartbeat mode and roaming.
    pub fn place(&self) -> Option<Place> {
        self.lineup.place(self.flow(), &self.blocked)
    }

    /// Whether the current track is the last playable one of the list passed to
    /// [`Queue::play`], or of the current shuffle round. Never in
    /// [`PlayMode::LoopOne`], which does not lead to the end of the list.
    pub fn is_last(&self) -> bool {
        let flow = self.flow();
        flow != Order::LoopOne && self.lineup.is_last(flow, &self.blocked)
    }

    /// Whether the list passed to [`Queue::play`] has been played to its end since
    /// it was started. Stays true while the list repeats.
    pub fn is_played_through(&self) -> bool {
        // Only a list that was passed to `play` has an origin.
        self.lineup.round == Round::Over && !self.lineup.origin.is_empty()
    }

    /// Whether the user has added, moved or removed tracks since the list was
    /// started. Always false while roaming.
    pub fn is_edited(&self) -> bool {
        !self.roaming && self.edits() > 0
    }

    pub(crate) fn edits(&self) -> usize {
        let before = self.heart.as_ref().map_or(0, |heart| heart.before.edits);
        self.lineup.edits + before
    }

    pub(crate) fn is_heard(&self) -> bool {
        let before = self.heart.as_ref();
        self.lineup.is_heard || before.is_some_and(|heart| heart.before.is_heard)
    }

    /// Call this when the queue has been played for more than a moment.
    pub(crate) fn set_heard(&mut self) {
        self.lineup.is_heard = true;
    }

    /// Whether the user may want to return to this queue after another one has
    /// replaced it. Not the case for a single track, for a list that was only
    /// tried out, and for roaming, which keeps its own position.
    pub fn is_worth_keeping(&self) -> bool {
        self.has_several() && (self.is_edited() || self.is_heard())
    }

    /// Whether there is more than one track, not counting those that were added
    /// to the line before the list was started. Always false while roaming.
    pub(crate) fn has_several(&self) -> bool {
        let before = self.heart.as_ref().map(|heart| &heart.before);
        let mut lineups = iter::once(&self.lineup).chain(before);
        let is_list = lineups.any(|lineup| lineup.list.len() > 1);
        !self.roaming && (is_list || self.is_edited() && self.extent().1 > 1)
    }

    /// The index of the current track and the number of tracks, including the
    /// line and the tracks that were already played. When shuffled, the index is
    /// the position in the current round.
    pub fn extent(&self) -> (usize, usize) {
        let (ahead, count) = self.lineup.counts(self.flow(), &self.blocked);
        let waiting = self.line.upcoming(&self.blocked).count();
        let count = count + waiting + usize::from(self.line.current.is_some());
        (count.saturating_sub(ahead + waiting + 1), count)
    }

    /// The tracks waiting in the line, in playback order. They play after the
    /// current track and before [`Queue::upcoming`], even while roaming.
    pub fn line(&self) -> impl Iterator<Item = Entry<'_>> {
        let waiting = self.line.upcoming(&self.blocked);
        waiting.map(|added| self.with_podcast(added.entry()))
    }

    /// The tracks of the list that play after the current track and the
    /// [line](Queue::line), in playback order. The current track is not included,
    /// even if it will play again because the list repeats. In
    /// [`PlayMode::LoopOne`], these are the tracks that "next" leads to.
    ///
    /// When shuffled, the list ends with the current round, and a new round is
    /// added when the last track of the old one starts. Empty while roaming,
    /// because upcoming songs are not revealed.
    pub fn upcoming(&self) -> impl Iterator<Item = Entry<'_>> {
        (!self.roaming)
            .then(|| self.lineup.upcoming(self.flow(), &self.blocked))
            .into_iter()
            .flatten()
            .map(|track| self.with_podcast(self.lineup.entry(track)))
    }

    /// Identifies the tracks returned by [`Queue::line`] or [`Queue::upcoming`].
    pub fn spots(&self, section: Section) -> Vec<Spot> {
        match section {
            Section::Line => {
                let waiting = self.line.upcoming(&self.blocked);
                waiting.map(Added::spot).collect()
            }
            Section::List => {
                let tracks = self.upcoming().map(|entry| entry.track);
                tracks.map(Spot::List).collect()
            }
        }
    }

    /// The track that plays when the current one ends, for preloading. Must not
    /// be shown while roaming.
    pub fn following(&self) -> Option<Track> {
        if self.starts_over() {
            return self.track();
        }
        if let Some(next) = self.next_in_line() {
            return Some(next.track());
        }
        if self.roaming {
            return self.roam.next_track(&self.blocked);
        }
        self.next_track().or_else(|| self.wraps_to_itself())
    }

    /// The track "previous" leads to. When shuffled, this is the track that was
    /// actually played before; otherwise it is the previous one in the list,
    /// unless a track from the line was played in between.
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

    /// The whole list if it is played in its own order, otherwise empty.
    /// Includes [blocked](Queue::is_blocked) tracks.
    pub fn in_order(&self) -> &[Track] {
        let goes_on = matches!(self.flow(), Order::Sequence | Order::LoopAll);
        if goes_on && !self.roaming && self.heart.is_none() {
            &self.lineup.list
        } else {
            &[]
        }
    }

    /// The source of the current list. `None` while roaming or if the queue is
    /// empty.
    pub fn source(&self) -> Option<&Source> {
        self.lineup.source.as_deref()
    }

    /// The mode shown on the mode button. [`PlayMode::Heartbeat`] as soon as it
    /// is turned on, although the queue changes only when the songs arrive. The
    /// mode has no effect on episodes and roaming.
    pub fn mode(&self) -> PlayMode {
        if self.heartbeat().is_some() {
            PlayMode::Heartbeat
        } else {
            self.order.mode()
        }
    }

    /// The scene of a track in the queue, for requests to the service.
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
            // Also applies to the song that was playing when the mode started.
            return Scene::Heartbeat;
        }
        let source = self.lineup.entry(track).source;
        source.map_or(Scene::default(), |source| source.scene)
    }

    /// The seed heartbeat mode was turned on with.
    pub fn heartbeat(&self) -> Option<Seed> {
        self.asked.or(self.heart.as_ref().map(|heart| heart.seed))
    }

    pub fn is_roaming(&self) -> bool {
        self.roaming
    }

    /// Whether [`Queue::arrange`] or [`Queue::keep_drawn`] has to be called.
    pub(crate) fn is_drawn(&self) -> bool {
        self.lineup.drawn != Drawn::Nothing || !self.lineup.returned.is_empty()
    }

    pub fn roam(&self) -> &Roam {
        &self.roam
    }
}

/// Navigation.
impl Queue {
    /// Starts a list and replaces everything that was playing. The line is kept
    /// and continues after the first track. Starts with the track at `start`. If
    /// that is `None`, starts with the first track, or a random one when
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
        if start.is_none() && self.flow() == Order::Shuffle {
            self.lineup.drawn = Drawn::All;
        }
        self.lineup.whole = start.is_none();
        self.lineup.picked = start.map(|_| first);
        self.lineup.origin = origin.into();
        Ok(step)
    }

    /// Plays a track right away and then continues with the queue. In the queue,
    /// the track is placed as by [`Queue::play_next`]. If it is waiting in the
    /// line, that entry plays now instead of later.
    pub fn cut_in(&mut self, candidate: Candidate, source: Source) -> Result<Step, Refused> {
        if let Some(block) = self.judge(candidate) {
            return Err(Refused::Blocked(block));
        }
        let track = candidate.track;
        if self.track() == Some(track) {
            return Ok(Step::Play(track));
        }
        let waiting = self.line.find(track).map(Added::spot);
        if let Some(added) = waiting.and_then(|spot| self.line.take(spot)) {
            let added = Added::new(added.number, track, Arc::new(source));
            let spot = added.spot();
            self.line.waiting.push_front(added);
            self.lineup.edits += 1;
            return Ok(self.jump(spot));
        }
        if let step @ Step::Play(_) = self.play_next([candidate], source) {
            return Ok(step);
        }
        let spot = match self.line.find(track) {
            Some(added) => added.spot(),
            None if self.roaming => {
                // A track from the line may be playing in place of this one.
                if self.roam.track() == Some(track) {
                    self.line.current = None;
                    return Ok(Step::Play(track));
                }
                return Ok(self.advance(Left::Heard).unwrap_or(Step::Stay));
            }
            None => Spot::List(track),
        };
        Ok(self.jump(spot))
    }

    /// Call this when the current track has played to its end.
    pub fn finished(&mut self) -> Step {
        self.failures = 0;
        let Some(track) = self.track() else {
            return Step::Stay;
        };
        if self.starts_over() {
            return Step::Play(track);
        }
        self.advance(Left::Heard).unwrap_or_else(|| {
            self.lineup.complete();
            Step::Stop
        })
    }

    /// Call this when the current track cannot be played or was interrupted. Do
    /// not call it if the output device is missing, because the next track would
    /// fail as well.
    ///
    /// If the track itself is the problem, call [`Queue::update`] first so that
    /// it is not played again.
    pub fn failed(&mut self) -> Step {
        if self.track().is_none() {
            return Step::Stay;
        }
        // Tracks from the line are not repeated, so they do not need to be
        // counted to avoid an endless loop.
        if self.line.current.is_none() {
            self.failures += 1;
        }
        let tracks = if self.roaming {
            self.roam.len()
        } else {
            self.lineup.list.len()
        };
        if self.next_in_line().is_none() && self.failures >= tracks.min(FAILURES) {
            Step::Stop
        } else {
            self.advance(Left::Unheard).unwrap_or(Step::Stop)
        }
    }

    /// Skips to the next track. At the end of a list that does not repeat, the
    /// last track keeps playing.
    pub fn next(&mut self, now: i64) -> Step {
        let is_ready = self.next_in_line().is_some();
        if self.roaming && !self.roam.press(now, is_ready) {
            return Step::Stay;
        }
        self.failures = 0;
        self.advance(Left::Heard).unwrap_or(Step::Stay)
    }

    /// Goes back to the previous track. The track that was playing comes up again
    /// afterwards: at the front of the line if it came from there, otherwise after
    /// the line.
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
            Past::List(track) => {
                let wraps = flow != Order::Shuffle && self.lineup.ahead().contains(&track);
                if wraps && self.lineup.round == Round::First {
                    self.lineup.round = Round::Before;
                }
                self.lineup.go(track);
            }
            Past::Line(added) => self.line.current = Some(added),
        }
        self.settle();
        Step::Play(track)
    }

    /// Returns to a queue that was replaced earlier, at the track where it was
    /// left. The tracks waiting in the current line are kept and play after its
    /// own. Roaming keeps its current position.
    pub fn restore(&mut self, mut earlier: Self) {
        earlier.asked = None;
        earlier.failures = 0;
        mem::swap(&mut earlier.roam, &mut self.roam);
        earlier.roam.leave();
        // Tracks added before the queue was replaced are still in both lines.
        let own = earlier.line.current.iter().chain(&earlier.line.waiting);
        let own: HashSet<_> = own.map(Added::spot).collect();
        let waiting = mem::take(&mut self.line.waiting).into_iter();
        let waiting = waiting.filter(|added| !own.contains(&added.spot()));
        earlier.line.waiting.extend(waiting);
        earlier.line.last = earlier.line.last.max(self.line.last);
        earlier.blocked.extend(mem::take(&mut self.blocked));
        earlier.podcasts.extend(mem::take(&mut self.podcasts));
        // Its numbers may have been used again since.
        earlier.lists = earlier.lists.max(self.lists);
        earlier.lineup.number = earlier.next_number();
        let number = earlier.next_number();
        if let Some(heart) = &mut earlier.heart {
            heart.before.number = number;
        }
        earlier.settle();
        *self = earlier;
    }

    /// Jumps to an upcoming track or any other track of the list. In the line,
    /// the tracks before it are removed without being played. Jumping to a track
    /// of the list leaves the line unchanged.
    pub fn jump(&mut self, to: Spot) -> Step {
        let track = to.track();
        let is_there = match to {
            Spot::Line(..) => self.line.waiting.iter().any(|added| added.spot() == to),
            Spot::List(_) => !self.roaming && self.lineup.position(track).is_some(),
        };
        if !is_there || self.blocked.contains_key(&track) {
            return Step::Stay;
        }
        self.failures = 0;
        match to {
            Spot::Line(..) => {
                self.line.skip_to(to);
                self.go_in_line(to, Left::Heard);
            }
            Spot::List(_) => {
                if self.lineup.round == Round::Before {
                    self.lineup.round = Round::First;
                }
                self.go(track, Left::Heard);
            }
        }
        Step::Play(track)
    }
}

/// Editing.
impl Queue {
    /// Inserts tracks right after the current one. They become part of the list
    /// and stay there after being played. Tracks that are already in the list are
    /// moved, except the current one. If the queue is empty, they become the list,
    /// and the first one plays.
    ///
    /// If tracks are waiting in the line, they go to the front of the line
    /// instead, even those that are already in it.
    pub fn play_next(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        source: Source,
    ) -> Step {
        if !self.line.waiting.is_empty() {
            let new = self.added(tracks, source);
            self.lineup.edits += new.len();
            for added in new.into_iter().rev() {
                self.line.waiting.push_front(added);
            }
            return Step::Stay;
        }
        let tracks = self.admit(tracks, self.stands_at().into_iter().collect());
        let Some(first) = tracks.first().copied() else {
            return Step::Stay;
        };
        let source = Arc::new(source);
        if self.roaming {
            let songs = tracks.into_iter().map(|track| Stopover {
                track,
                alg: None,
                source: Some(source.clone()),
                disliked: false,
            });
            self.roam.add(songs.collect());
            return Step::Stay;
        }
        if self.track().is_none() {
            return self.start(tracks, first, source);
        }
        self.lineup.source.get_or_insert_with(|| source.clone());
        let tracks = tracks.into_iter().map(|track| {
            // A recommended song keeps that status when the user moves it.
            let note = Note {
                source: Some(source.clone()),
                ..self.lineup.notes.get(&track).cloned().unwrap_or_default()
            };
            (track, note)
        });
        let tracks: Vec<_> = tracks.collect();
        self.lineup.edits += tracks.len();
        self.lineup.add(tracks, self.flow());
        self.settle();
        Step::Stay
    }

    /// Adds tracks to the end of the line. They play once each, in the order they
    /// were added, before the list or roaming continues. Starting another list or
    /// changing the play mode does not affect them. Tracks that are also in the
    /// list play there as well, and tracks that are already in the line play once
    /// more. If the queue is empty, the first one plays.
    pub fn line_up(&mut self, tracks: impl IntoIterator<Item = Candidate>, source: Source) -> Step {
        let new = self.added(tracks, source);
        self.lineup.edits += new.len();
        self.line.waiting.extend(new);
        let is_idle = self.track().is_none() || self.roaming && self.roam.is_exhausted();
        match self.next_in_line() {
            Some(first) if is_idle => {
                self.go_in_line(first, Left::Unheard);
                Step::Play(first.track())
            }
            _ => Step::Stay,
        }
    }

    /// Removes tracks, except the current one.
    pub fn remove(&mut self, spots: impl IntoIterator<Item = Spot>) {
        let spots: HashSet<_> = spots.into_iter().collect();
        let count = self.count();
        self.line.take_out(&spots);
        let listed = spots.iter().filter(|spot| spot.section() == Section::List);
        let mut tracks: HashSet<_> = listed.map(|spot| spot.track()).collect();
        if let Some(current) = self.stands_at() {
            tracks.remove(&current);
        }
        if self.roaming {
            self.roam.take_out(&tracks);
        } else if !tracks.is_empty() {
            self.lineup.take_out(&tracks);
        }
        self.lineup.edits += count - self.count();
        self.settle();
    }

    /// Moves an upcoming track to index `place` of a section, which can be the
    /// other one. A track moved to the line is removed from the list and counts
    /// as added by the user. While roaming there is no list to move tracks to.
    /// When shuffled, only the shuffled order changes, not the list itself.
    pub fn move_upcoming(&mut self, spot: Spot, to: Section, place: usize) {
        let track = spot.track();
        let mut shown = match spot {
            Spot::Line(..) => {
                let mut waiting = self.line.upcoming(&self.blocked);
                waiting.any(|added| added.spot() == spot)
            }
            Spot::List(_) => self.upcoming().any(|entry| entry.track == track),
        };
        // The list may already contain the track as its current one, which cannot
        // be moved.
        shown &= to == Section::Line || !self.roaming && self.stands_at() != Some(track);
        if !shown {
            return;
        }
        self.lineup.edits += 1;
        match (spot, to) {
            (Spot::Line(..), Section::Line) => {
                if let Some(added) = self.line.take(spot) {
                    self.line.insert(added, place, &self.blocked);
                }
            }
            (Spot::List(_), Section::Line) => {
                let number = self.line.number();
                let Some(added) = self.lineup.added(track, number) else {
                    return;
                };
                self.lineup.take_out(&HashSet::from([track]));
                self.line.insert(added, place, &self.blocked);
            }
            (_, Section::List) => {
                let flow = self.flow();
                if let Some(added) = self.line.take(spot) {
                    self.lineup.source.get_or_insert(added.source.clone());
                    self.lineup.add(vec![(track, added.into_note())], flow);
                }
                self.lineup.shift(track, place, flow, &self.blocked);
            }
        }
        self.settle();
    }

    /// Replaces a track with another one, such as a new recommendation for one
    /// the user disliked. Returns [`Step::Play`] if it was the current track.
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

    /// Clears a section. Clearing the list also removes the tracks that were
    /// already played, but not the current one. While roaming, the upcoming songs
    /// are dropped and new ones are requested.
    pub fn clear(&mut self, section: Section) {
        let count = self.count();
        match section {
            Section::Line => self.line.waiting.clear(),
            Section::List if self.roaming => self.roam.drop_upcoming(),
            Section::List => {
                self.lineup.keep_current();
                self.past.retain(|past| matches!(past, Past::Line(_)));
            }
        }
        self.lineup.edits += count - self.count();
    }

    fn count(&self) -> usize {
        self.lineup.list.len() + self.line.waiting.len()
    }

    /// The tracks that are skipped because they cannot be played.
    pub fn blocked(&self) -> impl Iterator<Item = Track> {
        self.blocked.keys().copied()
    }

    pub fn is_blocked(&self, track: Track) -> bool {
        self.blocked.contains_key(&track)
    }

    /// Updates the playability of tracks. Blocked tracks stay in the queue but
    /// are skipped until they are reported as playable. Does not skip the current
    /// track; use [`Queue::failed`] for that.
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

/// Play modes.
impl Queue {
    /// Improves the order of a shuffle round that was just drawn, see
    /// [`Shuffling::Varied`]. Returns the new current track if the list was
    /// started without picking one. `about` returns what is known about the given
    /// tracks, in the same order.
    ///
    /// Tracks that returned to the round after it was drawn get a better place
    /// too. The others keep their order then, because the user may have changed it.
    pub(crate) fn arrange(&mut self, about: impl FnOnce(&[Track]) -> Vec<About>) -> Option<Track> {
        let drawn = mem::take(&mut self.lineup.drawn);
        let returned = mem::take(&mut self.lineup.returned);
        let lineup = &mut self.lineup;
        let current = match drawn {
            Drawn::Nothing => {
                self.arrange_returned(&returned.into_iter().collect(), about);
                return None;
            }
            Drawn::Rest => None,
            Drawn::All => lineup.current(),
        };
        let before = match current {
            Some(current) => {
                lineup.rest.push_front(current);
                None
            }
            None => self.track(),
        };
        let rest = self.lineup.rest.make_contiguous();
        shuffle::arrange(rest, before, |_| false, about, &mut self.rng);
        current?;
        let first = self.lineup.rest.pop_front()?;
        self.lineup.at = self.lineup.position(first)?;
        Some(first)
    }

    fn arrange_returned(
        &mut self,
        returned: &HashSet<Track>,
        about: impl FnOnce(&[Track]) -> Vec<About>,
    ) {
        let current = self.track();
        let due = self.lineup.due_count();
        let mut rest: Vec<_> = mem::take(&mut self.lineup.rest).into();
        // They are either in this round or in the next one.
        let first = rest.iter().position(|track| returned.contains(track));
        let (from, to) = match first {
            Some(first) if first < due => (0, due),
            _ => (due, rest.len()),
        };
        let from = from + self.lineup.added_first(&rest[from..to]);
        let before = rest[..from].last().copied().or(current);
        let stays = |track: &Track| !returned.contains(track);
        shuffle::arrange(&mut rest[from..to], before, stays, about, &mut self.rng);
        self.lineup.rest = rest.into();
    }

    /// Keeps the order of a shuffle round that was just drawn.
    pub(crate) fn keep_drawn(&mut self) {
        self.lineup.drawn = Drawn::Nothing;
        self.lineup.returned.clear();
    }

    /// Changes the play mode, continuing from the current track. Turns off
    /// heartbeat mode: the previous queue is restored after the current track.
    ///
    /// Setting [`PlayMode::Heartbeat`] has no effect, because it needs songs; use
    /// [`Queue::start_heartbeat`].
    pub fn set_mode(&mut self, mode: PlayMode) {
        let Some(order) = Order::of(mode) else {
            return;
        };
        self.asked = None;
        self.end_heartbeat();
        if order != self.order {
            self.order = order;
            let flow = self.flow();
            self.lineup.start_round(flow, &mut self.rng);
        }
        self.settle();
    }

    /// Turns on heartbeat mode. Request recommendations for the returned seed and
    /// pass the response to [`Queue::finish_heartbeat`]; the queue stays
    /// unchanged until then. `liked` is the playlist of liked songs.
    ///
    /// `None` if the mode is already on or not possible: it needs a current song
    /// and at least one liked song, and does not work with episodes or while
    /// roaming.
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

    /// Like [`Queue::start_heartbeat`], but always uses the current song as the
    /// seed, whether or not it is a liked one, and works if the mode is on.
    pub fn restart_heartbeat(&mut self) -> Option<Seed> {
        let Track::Song(song) = self.track()? else {
            return None;
        };
        self.asked = Some(Seed {
            song,
            was_playing: true,
        });
        self.asked
    }

    /// Adds the recommendations for a seed after the current track. `answer` is
    /// `None` if the request failed.
    pub fn finish_heartbeat(&mut self, seed: Seed, answer: Option<Vec<Pick>>) -> Heartbeat {
        if self.asked != Some(seed) || self.track().is_none() {
            return Heartbeat::Outdated;
        }
        self.asked = None;
        let picks = answer.unwrap_or_default();
        let mut list = Vec::with_capacity(picks.len() + 1);
        let mut notes = HashMap::with_capacity(picks.len() + 1);
        // If a track from the line is playing, it does not join this list.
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
            if self.judge((&pick).into()).is_none() && seen.insert(track) {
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
            number: self.next_number(),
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

    /// Restores the mode and the queue from before heartbeat mode. The current
    /// track keeps playing.
    pub fn leave_heartbeat(&mut self) {
        self.set_mode(self.order.mode());
    }

    fn end_heartbeat(&mut self) {
        let Some(Heart { mut before, .. }) = self.heart.take() else {
            return;
        };
        let mut lineup = mem::take(&mut self.lineup);
        // Keep the tracks the user added that have not been played yet.
        let added = lineup.ahead().iter().filter_map(|track| {
            let note = lineup.notes.get(track)?;
            note.source.is_some().then(|| (*track, note.clone()))
        });
        let added = added.collect();
        if let Some(current) = lineup.current() {
            if before.position(current).is_none() {
                let note = lineup.notes.remove(&current).unwrap_or_default();
                before.add(vec![(current, note)], Order::Sequence);
            }
            before.go(current);
        } else {
            before.leave();
        }
        before.add(added, self.order);
        before.edits += lineup.edits;
        before.is_heard |= lineup.is_heard;
        self.lineup = before;
    }
}

/// Roaming.
impl Queue {
    /// Prepares roaming with this `like`. Returns whether songs have to be
    /// requested. Has no effect on the seed songs while roaming.
    pub fn prepare_roam(&mut self, like: Vec<SongId>) -> bool {
        if !self.roaming {
            self.roam.set_like(like, false);
        }
        self.roam.track().is_none()
    }

    /// Resumes roaming where it was left, replacing the current list. If there
    /// are no songs yet, the list keeps playing until they arrive.
    ///
    /// `like` is passed to [`Recommendations::roam`](lapis_model::Recommendations::roam), now and
    /// whenever more songs are requested. Changing it drops the songs chosen
    /// with the old value. While roaming, the current song keeps playing and the
    /// upcoming songs are requested again.
    pub fn start_roam(&mut self, like: Vec<SongId>) -> Step {
        if self.roaming {
            return match self.roam.set_like(like, true) {
                true if self.roam.is_exhausted() => Step::RunDry,
                true => Step::Restock,
                false => Step::Stay,
            };
        }
        self.roam.set_like(like, false);
        let Some(track) = self.roam.track() else {
            self.roam.wait_to_start();
            return Step::Restock;
        };
        self.enter_roam();
        Step::Play(track)
    }

    /// Adds the songs from a response; `None` if the request failed. Also accepts
    /// songs before roaming has started, because a page can load the first ones
    /// in advance.
    pub fn restock(&mut self, answer: Option<Vec<Pick>>, now: i64) -> Step {
        let answer = answer.map(|picks| {
            let given = picks.len();
            let mut songs = Vec::with_capacity(given);
            for pick in picks {
                if self.judge((&pick).into()).is_none() {
                    songs.push(Stopover {
                        track: Track::Song(pick.song),
                        alg: pick.alg,
                        source: None,
                        disliked: false,
                    });
                }
            }
            (given, songs)
        });
        if self.roam.stock(answer, now) {
            return Step::Restock;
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
        // Tracks added to the line in the meantime play first.
        if waiting == Waiting::Next
            && let Some(next) = self.next_in_line()
        {
            self.go_in_line(next, Left::Unheard);
            return Step::Play(next.track());
        }
        self.roam.resume(waiting, &self.blocked)
    }

    /// Dislikes the current song and skips to the next one. `goes` decides which
    /// of the upcoming songs are removed as well.
    pub fn dislike(&mut self, now: i64, goes: impl Fn(Track) -> bool) -> Step {
        let is_other = !self.roaming || self.line.current.is_some();
        if is_other || !self.roam.press(now, false) {
            return Step::Stay;
        }
        self.failures = 0;
        self.roam.dislike(goes);
        self.advance(Left::Unheard).unwrap_or(Step::Stay)
    }

    /// Allows a disliked song to be played again. Returns to it if roaming is
    /// still active and still has the song.
    pub fn undo_dislike(&mut self, track: Track) -> Step {
        match self.roam.undo_dislike(track) {
            Some(at) if self.roaming => {
                self.line.current = None;
                self.roam.go_back(at);
                Step::Play(track)
            }
            _ => Step::Stay,
        }
    }

    /// Sets whether a roaming song repeats when it ends. Independent of the play
    /// modes, which do not apply to roaming.
    pub fn set_roam_repeat(&mut self, repeat: bool) {
        self.roam.set_repeat(repeat);
    }

    /// Drops songs that the service chose too long ago. Call this after loading a
    /// saved queue.
    pub(crate) fn expire_roam(&mut self, now: i64) {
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

    /// The current position of the list or of roaming. While a track from the
    /// line is playing, the list is between two tracks.
    fn stands_at(&self) -> Option<Track> {
        if self.roaming {
            self.roam.track()
        } else {
            self.lineup.current()
        }
    }

    fn next_in_line(&self) -> Option<Spot> {
        let next = self.line.upcoming(&self.blocked).next();
        next.map(Added::spot)
    }

    /// The order in which the lineup is actually played.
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

    /// Whether the current track repeats when it ends. Episodes never do, because
    /// the mode button is not available while one is playing.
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

    /// The current track, if the list repeats and contains no other playable one.
    fn wraps_to_itself(&self) -> Option<Track> {
        self.lineup
            .current()
            .filter(|track| self.flow() != Order::Sequence && !self.blocked.contains_key(track))
    }

    /// Returns why a track cannot be added, if so. Also updates the stored
    /// playability and podcast.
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

    /// Filters out tracks that cannot be added, duplicates and tracks in `seen`.
    fn admit(
        &mut self,
        tracks: impl IntoIterator<Item = Candidate>,
        mut seen: HashSet<Track>,
    ) -> Vec<Track> {
        let tracks = tracks.into_iter();
        let good = tracks
            .filter(|candidate| self.judge(*candidate).is_none() && seen.insert(candidate.track));
        good.map(|candidate| candidate.track).collect()
    }

    /// Creates entries for the line, without the tracks that cannot be added.
    fn added(&mut self, tracks: impl IntoIterator<Item = Candidate>, source: Source) -> Vec<Added> {
        let source = Arc::new(source);
        let mut added = Vec::new();
        for candidate in tracks {
            if self.judge(candidate).is_none() {
                let number = self.line.number();
                added.push(Added::new(number, candidate.track, source.clone()));
            }
        }
        added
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
            number: self.next_number(),
            source: Some(source),
            episodes: list.first().copied().is_some_and(is_episode),
            list,
            ..Lineup::default()
        };
        self.lineup.go(first);
        let flow = self.flow();
        self.lineup.start_round(flow, &mut self.rng);
        self.settle();
        Step::Play(first)
    }

    fn next_number(&mut self) -> u32 {
        self.lists += 1;
        self.lists
    }

    /// `None` if there is no next track.
    fn advance(&mut self, left: Left) -> Option<Step> {
        let (is_last, at) = (self.is_last(), self.lineup.at);
        let step = self.go_on(left)?;
        match self.lineup.round {
            Round::First if is_last => self.lineup.complete(),
            Round::Before if self.lineup.at < at => self.lineup.round = Round::First,
            _ => {}
        }
        Some(step)
    }

    fn go_on(&mut self, left: Left) -> Option<Step> {
        if let Some(next) = self.next_in_line() {
            self.go_in_line(next, left);
            return Some(Step::Play(next.track()));
        }
        if self.roaming {
            self.line.current = None;
            return Some(self.roam.advance(&self.blocked));
        }
        let track = match self.next_track() {
            Some(track) => {
                self.go(track, left);
                track
            }
            None => self.wraps_to_itself().filter(|_| left == Left::Heard)?,
        };
        Some(Step::Play(track))
    }

    /// Goes to a track of the list.
    fn go(&mut self, track: Track, left: Left) {
        if self.lineup.current() != Some(track) {
            self.leave(left);
        }
        self.lineup.go(track);
        self.settle();
    }

    /// Goes to a track in the line.
    fn go_in_line(&mut self, to: Spot, left: Left) {
        self.leave(left);
        self.line.current = self.line.take(to);
        if self.roaming {
            self.roam.is_helped_out();
        } else {
            self.lineup.leave();
        }
        self.settle();
    }

    fn leave(&mut self, left: Left) {
        let added = self.line.current.take().map(Past::Line);
        let past = added.or_else(|| self.lineup.current().map(Past::List));
        // Roaming has no "previous".
        if let Some(past) = past.filter(|_| left == Left::Heard && !self.roaming) {
            if self.past.len() >= PAST {
                self.past.pop_front();
            }
            self.past.push_back(past);
        }
    }

    /// Must be called after every change, so that the next track is always known.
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
        let played = self.past.iter().filter_map(|past| match past {
            Past::List(_) => None,
            Past::Line(added) => Some(added.number),
        });
        self.line.repair(played);
        if !self.roaming {
            if self.line.current.is_some() {
                self.lineup.leave();
            } else if self.lineup.next.take().is_some() {
                self.lineup.at = self.lineup.at.min(self.lineup.list.len().saturating_sub(1));
            }
        }
        if self.track().is_none()
            && let Some(next) = self.next_in_line()
        {
            self.go_in_line(next, Left::Unheard);
        }
        self.settle();
    }
}

fn is_episode(track: Track) -> bool {
    matches!(track, Track::Episode(_))
}
