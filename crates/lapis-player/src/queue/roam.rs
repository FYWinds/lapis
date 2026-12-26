use std::{collections::HashSet, mem, sync::Arc};

use lapis_model::{SongId, Track};
use serde::{Deserialize, Serialize};

use super::{Entry, Source, Step, lineup::Blocked};

/// How many songs the service returns at a time.
const BATCH: usize = 3;
/// More songs are requested when one of the last two is reached.
const LOW: usize = 2;
/// How many songs before the current one are kept.
const BEHIND: usize = 10;
/// Another press within this many milliseconds is ignored.
const TOO_SOON: i64 = 250;
/// Songs chosen by the service are out of date after this many milliseconds.
const STALE: i64 = 2 * 60 * 60 * 1000;

/// An endless stream of songs chosen by the service. There is no "previous", and
/// upcoming songs are not shown. The position is kept while something else is
/// playing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Roam {
    pub(super) songs: Vec<Stopover>,
    /// The index of the current song in `songs`. Not valid if that is empty.
    pub(super) at: usize,
    repeat: bool,
    #[serde(default)]
    like: Vec<SongId>,
    begun: bool,
    /// Milliseconds since the epoch.
    stocked_at: i64,
    #[serde(skip)]
    waiting: Option<Waiting>,
    /// The last response contained too few songs, so another request was sent.
    #[serde(skip)]
    asked_again: bool,
    #[serde(skip)]
    pressed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stopover {
    pub track: Track,
    pub alg: Option<Arc<str>>,
    /// Only set for tracks the user added.
    pub source: Option<Arc<Source>>,
    /// A disliked song is not played again, not even after going back to an
    /// earlier one.
    #[serde(skip)]
    pub disliked: bool,
}

/// What happens when the requested songs arrive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Waiting {
    /// Roaming starts. Until then the previous queue keeps playing.
    Start,
    /// Nothing, because a song is already playing.
    Current,
    /// The next song plays, because there was none before.
    Next,
}

impl Roam {
    /// The song at the current position, whether or not roaming is active. `None`
    /// until the first songs have arrived.
    pub fn current(&self) -> Option<Entry<'_>> {
        self.songs.get(self.at).map(|song| Entry {
            track: song.track,
            source: song.source.as_deref(),
            recommended: false,
            alg: song.alg.as_ref(),
            whole_list: false,
            picked: None,
            podcast: song
                .source
                .as_ref()
                .and_then(|source| source.podcast(song.track)),
        })
    }

    /// Whether any song has been played, so that roaming would resume instead of
    /// start.
    pub fn has_begun(&self) -> bool {
        self.begun
    }

    /// Whether the current song repeats when it ends.
    pub fn repeats(&self) -> bool {
        self.repeat
    }

    /// Whether a request for more songs is pending that affects playback. "Next"
    /// has no effect in the meantime.
    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// Whether it is waiting for more songs and has none to play.
    pub(super) fn is_exhausted(&self) -> bool {
        self.waiting == Some(Waiting::Next)
    }

    /// The seed songs that all recommendations are similar to; empty if there are
    /// none.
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

    /// The source of a track the user added; `None` for songs from the service.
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

    /// Whether a press should be handled. If so, stores the time for the next
    /// check. `ready` is true if the next track does not depend on more songs.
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

    /// Called when a track from the line plays, in case there were no more songs.
    pub(super) fn is_helped_out(&mut self) {
        if self.is_exhausted() {
            self.waiting = Some(Waiting::Current);
        }
    }

    pub(super) fn advance(&mut self, blocked: &Blocked) -> Step {
        let Some(at) = self.next_at(blocked) else {
            self.waiting = Some(Waiting::Next);
            return Step::RunDry;
        };
        let track = self.go(at);
        if self.at + LOW >= self.songs.len() {
            self.waiting = Some(Waiting::Current);
            return Step::PlayAndRestock(track);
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

    /// Stores the songs of a response; `None` if the request failed. Returns true
    /// if there were so few that another request is needed.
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

    /// The next step after a response has been processed.
    pub(super) fn resume(&mut self, waiting: Waiting, blocked: &Blocked) -> Step {
        let track = match waiting {
            Waiting::Start => self.track(),
            Waiting::Current => return Step::Stay,
            Waiting::Next => self.next_at(blocked).map(|at| self.go(at)),
        };
        track.map_or(Step::Stop, Step::Play)
    }

    /// Changes the seed songs and drops the upcoming songs that were based on the
    /// old ones. Returns false if nothing changed.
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

    /// `goes` decides which of the upcoming songs from the service are removed.
    pub(super) fn dislike(&mut self, goes: impl Fn(Track) -> bool) {
        // Keep the song in the list. If it were removed, a later response could
        // add it again.
        if let Some(current) = self.songs.get_mut(self.at) {
            current.disliked = true;
        }
        let ahead = self.songs.split_off((self.at + 1).min(self.songs.len()));
        let stays = |song: &Stopover| song.source.is_some() || !goes(song.track);
        self.songs.extend(ahead.into_iter().filter(stays));
    }

    /// Allows a disliked song to be played again. Returns its index, or `None` if
    /// it is no longer in the list or was not disliked.
    pub(super) fn undo_dislike(&mut self, track: Track) -> Option<usize> {
        let mut songs = self.songs.iter_mut();
        songs.position(|song| song.track == track && mem::take(&mut song.disliked))
    }

    /// Goes back to an earlier song without waiting for more.
    pub(super) fn go_back(&mut self, at: usize) {
        self.at = at;
        self.waiting = None;
    }

    /// Inserts songs after the current one, which must not be among them.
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

    /// Drops songs that the service chose too long ago, except the one that is
    /// playing.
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

    /// Restores consistency, in case the saved file was damaged.
    pub(super) fn repair(&mut self) {
        let current = self.track();
        let mut seen = HashSet::new();
        self.songs.retain(|song| seen.insert(song.track));
        self.at = current
            .and_then(|current| self.tracks().position(|track| track == current))
            .unwrap_or(0);
    }
}
