use std::{collections::HashSet, mem, sync::Arc};

use lapis_model::{SongId, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Source, Step, Stop, lineup::Blocked};

/// How many songs the service gives at a time.
const BATCH: usize = 3;
/// Going to one of the last two songs asks for more first.
const LOW: usize = 2;
/// How many songs behind the current one are kept.
const BEHIND: usize = 10;
/// Pressing again within this many milliseconds does not count.
const TOO_SOON: i64 = 250;
/// After this many milliseconds what the service had chosen is out of date.
const STALE: i64 = 2 * 60 * 60 * 1000;

/// Songs the service picks one after another, without an end. There is no way
/// back and no telling what comes. The place in it stays while something else
/// plays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roam {
    pub(super) songs: Vec<Stopover>,
    /// The current one in `songs`. Means nothing while that is empty.
    pub(super) at: usize,
    repeat: bool,
    #[serde(default)]
    like: Vec<SongId>,
    begun: bool,
    /// Milliseconds since the epoch.
    stocked_at: i64,
    #[serde(skip)]
    waiting: Option<Waiting>,
    /// The last answer was short and has been followed by another question.
    #[serde(skip)]
    asked_again: bool,
    #[serde(skip)]
    pressed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stopover {
    pub track: Track,
    pub alg: Option<Arc<str>>,
    /// Set on what the user put in between.
    pub source: Option<Arc<Source>>,
    /// It does not come up again, not even after going back to one before it.
    #[serde(skip)]
    pub disliked: bool,
}

/// What happens when more songs arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    /// Roaming starts; until then the other queue goes on.
    Start,
    /// Nothing: the current song plays already.
    Current,
    /// The next one plays, which there was none of.
    Next,
}

