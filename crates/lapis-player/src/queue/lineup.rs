use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, PlayMode, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Source, line::Added, save};

/// Tracks in a queue that turned out not to play.
pub(super) type Blocked = HashMap<Track, Block>;

/// The play modes that are only an order to go through the list in. The
/// heartbeat mode is another list instead.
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

/// What sets a track apart from the others in its list. Most have none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Note {
    /// Set on the tracks the user added, and only on them.
    pub source: Option<Arc<Source>>,
    pub recommended: bool,
    pub alg: Option<Arc<str>>,
}

/// A list being played, and the place in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Lineup {
    pub source: Option<Arc<Source>>,
    /// Started as a list of episodes: play modes do not apply to it.
    pub episodes: bool,
    /// Started without picking a track.
    #[serde(default)]
    pub whole: bool,
    /// The source as it was when it was started, also what could not play or
    /// was taken out since. Empty if the user put `list` together.
    #[serde(default)]
    pub origin: Arc<[Track]>,
    /// In the order of the source, whatever the play mode.
    pub list: Vec<Track>,
    /// The current track in `list`. Means nothing while that is empty, or while
    /// `next` is set.
    pub at: usize,
    /// Set while something else plays that the user put in between: where in
    /// `list` it goes on then.
    #[serde(default)]
    pub next: Option<usize>,
    /// Only when shuffled: what is left of this round, in the order it will
    /// play. Never holds the current track.
    pub rest: VecDeque<Track>,
    #[serde(with = "save::pairs")]
    pub notes: HashMap<Track, Note>,
}

impl Lineup {
    /// `None` as well while something else plays.
    pub fn current(&self) -> Option<Track> {
        if self.next.is_some() {
            return None;
        }
        self.list.get(self.at).copied()
    }

    /// Which track of the source the current one is, and how many there are.
    pub fn place(&self) -> Option<(u32, u32)> {
        let current = self.current()?;
        let note = self.notes.get(&current);
        if note.is_some_and(|note| note.source.is_some()) {
            return None;
        }
        let at = self.origin.iter().position(|track| *track == current)?;
        Some((at.try_into().ok()?, self.origin.len().try_into().ok()?))
    }

    /// Something else plays. The current track has had its turn.
    pub fn leave(&mut self) {
        let after = (self.at + 1).min(self.list.len());
        self.next.get_or_insert(after);
    }

    /// The same, but the current track comes again after that.
    pub fn step_aside(&mut self, order: Order) {
        if let Some(current) = self.current() {
            self.next = Some(self.at);
            if order == Order::Shuffle {
                self.rest.push_front(current);
            }
        }
    }

    /// The list in two parts: what comes before the place it stands at, and
    /// after.
    fn halves(&self) -> (&[Track], &[Track]) {
        let (until, from) = match self.next {
            Some(next) => (next, next),
            None => (self.at, self.at + 1),
        };
        let before = self.list.get(..until).unwrap_or_default();
        (before, self.list.get(from..).unwrap_or_default())
    }

    /// What comes after the place it stands at in the list.
    pub fn ahead(&self) -> &[Track] {
        self.halves().1
    }

