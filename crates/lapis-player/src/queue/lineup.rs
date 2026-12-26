use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::{Block, PlayMode, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Source, line::Added, save};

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
    /// order. Never contains the current track.
    pub rest: VecDeque<Track>,
    #[serde(with = "save::pairs")]
    pub notes: HashMap<Track, Note>,
}

impl Lineup {
    /// Also `None` while a track from the line is playing.
    pub fn current(&self) -> Option<Track> {
        if self.next.is_some() {
            return None;
        }
        self.list.get(self.at).copied()
    }

    /// The index of the current track in the source, and the length of the
    /// source.
    pub fn place(&self) -> Option<(u32, u32)> {
        let current = self.current()?;
        let note = self.notes.get(&current);
        if note.is_some_and(|note| note.source.is_some()) {
            return None;
        }
        let at = self.origin.iter().position(|track| *track == current)?;
        Some((at.try_into().ok()?, self.origin.len().try_into().ok()?))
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
    fn halves(&self) -> (&[Track], &[Track]) {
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

    /// Converts a track of the list into one for the line.
    pub fn added(&self, track: Track) -> Option<Added> {
        let note = self.notes.get(&track).cloned().unwrap_or_default();
        Some(Added {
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
                self.rest.remove(at);
            }
        }
    }

    /// Starts a new shuffle round when nothing playable is left in this one. That
    /// happens while its last track is playing, so that the next track is already
    /// known.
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
        self.rest.retain(stays);
        self.notes.retain(|track, _| stays(track));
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
            self.rest.retain(|other| *other != track);
            let at = front.and_then(|front| self.rest.iter().position(|other| *other == front));
            self.rest.insert(at.map_or(0, |at| at + 1), track);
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
        self.rest.retain(|track| seen.remove(track));
    }
}
