use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, PlayMode, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Place, Source, line::Added, save};

/// Tracks in a queue that cannot be played, with the reason.
pub(super) type Blocked = HashMap<Track, Block>;

/// The play modes that only determine the order of the list. Heartbeat mode uses
/// a separate list instead.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Order {
    Sequence,
    #[default]
    LoopAll,
    LoopOne,
    Shuffle,
}

impl Order {
    pub fn of(mode: PlayMode) -> Option<Self> {
        match mode {
            PlayMode::Sequence => Some(Self::Sequence),
            PlayMode::LoopAll => Some(Self::LoopAll),
            PlayMode::LoopOne => Some(Self::LoopOne),
            PlayMode::Shuffle => Some(Self::Shuffle),
            PlayMode::Heartbeat => None,
        }
    }

    pub fn mode(self) -> PlayMode {
        match self {
            Self::Sequence => PlayMode::Sequence,
            Self::LoopAll => PlayMode::LoopAll,
            Self::LoopOne => PlayMode::LoopOne,
            Self::Shuffle => PlayMode::Shuffle,
        }
    }
}

/// Properties of a track that differ from the rest of its list. Most tracks have
/// none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Note {
    /// Only set for tracks the user added.
    pub source: Option<Arc<Source>>,
    pub recommended: bool,
    pub alg: Option<Arc<str>>,
}

/// The progress since the list was started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Round {
    #[default]
    First,
    /// "Previous" led from the beginning of the list to its end. Reaching the
    /// beginning again does not complete a round.
    Before,
    /// The list was played to its end at least once.
    Over,
}

/// The part of a shuffled list whose order was just drawn, see
/// [`Queue::arrange`](super::Queue::arrange).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Drawn {
    #[default]
    Nothing,
    /// All of `rest`.
    Rest,
    /// The current track as well.
    All,
}

/// The list being played, and the position in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lineup {
    pub source: Option<Arc<Source>>,
    /// Started as a list of episodes. Play modes do not apply.
    pub episodes: bool,
    /// Started without picking a track.
    #[serde(default)]
    pub whole: bool,
    /// The track the user picked when starting the list.
    #[serde(default)]
    pub picked: Option<Track>,
    /// The original list when it was started, including tracks that cannot be
    /// played or have since been removed. Empty if the user built `list`.
    #[serde(default)]
    pub origin: Arc<[Track]>,
    /// In the order of the source, regardless of the play mode.
    pub list: Vec<Track>,
    /// The index of the current track in `list`. Not valid if `list` is empty or
    /// `next` is set.
    pub at: usize,
    /// Set while a track from the line is playing: the index in `list` where
    /// playback continues afterwards.
    #[serde(default)]
    pub next: Option<usize>,
    /// Only used when shuffled: the remaining tracks of this round in playback
    /// order, followed by those of the next round once that has been drawn. Never
    /// contains the current track.
    pub rest: VecDeque<Track>,
    /// How many tracks at the end of `rest` belong to the next round.
    #[serde(default)]
    pub later: usize,
    #[serde(default)]
    pub drawn: Drawn,
    /// The number of the current shuffle round. Also increases when the play mode
    /// changes.
    #[serde(default)]
    pub turn: u32,
    /// Tracks in `rest` that returned to a random place, see
    /// [`Queue::arrange`](super::Queue::arrange).
    #[serde(skip)]
    pub returned: Vec<Track>,
    #[serde(default)]
    pub round: Round,
    /// The `turn` in which `round` became [`Round::Over`].
    #[serde(default)]
    pub completed: u32,
    /// Tells apart the lists that were started in a queue.
    #[serde(default)]
    pub number: u32,
    /// How many tracks the user has added, moved or removed since the list was
    /// started, including those in the line.
    #[serde(default)]
    pub edits: usize,
    /// The list was played for more than a moment. Assumed for lists saved by
    /// versions that did not record it.
    #[serde(default = "yes")]
    pub is_heard: bool,
    #[serde(with = "save::pairs")]
    pub notes: HashMap<Track, Note>,
}

fn yes() -> bool {
    true
}