    pub fn entry(&self, track: Track) -> Entry<'_> {
        let note = self.notes.get(&track);
        let source = note.and_then(|note| note.source.as_deref());
        let source = source.or(self.source.as_deref());
        Entry {
            track,
            source,
            recommended: note.is_some_and(|note| note.recommended),
            alg: note.and_then(|note| note.alg.as_ref()),
            whole_list: self.whole && note.is_none_or(|note| note.source.is_none()),
            podcast: source.and_then(|source| source.podcast(track)),
        }
    }

    /// One of the tracks as one the user puts in line.
    pub fn added(&self, track: Track) -> Option<Added> {
        let note = self.notes.get(&track).cloned().unwrap_or_default();
        Some(Added {
            track,
            source: note.source.or_else(|| self.source.clone())?,
            recommended: note.recommended,
            alg: note.alg,
        })
    }

    /// What plays after the current track, the current one left out.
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

    /// The nearest track before the current one in the list, from the other end
    /// if the list goes round.
    pub fn before(&self, wraps: bool, blocked: &Blocked) -> Option<Track> {
        let (before, after) = self.halves();
        let wrapped = if wraps { after } else { &[] };
        let before = before.iter().rev();
        before
            .chain(wrapped.iter().rev())
            .copied()
            .find(|track| !blocked.contains_key(track))
    }

    /// Makes a track the current one. What was to play before it still will
    /// when shuffled: a round leaves nothing out.
    pub fn go(&mut self, track: Track) {
        if let Some(at) = self.position(track) {
            self.at = at;
            self.next = None;
            if let Some(at) = self.rest.iter().position(|other| *other == track) {
                self.rest.remove(at);
            }
        }
    }

    /// Draws a new round once this one has nothing left to play. That is while
    /// its last track plays, so that what comes next is known before it does.
    pub fn draw(&mut self, blocked: &Blocked, rng: &mut Rng) {
        let plays = |track: &Track| !blocked.contains_key(track);
        if self.rest.iter().any(plays) {
            return;
        }
        let current = self.current();
        let others = self.list.iter().filter(|track| Some(**track) != current);
        self.rest.clear();
        if others.clone().any(plays) {
            self.rest.extend(others);
            rng.shuffle(self.rest.make_contiguous());
        }
    }

    /// Puts tracks right behind the current one, or at the end. Ones that are
    /// already in the list move. The current track must not be among them.
    pub fn add(&mut self, tracks: Vec<(Track, Note)>, next: bool, order: Order) {
        let moved: HashSet<_> = tracks.iter().map(|(track, _)| *track).collect();
        self.take_out(&moved);
        let new = tracks.iter().map(|(track, _)| *track);
        let end = self.list.len();
        let behind = self.next.unwrap_or(self.at + 1);
        let at = if next { behind.min(end) } else { end };
        self.list.splice(at..at, new.clone());
        if order == Order::Shuffle {
            if next {
                new.rev().for_each(|track| self.rest.push_front(track));
            } else {
                self.rest.extend(new);
            }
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
        self.rest.retain(stays);
        self.notes.retain(|track, _| stays(track));
    }

    /// Moves one of the upcoming tracks to a place among them, counted without
    /// the track itself.
    pub fn shift(&mut self, track: Track, to: usize, order: Order, blocked: &Blocked) {
        if !self.upcoming(order, blocked).any(|other| other == track) {
            return;
        }
        // Going by the track in front of it leaves nothing to tell apart: the
        // place may be past the end of the list, or next to a blocked track.
        let front = self
            .upcoming(order, blocked)
            .filter(|other| *other != track)
            .take(to)
            .last();
        if order == Order::Shuffle {
            self.rest.retain(|other| *other != track);
            let at = front.and_then(|front| self.rest.iter().position(|other| *other == front));
            self.rest.insert(at.map_or(0, |at| at + 1), track);
            return;
        }
        let Some(from) = self.position(track) else {
            return;
        };
        self.list.remove(from);
        // Taken as the place of the current track, or the one it goes on at.
        let mut stands = self.next.unwrap_or(self.at);
        stands -= usize::from(from < stands);
        let first = stands + usize::from(self.next.is_none());
        let behind = front.and_then(|front| self.position(front));
        let to = behind.map_or(first.min(self.list.len()), |at| at + 1);
        self.list.insert(to, track);
        // Behind the last one of a round it is at the end of that, not at the
        // beginning of the next.
        if behind.is_some() && to <= stands {
            stands += 1;
        }
        match &mut self.next {
            Some(next) => *next = stands,
            None => self.at = stands,
        }
    }

    /// Puts another track in the place of one. The new one leaves the place it
    /// had, unless it is the one playing: then only the old one goes.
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
        // The new one is not what was recommended, but as much the user's wish
        // as the old one was.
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
        self.notes.retain(|track, _| Some(*track) == current);
    }

    pub fn position(&self, track: Track) -> Option<usize> {
        self.list.iter().position(|other| *other == track)
    }

    /// Makes a saved lineup consistent, whatever happened to the file.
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
        self.rest.retain(|track| seen.remove(track));
    }
}
