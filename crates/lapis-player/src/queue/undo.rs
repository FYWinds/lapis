//! Undoing removals.
//!
//! Undoing does not go back to the old queue, because playback has continued
//! since and the user may have made other changes. Instead, the removed tracks
//! are inserted into the current queue as if they had never been missing.

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
    mem,
    sync::Arc,
};

use fastrand::Rng;
use lapis_model::Track;

use super::{
    Past, Queue, Section, Spot,
    lineup::{Blocked, Lineup, Order, Round},
};

/// Tracks that were removed from a queue. Returned by
/// [`Player::remove`](crate::Player::remove) and
/// [`Player::clear`](crate::Player::clear).
#[derive(Debug, Clone)]
pub struct Removed {
    /// Oldest first.
    steps: Vec<Step>,
    /// The queue without the tracks.
    after: Arc<Queue>,
    /// Undoing is only possible in the session of the same number.
    pub(crate) session: u64,
}

/// Tracks that were removed at the same time, or without another change in
/// between.
#[derive(Debug, Clone)]
struct Step {
    before: Arc<Queue>,
    section: Section,
    /// All of them are in `section`.
    spots: Vec<Spot>,
    is_clear: bool,
}

impl Removed {
    /// Compares the queue from before and after tracks were removed.
    pub(crate) fn new(before: Arc<Queue>, after: Arc<Queue>, is_clear: bool, session: u64) -> Self {
        let steps = [Section::Line, Section::List].map(|section| {
            let left: HashSet<_> = after.all_spots(section).collect();
            let spots = before.all_spots(section);
            Step {
                before: before.clone(),
                section,
                spots: spots.filter(|spot| !left.contains(spot)).collect(),
                is_clear,
            }
        });
        let steps = steps.into_iter().filter(|step| !step.spots.is_empty());
        Self {
            steps: steps.collect(),
            after,
            session,
        }
    }

    pub fn tracks(&self) -> impl Iterator<Item = Track> {
        let steps = self.steps.iter();
        steps.flat_map(|step| step.spots.iter().map(|spot| spot.track()))
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Adds tracks that were removed later, so that both are undone together.
    pub fn join(&mut self, later: Self) {
        let mut steps = later.steps.into_iter().peekable();
        if let (Some(last), Some(next)) = (self.steps.last_mut(), steps.peek())
            && Arc::ptr_eq(&self.after, &next.before)
            && last.section == next.section
            && !next.is_clear
        {
            last.spots.extend(&next.spots);
            steps.next();
        }
        self.steps.extend(steps);
        self.after = later.after;
    }
}

impl Queue {
    /// All tracks of a section, including the current one and those that were
    /// already played or are blocked.
    fn all_spots(&self, section: Section) -> Box<dyn Iterator<Item = Spot> + '_> {
        match section {
            Section::Line => Box::new(self.line.waiting.iter().map(|added| added.spot())),
            Section::List => Box::new(self.lineup.list.iter().copied().map(Spot::List)),
        }
    }

    /// Returns removed tracks to the queue. Other changes since are kept, and the
    /// current track stays the same. Tracks that were still to be played in this
    /// round play in it. Tracks of a list that has been replaced do not return,
    /// but those from the line do.
    pub(crate) fn undo(&mut self, removed: &Removed) {
        // The queue from before a step has the tracks that were removed later, so
        // they have to return first.
        for step in removed.steps.iter().rev() {
            self.undo_step(step);
        }
        self.settle();
    }

    /// Whether [`Queue::undo`] would return any track.
    pub(crate) fn can_undo(&self, removed: &Removed) -> bool {
        let mut steps = removed.steps.iter();
        steps.any(|step| !self.missing(step).is_empty())
    }

    /// The tracks of a step that can return.
    fn missing(&self, step: &Step) -> HashSet<Spot> {
        let here: HashSet<_> = match step.section {
            Section::Line => self.all_spots(Section::Line).collect(),
            Section::List => {
                let lineups = [Some(&self.lineup), self.heart.as_ref().map(|it| &it.before)];
                let mut lineups = lineups.into_iter().flatten();
                let same = lineups.find(|it| it.number == step.before.lineup.number);
                match same.filter(|_| !self.roaming) {
                    Some(lineup) => lineup.list.iter().copied().map(Spot::List).collect(),
                    None => return HashSet::new(),
                }
            }
        };
        let spots = step.spots.iter().copied();
        spots.filter(|spot| !here.contains(spot)).collect()
    }

