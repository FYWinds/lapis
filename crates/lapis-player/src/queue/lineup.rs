use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, PlayMode, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Source, save};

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
    /// In the order of the source, whatever the play mode.
    pub list: Vec<Track>,
    /// The current track in `list`. Means nothing while that is empty.
    pub at: usize,
    /// Only when shuffled: what is left of this round, in the order it will
    /// play. Never holds the current track.
    pub rest: VecDeque<Track>,
    #[serde(with = "save::pairs")]
    pub notes: HashMap<Track, Note>,
}

impl Lineup {
    pub fn current(&self) -> Option<Track> {
        self.list.get(self.at).copied()
    }

    pub fn entry(&self, track: Track) -> Entry<'_> {
        let note = self.notes.get(&track);
        Entry {
            track,
            source: note
                .and_then(|note| note.source.as_deref())
                .or(self.source.as_deref()),
            recommended: note.is_some_and(|note| note.recommended),
            alg: note.and_then(|note| note.alg.as_ref()),
            whole_list: self.whole && note.is_none_or(|note| note.source.is_none()),
        }
    }

    /// What plays after the current track, the current one left out.
    pub fn upcoming<'a>(
        &'a self,
        order: Order,
        blocked: &'a Blocked,
    ) -> impl Iterator<Item = Track> + 'a {
        let after = self.list.get(self.at + 1..).unwrap_or_default();
        let (first, then) = match order {
            Order::Sequence => (after, [].as_slice()),
            Order::LoopAll | Order::LoopOne => (after, &self.list[..self.at]),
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
        let after = self.list.get(self.at + 1..).unwrap_or_default();
        let wrapped = if wraps { after } else { &[] };
        let before = self.list[..self.at].iter().rev();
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
        let at = if next { (self.at + 1).min(end) } else { end };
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
        self.at = self.list[..self.at].iter().filter(|t| stays(t)).count();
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
        let current = self.current();
        self.list.retain(|other| *other != track);
        let at = front.or(current).and_then(|front| self.position(front));
        self.list.insert(at.map_or(0, |at| at + 1), track);
        self.at = current
            .and_then(|current| self.position(current))
            .unwrap_or(0);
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
        self.rest.clear();
        self.notes.retain(|track, _| Some(*track) == current);
    }

    pub fn position(&self, track: Track) -> Option<usize> {
        self.list.iter().position(|other| *other == track)
    }

    /// Makes a saved lineup consistent, whatever happened to the file.
    pub fn repair(&mut self) {
        let current = self.current();
        let mut seen = HashSet::with_capacity(self.list.len());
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
