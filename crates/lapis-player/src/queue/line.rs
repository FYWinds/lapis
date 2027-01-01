use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

use lapis_model::Track;
use serde::{Deserialize, Serialize};

use super::{
    Entry, Source, Spot,
    lineup::{Blocked, Note},
};

/// A track the user added to the line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Added {
    /// Tells apart entries with the same track, see [`Line::number`]. 0 in files
    /// of earlier versions.
    #[serde(default)]
    pub number: u64,
    pub track: Track,
    pub source: Arc<Source>,
    pub recommended: bool,
    pub alg: Option<Arc<str>>,
}

impl Added {
    pub fn new(number: u64, track: Track, source: Arc<Source>) -> Self {
        Self {
            number,
            track,
            source,
            recommended: false,
            alg: None,
        }
    }

    pub fn spot(&self) -> Spot {
        Spot::Line(self.track, self.number)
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
    /// The same track can wait more than once.
    pub waiting: VecDeque<Added>,
    /// The last number given to an entry.
    #[serde(default)]
    pub last: u64,
}

impl Line {
    /// Returns a number that no other entry has, including those in queues that
    /// this one has replaced.
    pub fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }

    /// The waiting tracks, without the blocked ones.
    pub fn upcoming<'a>(&'a self, blocked: &'a Blocked) -> impl Iterator<Item = &'a Added> {
        let waiting = self.waiting.iter();
        waiting.filter(|added| !blocked.contains_key(&added.track))
    }

    /// The first waiting entry with this track.
    pub fn find(&self, track: Track) -> Option<&Added> {
        self.waiting.iter().find(|added| added.track == track)
    }

    fn position(&self, spot: Spot) -> Option<usize> {
        self.waiting.iter().position(|added| added.spot() == spot)
    }

    pub fn take(&mut self, spot: Spot) -> Option<Added> {
        self.waiting.remove(self.position(spot)?)
    }

    /// Removes the tracks before a waiting one, so that it becomes the first.
    pub fn skip_to(&mut self, spot: Spot) {
        let at = self.position(spot);
        self.waiting.drain(..at.unwrap_or(0));
    }

    pub fn take_out(&mut self, spots: &HashSet<Spot>) {
        self.waiting.retain(|added| !spots.contains(&added.spot()));
    }

    /// Inserts an entry at index `to` of the playable tracks. If it is already
    /// waiting, it is moved.
    pub fn insert(&mut self, new: Added, to: usize, blocked: &Blocked) {
        self.take(new.spot());
        let front = self.upcoming(blocked).take(to).last().map(Added::spot);
        let at = front.and_then(|front| self.position(front));
        self.waiting.insert(at.map_or(0, |at| at + 1), new);
    }

    /// Makes sure that the numbers of the waiting entries are unique. They are
    /// not in files of earlier versions and in damaged ones. `past` has the
    /// numbers of entries that were played.
    pub fn repair(&mut self, past: impl Iterator<Item = u64>) {
        let all = self.current.iter().chain(&self.waiting);
        let used = all.map(|added| added.number).chain(past).max();
        self.last = self.last.max(used.unwrap_or(0));
        let mut seen = HashSet::from([0]);
        for added in &mut self.waiting {
            if !seen.insert(added.number) {
                self.last += 1;
                added.number = self.last;
            }
        }
    }

    /// Replaces all entries with a track.
    pub fn replace(&mut self, old: Track, new: Track) {
        let all = self.current.iter_mut().chain(&mut self.waiting);
        for added in all.filter(|added| added.track == old) {
            *added = Added::new(added.number, new, added.source.clone());
        }
    }
}