    fn undo_step(&mut self, step: &Step) {
        let missing = self.missing(step);
        if missing.is_empty() {
            return;
        }
        let before = &*step.before;
        let tracks: HashSet<_> = missing.iter().map(|spot| spot.track()).collect();
        // Starting another list drops what is known about removed tracks.
        for track in &tracks {
            if let Some(block) = before.blocked.get(track) {
                self.blocked.entry(*track).or_insert(*block);
            }
            if let Some(podcast) = before.podcasts.get(track) {
                self.podcasts.entry(*track).or_insert(*podcast);
            }
        }
        if step.section == Section::Line {
            let now = mem::take(&mut self.line.waiting).into();
            let before = before.line.waiting.iter().cloned();
            self.line.waiting = merge(before, now, &missing, |it| it.spot(), New::Last).into();
        }
        let flow = self.flow();
        let (lineup, order) = match &mut self.heart {
            Some(heart) if heart.before.number == before.lineup.number => {
                (&mut heart.before, self.order)
            }
            _ => (&mut self.lineup, flow),
        };
        if lineup.number != before.lineup.number {
            return;
        }
        lineup.edits = lineup.edits.saturating_sub(missing.len());
        if step.section == Section::Line {
            return;
        }
        lineup.put_back(
            (&before.lineup, before.flow()),
            order,
            &tracks,
            &self.blocked,
            &mut self.rng,
        );
        if step.is_clear {
            // Clearing the list kept only the tracks from the line.
            let lined_up = |past: &&Past| matches!(past, Past::Line(_));
            let kept = before.past.iter().filter(lined_up).count();
            let since = self.past.split_off(kept.min(self.past.len()));
            self.past.clone_from(&before.past);
            self.past.extend(since);
        }
    }
}

impl Lineup {
    /// Inserts tracks that `before` has and this list lacks. `was` is the order
    /// `before` was played in.
    fn put_back(
        &mut self,
        (before, was): (&Self, Order),
        order: Order,
        missing: &HashSet<Track>,
        blocked: &Blocked,
        rng: &mut Rng,
    ) {
        let counts = |track: &&Track| {
            missing.contains(track) && !before.is_added(track) && !blocked.contains_key(track)
        };
        if self.round == Round::Over && before.round != Round::Over {
            let is_open = if self.completed != before.turn {
                missing.iter().any(|track| counts(&track))
            } else if was == Order::Shuffle {
                before.due().any(|track| counts(&track))
            } else {
                before.ahead().iter().any(|track| counts(&track))
            };
            if is_open {
                self.round = Round::First;
            }
        }
        if order == Order::Shuffle {
            self.put_in_round(before, missing, blocked, rng);
        }
        self.put_in_list(before, order, missing);
        let notes = before.notes.iter();
        let notes = notes.filter(|(track, _)| missing.contains(track));
        self.notes
            .extend(notes.map(|(track, note)| (*track, note.clone())));
    }

    fn put_in_list(&mut self, before: &Self, order: Order, missing: &HashSet<Track>) {
        let current = self.current();
        let (behind, ahead) = self.halves();
        let behind_too: HashSet<_> = behind.iter().collect();
        let ahead_too: HashSet<_> = ahead.iter().collect();
        let known: HashSet<_> = before.list.iter().collect();
        let due: HashSet<_> = before.ahead().iter().collect();
        // When shuffled, the place in the list only matters if there is no better
        // one.
        let must_follow =
            order != Order::Shuffle || current.is_none_or(|current| !known.contains(&current));

        // The tracks that go to the front, right after the current one, and after
        // each of the others.
        let (mut first, mut next) = (Vec::new(), Vec::new());
        let mut groups: HashMap<Track, Vec<Track>> = HashMap::new();
        let mut front = None;
        for track in &before.list {
            if missing.contains(track) {
                let is_due = must_follow && due.contains(track);
                match front {
                    Some(front) if Some(front) == current => next.push(*track),
                    Some(front) if !is_due || ahead_too.contains(&front) => {
                        groups.entry(front).or_default().push(*track);
                    }
                    None if !is_due => first.push(*track),
                    _ => next.push(*track),
                }
            } else if Some(*track) == current
                || behind_too.contains(track)
                || ahead_too.contains(track)
            {
                front = Some(*track);
            }
        }

        // Tracks that were added since play before the ones that return.
        let new = ahead.iter().take_while(|track| !known.contains(track));
        let (new, rest) = ahead.split_at(new.count());
        let mut list = Vec::with_capacity(self.list.len() + missing.len());
        list.extend(first);
        let mut add = |list: &mut Vec<Track>, tracks: &[Track]| {
            for track in tracks {
                list.push(*track);
                list.extend(groups.remove(track).into_iter().flatten());
            }
        };
        add(&mut list, behind);
        let at = list.len();
        list.extend(current);
        list.extend(new);
        list.extend(next);
        add(&mut list, rest);
        self.list = list;
        self.at = match &mut self.next {
            Some(next) => {
                *next = at;
                at.saturating_sub(1)
            }
            None => at,
        };
    }