impl Lineup {
    /// Also `None` while a track from the line is playing.
    pub fn current(&self) -> Option<Track> {
        if self.next.is_some() {
            return None;
        }
        self.list.get(self.at).copied()
    }

    /// See [`Queue::place`](super::Queue::place).
    pub fn place(&self, order: Order, blocked: &Blocked) -> Option<Place> {
        let current = self.current().filter(|track| !self.is_added(track))?;
        let at = self.origin.iter().position(|track| *track == current)?;
        let shuffled = order == Order::Shuffle;
        let (index, count) = if shuffled {
            let counts = |track: &&Track| {
                **track == current || !self.is_added(track) && !blocked.contains_key(track)
            };
            let count = self.list.iter().filter(counts).count();
            (count - self.due().filter(counts).count() - 1, count)
        } else {
            (at, self.origin.len())
        };
        Some(Place {
            index: index.try_into().ok()?,
            count: count.try_into().ok()?,
            shuffled,
        })
    }

    /// The number of playable tracks after the current one in this round, and in
    /// the whole list. The current track always counts as playable.
    pub fn counts(&self, order: Order, blocked: &Blocked) -> (usize, usize) {
        let current = self.current();
        let plays = |track: &&Track| Some(**track) == current || !blocked.contains_key(track);
        let ahead = match order {
            Order::Shuffle => self.due().filter(plays).count(),
            _ => self.ahead().iter().filter(plays).count(),
        };
        (ahead, self.list.iter().filter(plays).count())
    }

    /// Whether the user added the track to the list.
    pub fn is_added(&self, track: &Track) -> bool {
        let note = self.notes.get(track);
        note.is_some_and(|note| note.source.is_some())
    }

    /// The number of tracks in `rest` that belong to the current round.
    pub fn due_count(&self) -> usize {
        self.rest.len() - self.later
    }

    pub fn due(&self) -> impl Iterator<Item = &Track> {
        self.rest.iter().take(self.due_count())
    }

    /// Whether no playable track is left in this round after the current one.
    /// Tracks the user added do not count.
    pub fn is_last(&self, order: Order, blocked: &Blocked) -> bool {
        let counts = |track: &Track| !self.is_added(track) && !blocked.contains_key(track);
        match order {
            Order::Shuffle => !self.due().any(counts),
            _ => !self.ahead().iter().any(counts),
        }
    }

    /// Called when a track from the line starts and the current one is done.
    pub fn leave(&mut self) {
        let after = (self.at + 1).min(self.list.len());
        self.next.get_or_insert(after);
    }

    /// Like [`leave`](Self::leave), but the current track plays again afterwards.
    pub fn step_aside(&mut self, order: Order) {
        if let Some(current) = self.current() {
            self.next = Some(self.at);
            if order == Order::Shuffle {
                self.rest.push_front(current);
            }
        }
    }

    /// The parts of the list before and after the current position.
    pub fn halves(&self) -> (&[Track], &[Track]) {
        let (until, from) = match self.next {
            Some(next) => (next, next),
            None => (self.at, self.at + 1),
        };
        let before = self.list.get(..until).unwrap_or_default();
        (before, self.list.get(from..).unwrap_or_default())
    }

    /// The part of the list after the current position.
    pub fn ahead(&self) -> &[Track] {
        self.halves().1
    }

