use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use lapis_model::Track;
use serde::{Deserialize, Serialize};

use super::{
    Entry, Source,
    lineup::{Blocked, Note},
};

/// A track the user added to the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Added {
    pub track: Track,
    pub source: Arc<Source>,
    pub recommended: bool,
    pub alg: Option<Arc<str>>,
}

impl Added {
    pub fn new(track: Track, source: Arc<Source>) -> Self {
        Self {
            track,
            source,
            recommended: false,
            alg: None,
        }
    }

    pub fn entry(&self) -> Entry<'_> {
        Entry {
            track: self.track,
            source: Some(&self.source),
            recommended: self.recommended,
            alg: self.alg.as_ref(),
            whole_list: false,
            picked: None,
            podcast: self.source.podcast(self.track),
        }
    }

    pub fn into_note(self) -> Note {
        Note {
            source: Some(self.source),
            recommended: self.recommended,
            alg: self.alg,
        }
    }
}

/// The tracks the user added individually. Each plays once, before the list or
/// roaming continues.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Line {
    /// The current track, if it came from the line.
    pub current: Option<Added>,
    /// Contains no duplicates.
    pub waiting: VecDeque<Added>,
}

impl Line {
    /// The waiting tracks, without the blocked ones.
    pub fn upcoming<'a>(&'a self, blocked: &'a Blocked) -> impl Iterator<Item = &'a Added> {
        let waiting = self.waiting.iter();
        waiting.filter(|added| !blocked.contains_key(&added.track))
    }

    pub fn find(&self, track: Track) -> Option<&Added> {
        self.waiting.iter().find(|added| added.track == track)
    }

    pub fn take(&mut self, track: Track) -> Option<Added> {
        let at = self.waiting.iter().position(|added| added.track == track)?;
        self.waiting.remove(at)
    }

    /// Removes the tracks before a waiting track, so that it becomes the first.
    pub fn skip_to(&mut self, track: Track) {
        let at = self.waiting.iter().position(|added| added.track == track);
        self.waiting.drain(..at.unwrap_or(0));
    }

    pub fn take_out(&mut self, tracks: &HashSet<Track>) {
        self.waiting.retain(|added| !tracks.contains(&added.track));
    }

    /// Inserts a track at index `to` of the playable tracks. If it is already
    /// waiting, it is moved.
    pub fn insert(&mut self, new: Added, to: usize, blocked: &Blocked) {
        self.take(new.track);
        let front = self.upcoming(blocked).take(to).last();
        let front = front.map(|front| front.track);
        let at = self
            .waiting
            .iter()
            .position(|added| Some(added.track) == front);
        self.waiting.insert(at.map_or(0, |at| at + 1), new);
    }

    /// Removes duplicates, in case the saved file was damaged.
    pub fn repair(&mut self) {
        let mut seen = HashSet::new();
        self.waiting.retain(|added| seen.insert(added.track));
    }

    /// Replaces a track, like [`Lineup::replace`](super::Lineup::replace).
    pub fn replace(&mut self, old: Track, new: Track) {
        let waits = self.find(old).is_some();
        if waits && old != new {
            self.take(new);
        }
        let all = self.current.iter_mut().chain(&mut self.waiting);
        for added in all.filter(|added| added.track == old) {
            *added = Added::new(new, added.source.clone());
        }
    }
}