    /// Adds the tracks to `rest`, unless they have played in this round.
    fn put_in_round(
        &mut self,
        before: &Self,
        missing: &HashSet<Track>,
        blocked: &Blocked,
        rng: &mut Rng,
    ) {
        let mut later: Vec<_> = self.rest.split_off(self.due_count()).into();
        let mut due: Vec<_> = mem::take(&mut self.rest).into();
        let plays = |track: &&Track| missing.contains(track) && !blocked.contains_key(track);
        let ordered = before.list.iter().filter(|track| missing.contains(track));
        let is_late = if self.turn != before.turn {
            // The tracks were missing when the round was drawn.
            self.mix_in(&mut due, ordered.copied().collect(), rng);
            missing.iter().any(|track| plays(&track))
        } else {
            let itself = |track: &Track| *track;
            due = merge(before.due().copied(), due, missing, itself, New::First);
            if before.later > 0 {
                let old = before.rest.iter().skip(before.due_count()).copied();
                later = merge(old, later, missing, itself, New::First);
                false
            } else if before.due().any(|track| plays(&track)) {
                true
            } else {
                if !later.is_empty() {
                    let was_due: HashSet<_> = before.due().collect();
                    let played = ordered.filter(|track| !was_due.contains(track));
                    self.mix_in(&mut later, played.copied().collect(), rng);
                }
                false
            }
        };
        if is_late {
            // The next round was drawn too early.
            later.clear();
        }
        self.later = later.len();
        due.append(&mut later);
        self.rest = due.into();
    }

    /// Inserts tracks at random places of a part of `rest`, after those the user
    /// added at its beginning. The other tracks keep their order.
    fn mix_in(&mut self, part: &mut Vec<Track>, mut new: Vec<Track>, rng: &mut Rng) {
        rng.shuffle(&mut new);
        self.returned.extend(&new);
        let mut old = part.split_off(self.added_first(part)).into_iter();
        let mut new = new.into_iter();
        while new.len() > 0 {
            let from_new = rng.usize(..new.len() + old.len()) < new.len();
            part.extend(if from_new { new.next() } else { old.next() });
        }
        part.extend(old);
    }

    /// The number of tracks at the beginning that the user added.
    pub(super) fn added_first(&self, tracks: &[Track]) -> usize {
        let added = tracks.iter().take_while(|track| self.is_added(track));
        added.count()
    }
}

/// Where items that were added since the removal go if they compete with an item
/// that returns.
#[derive(Clone, Copy, PartialEq, Eq)]
enum New {
    First,
    Last,
}

/// Inserts those items of `before` whose key is in `missing` into `now`, each
/// after the item that preceded it, or the nearest one that is still there.
fn merge<T, K: Copy + Eq + Hash>(
    before: impl Iterator<Item = T>,
    now: Vec<T>,
    missing: &HashSet<K>,
    key: impl Fn(&T) -> K,
    new: New,
) -> Vec<T> {
    let there: HashSet<_> = now.iter().map(&key).collect();
    let mut known = HashSet::new();
    let mut groups: HashMap<Option<K>, Vec<T>> = HashMap::new();
    let mut front = None;
    for item in before {
        let this = key(&item);
        if missing.contains(&this) {
            groups.entry(front).or_default().push(item);
        } else if there.contains(&this) {
            front = Some(this);
            known.insert(this);
        }
    }
    let mut merged = Vec::with_capacity(now.len() + missing.len());
    let mut group = groups.remove(&None).unwrap_or_default();
    let mut has_front = known.is_empty();
    for item in now {
        let this = key(&item);
        if known.contains(&this) {
            merged.append(&mut group);
            group = groups.remove(&Some(this)).unwrap_or_default();
            has_front = true;
        } else if new == New::Last && has_front {
            merged.append(&mut group);
        }
        merged.push(item);
    }
    merged.append(&mut group);
    merged
}