impl Roam {
    /// The song it stands at, whether or not roaming is what plays now.
    /// `None` before the first songs arrived.
    pub fn current(&self) -> Option<Entry<'_>> {
        self.songs.get(self.at).map(|song| Entry {
            track: song.track,
            source: song.source.as_deref(),
            recommended: false,
            alg: song.alg.as_ref(),
            whole_list: false,
            podcast: song
                .source
                .as_ref()
                .and_then(|source| source.podcast(song.track)),
        })
    }

    /// Whether anything of it was played: going on instead of starting.
    pub fn has_begun(&self) -> bool {
        self.begun
    }

    /// Whether the current song starts over when it ends.
    pub fn repeats(&self) -> bool {
        self.repeat
    }

    /// Whether more songs are on their way that something depends on. Pressing
    /// next does nothing then.
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Whether it waits for more songs without one to play.
    pub fn is_exhausted(&self) -> bool {
        self.waiting == Some(Waiting::Next)
    }

    /// The songs that all of it is to be like; empty for anything.
    pub fn like(&self) -> &[SongId] {
        &self.like
    }

    pub(super) fn set_repeat(&mut self, repeat: bool) {
        self.repeat = repeat;
    }

    pub(super) fn len(&self) -> usize {
        self.songs.len()
    }

    pub(super) fn tracks(&self) -> impl Iterator<Item = Track> {
        self.songs.iter().map(|song| song.track)
    }

    pub(super) fn track(&self) -> Option<Track> {
        self.songs.get(self.at).map(|song| song.track)
    }

    /// Where the user took a track from, unless it is one of its own.
    pub(super) fn source(&self, track: Track) -> Option<&Source> {
        let song = self.songs.iter().find(|song| song.track == track)?;
        song.source.as_deref()
    }

    pub(super) fn next_track(&self, blocked: &Blocked) -> Option<Track> {
        self.next_at(blocked).map(|at| self.songs[at].track)
    }

    fn next_at(&self, blocked: &Blocked) -> Option<usize> {
        let comes = |song: &Stopover| !song.disliked && !blocked.contains_key(&song.track);
        (self.at + 1..self.songs.len()).find(|at| comes(&self.songs[*at]))
    }

    /// Whether a press counts, and if so the next one is measured from it.
    /// `ready` if what comes next does not depend on more songs.
    pub(super) fn press(&mut self, now: i64, ready: bool) -> bool {
        let too_soon = self
            .pressed_at
            .is_some_and(|last| (0..TOO_SOON).contains(&now.saturating_sub(last)));
        if too_soon || self.is_waiting() && !ready {
            return false;
        }
        self.pressed_at = Some(now);
        true
    }

    pub(super) fn wait_to_start(&mut self) {
        self.waiting = Some(Waiting::Start);
    }

    pub(super) fn begin(&mut self) {
        self.begun = true;
        self.waiting = None;
    }

    pub(super) fn leave(&mut self) {
        self.waiting = None;
    }

    /// Something else plays that was put in while there was nothing.
    pub(super) fn is_helped_out(&mut self) {
        if self.is_exhausted() {
            self.waiting = Some(Waiting::Current);
        }
    }

    pub(super) fn advance(&mut self, blocked: &Blocked) -> Step {
        let Some(at) = self.next_at(blocked) else {
            self.waiting = Some(Waiting::Next);
            return Step::Restock(None);
        };
        let track = self.go(at);
        if self.at + LOW >= self.songs.len() {
            self.waiting = Some(Waiting::Current);
            return Step::Restock(Some(track));
        }
        Step::Play(track)
    }

    fn go(&mut self, at: usize) -> Track {
        self.at = at;
        if at > BEHIND {
            self.songs.drain(..at - BEHIND);
            self.at = BEHIND;
        }
        self.songs[self.at].track
    }

    /// Takes in an answer, `None` for one that failed. True if it was so short
    /// that the service has to be asked once more.
    pub(super) fn stock(&mut self, answer: Option<(usize, Vec<Stopover>)>, now: i64) -> bool {
        let Some((given, songs)) = answer else {
            self.asked_again = false;
            return false;
        };
        let mut seen: HashSet<_> = self.tracks().collect();
        let new = songs.into_iter().filter(|song| seen.insert(song.track));
        self.songs.extend(new);
        self.stocked_at = now;
        self.asked_again = given < BATCH && !self.asked_again;
        self.asked_again
    }

    pub(super) fn take_waiting(&mut self) -> Option<Waiting> {
        self.waiting.take()
    }

    /// What plays now that more songs arrived, or did not.
    pub(super) fn resume(&mut self, waiting: Waiting, blocked: &Blocked) -> Step {
        let track = match waiting {
            Waiting::Start => self.track(),
            Waiting::Current => return Step::Stay,
            Waiting::Next => self.next_at(blocked).map(|at| self.go(at)),
        };
        track.map_or(Step::Stop(Stop::End), Step::Play)
    }

    /// Chooses what the songs to come are like, and forgets those that are not.
    /// False if nothing changes.
    pub(super) fn set_like(&mut self, like: Vec<SongId>, playing: bool) -> bool {
        if self.like == like {
            return false;
        }
        if playing {
            let ahead = self.songs.split_off((self.at + 1).min(self.songs.len()));
            let added = ahead.into_iter().filter(|song| song.source.is_some());
            self.songs.extend(added);
            self.waiting.get_or_insert(Waiting::Current);
            self.asked_again = false;
        } else {
            *self = Self {
                repeat: self.repeat,
                ..Self::default()
            };
        }
        self.like = like;
        true
    }

    /// `goes` is asked about its own songs that would have come.
    pub(super) fn dislike(&mut self, goes: impl Fn(Track) -> bool) {
        // It stays in the list, behind: were it gone, it could be taken in
        // again with the next answer.
        if let Some(current) = self.songs.get_mut(self.at) {
            current.disliked = true;
        }
        let ahead = self.songs.split_off((self.at + 1).min(self.songs.len()));
        let stays = |song: &Stopover| song.source.is_some() || !goes(song.track);
        self.songs.extend(ahead.into_iter().filter(stays));
    }

    /// Lets a disliked song come up again. Tells where it is; `None` if it is
    /// not there any more, or was not disliked.
    pub(super) fn undo_dislike(&mut self, track: Track) -> Option<usize> {
        let mut songs = self.songs.iter_mut();
        songs.position(|song| song.track == track && mem::take(&mut song.disliked))
    }

    /// Goes back to one of the songs that were kept, without waiting for more.
    pub(super) fn go_back(&mut self, at: usize) {
        self.at = at;
        self.waiting = None;
    }

    /// Puts songs right behind the current one, which must not be among them.
    pub(super) fn add(&mut self, songs: Vec<Stopover>) {
        let moved: HashSet<_> = songs.iter().map(|song| song.track).collect();
        self.take_out(&moved);
        let at = (self.at + 1).min(self.songs.len());
        self.songs.splice(at..at, songs);
    }

    /// The current track must not be among them.
    pub(super) fn take_out(&mut self, tracks: &HashSet<Track>) {
        let stays = |song: &Stopover| !tracks.contains(&song.track);
        self.at = self.songs[..self.at].iter().filter(|s| stays(s)).count();
        self.songs.retain(stays);
    }

    pub(super) fn drop_upcoming(&mut self) {
        self.songs.truncate(self.at + 1);
    }

    /// Forgets what the service had chosen too long ago. A song that is
    /// playing stays.
    pub(super) fn expire(&mut self, now: i64, playing: bool) {
        if (0..=STALE).contains(&now.saturating_sub(self.stocked_at)) {
            return;
        }
        if playing {
            self.drop_upcoming();
        } else {
            *self = Self {
                repeat: self.repeat,
                like: mem::take(&mut self.like),
                ..Self::default()
            };
        }
    }

    /// Makes a saved state consistent, whatever happened to the file.
    pub(super) fn repair(&mut self) {
        let current = self.track();
        let mut seen = HashSet::new();
        self.songs.retain(|song| seen.insert(song.track));
        self.at = current
            .and_then(|current| self.tracks().position(|track| track == current))
            .unwrap_or(0);
    }
}