    pub fn entry(&self, track: Track) -> Entry<'_> {
        let note = self.notes.get(&track);
        let added_from = note.and_then(|note| note.source.as_deref());
        let source = added_from.or(self.source.as_deref());
        Entry {
            track,
            source,
            recommended: note.is_some_and(|note| note.recommended),
            alg: note.and_then(|note| note.alg.as_ref()),
            whole_list: self.whole && added_from.is_none(),
            picked: self.picked.filter(|_| added_from.is_none()),
            podcast: source.and_then(|source| source.podcast(track)),
        }
    }

    /// Converts a track of the list into an entry for the line.
    pub fn added(&self, track: Track, number: u64) -> Option<Added> {
        let note = self.notes.get(&track).cloned().unwrap_or_default();
        Some(Added {
            number,
            track,
            source: note.source.or_else(|| self.source.clone())?,
            recommended: note.recommended,
            alg: note.alg,
        })
    }

    /// The tracks that play after the current one, without the current one.
    pub fn upcoming<'a>(
        &'a self,
        order: Order,
        blocked: &'a Blocked,
    ) -> impl Iterator<Item = Track> + 'a {
        let (before, after) = self.halves();
        let (first, then) = match order {
            Order::Sequence => (after, [].as_slice()),
            Order::LoopAll | Order::LoopOne => (after, before),
            Order::Shuffle => self.rest.as_slices(),
        };
        first
            .iter()
            .chain(then)
            .copied()
            .filter(|track| !blocked.contains_key(track))
    }

    /// The nearest playable track before the current one in the list. Continues
    /// from the end of the list if `wraps` is set.
    pub fn before(&self, wraps: bool, blocked: &Blocked) -> Option<Track> {
        let (before, after) = self.halves();
        let wrapped = if wraps { after } else { &[] };
        let before = before.iter().rev();
        before
            .chain(wrapped.iter().rev())
            .copied()
            .find(|track| !blocked.contains_key(track))
    }

    /// Makes a track the current one. When shuffled, the tracks that were due
    /// before it still play later in the round.
    pub fn go(&mut self, track: Track) {
        if let Some(at) = self.position(track) {
            self.at = at;
            self.next = None;
            if let Some(at) = self.rest.iter().position(|other| *other == track) {
                let due = self.due_count();
                self.rest.remove(at);
                if due == 0 {
                    // The next round has started.
                    self.later = 0;
                    self.complete();
                    self.turn += 1;
                } else if at >= due {
                    self.later -= 1;
                }
            }
        }
    }

    /// Records that the list was played to its end.
    pub fn complete(&mut self) {
        if self.round != Round::Over {
            self.round = Round::Over;
            self.completed = self.turn;
        }
    }

    /// Starts a new round with the current track.
    pub fn start_round(&mut self, order: Order, rng: &mut Rng) {
        self.turn += 1;
        self.shuffle(order, rng);
    }

    fn shuffle(&mut self, order: Order, rng: &mut Rng) {
        self.rest.clear();
        self.later = 0;
        if order == Order::Shuffle {
            let current = self.current();
            let others = self.list.iter().filter(|track| Some(**track) != current);
            self.rest.extend(others);
            rng.shuffle(self.rest.make_contiguous());
            self.drawn = Drawn::Rest;
        }
    }

    /// Draws the next shuffle round when nothing playable is left in this one.
    /// That happens while its last track is playing, so that the next track is
    /// already known.
    pub fn draw(&mut self, blocked: &Blocked, rng: &mut Rng) {
        let plays = |track: &Track| !blocked.contains_key(track);
        let current = self.current();
        let mut others = self.list.iter().filter(|track| Some(**track) != current);
        if !self.rest.iter().any(plays) && others.any(plays) {
            self.shuffle(Order::Shuffle, rng);
            self.later = self.rest.len();
        }
    }

    /// Inserts tracks right after the current one. Tracks that are already in the
    /// list are moved. The current track must not be among them.
    pub fn add(&mut self, tracks: Vec<(Track, Note)>, order: Order) {
        let moved: HashSet<_> = tracks.iter().map(|(track, _)| *track).collect();
        self.take_out(&moved);
        let new = tracks.iter().map(|(track, _)| *track);
        let at = self.next.unwrap_or(self.at + 1).min(self.list.len());
        self.list.splice(at..at, new.clone());
        if order == Order::Shuffle {
            new.rev().for_each(|track| self.rest.push_front(track));
        }
        self.notes.extend(tracks);
    }

    /// The current track must not be among them.
    pub fn take_out(&mut self, tracks: &HashSet<Track>) {
        let stays = |track: &Track| !tracks.contains(track);
        let left = |until: usize| {
            let before = self.list.iter().take(until);
            before.filter(|track| stays(track)).count()
        };
        (self.at, self.next) = (left(self.at), self.next.map(left));
        self.list.retain(stays);
        self.retain_rest(stays);
        self.notes.retain(|track, _| stays(track));
    }

    fn retain_rest(&mut self, mut stays: impl FnMut(&Track) -> bool) {
        let due = self.due_count();
        let mut at = 0;
        self.rest.retain(|track| {
            let stays = stays(track);
            if !stays && at >= due {
                self.later -= 1;
            }
            at += 1;
            stays
        });
    }

    /// Moves an upcoming track to an index among the upcoming tracks, not
    /// counting the track itself.
    pub fn shift(&mut self, track: Track, to: usize, order: Order, blocked: &Blocked) {
        if !self.upcoming(order, blocked).any(|other| other == track) {
            return;
        }
        // Use the preceding track as the anchor. That also works if the index is
        // past the end of the list or next to a blocked track.
        let front = self
            .upcoming(order, blocked)
            .filter(|other| *other != track)
            .take(to)
            .last();
        if order == Order::Shuffle {
            let before = self.later;
            self.retain_rest(|other| *other != track);
            let was_later = self.later < before;
            let at = front.and_then(|front| self.rest.iter().position(|other| *other == front));
            let (to, due) = (at.map_or(0, |at| at + 1), self.due_count());
            self.rest.insert(to, track);
            // Between two rounds, the track stays in the one it was in.
            if to > due || to == due && was_later {
                self.later += 1;
            }
            return;
        }
        let Some(from) = self.position(track) else {
            return;
        };
        self.list.remove(from);
        // The index of the current track, or the one where playback continues.
        let mut stands = self.next.unwrap_or(self.at);
        stands -= usize::from(from < stands);
        let first = stands + usize::from(self.next.is_none());
        let behind = front.and_then(|front| self.position(front));
        let to = behind.map_or(first.min(self.list.len()), |at| at + 1);
        self.list.insert(to, track);
        // After the last track of a round, insert at the end of that round
        // instead of at the start of the next one.
        if behind.is_some() && to <= stands {
            stands += 1;
        }
        match &mut self.next {
            Some(next) => *next = stands,
            None => self.at = stands,
        }
    }

    /// Replaces a track. If the new one is already in the list, it is moved. If
    /// it is the current track, only the old one is removed.
    pub fn replace(&mut self, old: Track, new: Track) {
        if old == new || self.position(old).is_none() {
            return;
        }
        if self.current() == Some(new) {
            return self.take_out(&HashSet::from([old]));
        }
        if let Some(at) = self.origin.iter().position(|track| *track == old) {
            Arc::make_mut(&mut self.origin)[at] = new;
        }
        let mut note = self.notes.remove(&new).unwrap_or_default();
        self.take_out(&HashSet::from([new]));
        for track in self.list.iter_mut().chain(&mut self.rest) {
            if *track == old {
                *track = new;
            }
        }
        // The new track is not a recommendation, but if the user added the old
        // one, the new one counts as added by the user too.
        let old = self.notes.remove(&old).and_then(|note| note.source);
        note.source = note.source.or(old);
        if note != Note::default() {
            self.notes.insert(new, note);
        }
    }

    pub fn keep_current(&mut self) {
        let current = self.current();
        self.list.retain(|track| Some(*track) == current);
        self.at = 0;
        self.next = self.next.map(|_| 0);
        self.rest.clear();
        self.later = 0;
        self.notes.retain(|track, _| Some(*track) == current);
    }

    pub fn position(&self, track: Track) -> Option<usize> {
        self.list.iter().position(|other| *other == track)
    }

    /// Restores consistency, in case the saved file was damaged.
    pub fn repair(&mut self) {
        let current = self.list.get(self.at).copied();
        let mut seen = HashSet::with_capacity(self.list.len());
        let before = self.list.iter().take(self.next.unwrap_or(0));
        let next = before.copied().collect::<HashSet<_>>().len();
        self.next = self.next.map(|_| next);
        self.list.retain(|track| seen.insert(*track));
        self.at = current
            .and_then(|current| self.position(current))
            .unwrap_or(0);
        self.notes.retain(|track, _| seen.contains(track));
        if let Some(current) = self.current() {
            seen.remove(&current);
        }
        self.later = self.later.min(self.rest.len());
        self.retain_rest(|track| seen.remove(track));
    }
}
