use std::{fmt::Debug, panic};

use fastrand::Rng;

use super::*;

const MODES: [PlayMode; 3] = [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle];

/// Removes tracks like the player does.
fn removed(queue: &mut Queue, section: Section, tracks: Option<&[u64]>) -> Removed {
    let before = Arc::new(queue.clone());
    match tracks {
        Some(tracks) => {
            let spots = tracks.iter().map(|id| match section {
                Section::Line => in_line(queue, *id),
                Section::List => in_list(*id),
            });
            let spots: Vec<_> = spots.collect();
            queue.remove(spots);
        }
        None => queue.clear(section),
    }
    let after = Arc::new(queue.clone());
    Removed::new(before, after, tracks.is_none(), 0)
}

fn take_out(queue: &mut Queue, tracks: &[u64]) -> Removed {
    removed(queue, Section::List, Some(tracks))
}

fn clear(queue: &mut Queue) -> Removed {
    removed(queue, Section::List, None)
}

fn ids(tracks: impl IntoIterator<Item = Track>) -> Vec<u64> {
    tracks.into_iter().map(id).collect()
}

/// Tells the queue that the current list was arranged, as the player does.
fn settled(queue: &mut Queue) {
    let _ = queue.arrange(|tracks| vec![About::default(); tracks.len()]);
}

/// The tracks that play before the list has been played through, starting with
/// the current one.
fn rest_of_round(queue: &Queue) -> Vec<u64> {
    let mut ahead = queue.clone();
    let mut order = vec![now(&ahead)];
    while !ahead.is_played_through() {
        // At the end of a sequence, nothing follows.
        if ahead.finished() == Step::Stop {
            break;
        }
        settled(&mut ahead);
        order.push(now(&ahead));
        assert!(order.len() < 200, "the round does not end: {order:?}");
    }
    order
}

#[test]
fn undoing_at_once_leaves_no_trace() {
    for mode in MODES {
        // Up to the second round.
        for steps in 0..9 {
            for lined_up in 0..3 {
                let mut queue = playing(mode, 1..=6, 0);
                for _ in 0..steps {
                    let _ = queue.next(0);
                }
                let _ = queue.line_up(candidates(11..=13), playlist(2));
                for _ in 0..lined_up {
                    let _ = queue.next(0);
                }
                settled(&mut queue);
                let before = queue.clone();
                let mut check = |section, tracks: Option<&[u64]>| {
                    let removed = removed(&mut queue, section, tracks);
                    settled(&mut queue);
                    queue.undo(&removed);
                    // Another round may have been drawn in between.
                    queue.rng = before.rng.clone();
                    assert_eq!(queue, before, "{mode:?}, {steps}, {tracks:?}");
                };
                check(Section::List, None);
                check(Section::Line, None);
                for id in 1..=6 {
                    check(Section::List, Some(&[id]));
                    check(Section::List, Some(&[id, id % 6 + 1]));
                }
                check(Section::Line, Some(&[13]));
            }
        }
    }
}

#[test]
fn tracks_return_to_a_round_that_was_drawn_without_them() {
    let mut places = HashSet::new();
    for seed in 0..30 {
        let mut queue = playing(PlayMode::LoopAll, 1..=6, 1);
        queue.rng = Rng::with_seed(seed);
        let one = take_out(&mut queue, &[4]);
        queue.set_mode(PlayMode::Shuffle);
        let others = upcoming(&queue);
        queue.undo(&one);
        let order = upcoming(&queue);
        places.insert(order.iter().position(|id| *id == 4));
        // The user has seen the others, and may have moved them.
        assert!(order.into_iter().filter(|id| *id != 4).eq(others));
        assert_eq!(rest_of_round(&queue).len(), 7);

        let mut queue = playing(PlayMode::LoopAll, 1..=6, 1);
        let all = clear(&mut queue);
        queue.set_mode(PlayMode::Shuffle);
        queue.undo(&all);
        assert!(!queue.is_last());
        let _ = queue.next(0);
        assert!(!queue.is_played_through());
    }
    // It is random where they return to.
    assert_eq!(places.len(), 5);
}

#[test]
fn a_cleared_list_was_not_played_through() {
    for mode in MODES {
        for ends in [Queue::finished, |queue: &mut Queue| queue.next(0)] {
            let mut queue = playing(mode, 1..=6, 2);
            let before = queue.clone();
            let all = clear(&mut queue);
            let _ = ends(&mut queue);
            queue.undo(&all);
            assert!(!queue.is_played_through(), "{mode:?}");
            assert_eq!(rest_of_round(&queue), rest_of_round(&before));
        }
    }
    // It was, if all of the tracks had their turn.
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 2);
    let one = take_out(&mut queue, &[1]);
    let _ = queue.finished();
    queue.undo(&one);
    assert!(queue.is_played_through());
}

#[test]
fn what_was_added_plays_before_what_returns() {
    for (mode, after) in [
        (PlayMode::Sequence, vec![4, 5, 6]),
        (PlayMode::LoopAll, vec![4, 5, 6, 1, 2, 3]),
    ] {
        for tracks in [None, Some(&[4][..])] {
            let mut queue = playing(mode, 1..=6, 2);
            let gone = removed(&mut queue, Section::List, tracks);
            let _ = queue.play_next(candidates([21, 22]), playlist(2));
            let _ = queue.next(0);
            queue.undo(&gone);
            assert_eq!(now(&queue), 21);
            assert_eq!(upcoming(&queue), [&[22], &after[..]].concat());
        }
    }
}

#[test]
fn undoing_several_removals_keeps_the_order_the_user_chose() {
    for mode in MODES {
        let mut queue = playing(mode, 1..=6, 0);
        let order = upcoming(&queue);
        let mut all = take_out(&mut queue, &order[..1]);
        let last = order[4];
        queue.move_upcoming(in_list(last), Section::List, 0);
        all.join(take_out(&mut queue, &[last]));
        queue.undo(&all);
        let expected = [order[0], last, order[1], order[2], order[3]];
        assert_eq!(upcoming(&queue), expected, "{mode:?}");
        assert_eq!(queue.lineup.edits, 1);
    }
}

#[test]
fn several_removals_return_in_the_order_of_the_list() {
    let mut queue = playing(PlayMode::Sequence, 1..=6, 0);
    let mut all = take_out(&mut queue, &[3]);
    let _ = queue.next(0);
    all.join(take_out(&mut queue, &[4]));
    queue.undo(&all);
    assert_eq!((now(&queue), upcoming(&queue)), (2, vec![3, 4, 5, 6]));
}

#[test]
fn tracks_return_to_the_list_from_before_heartbeat_mode() {
    let mut queue = playing(PlayMode::LoopAll, 1..=6, 2);
    let all = clear(&mut queue);
    let seed = queue.start_heartbeat(candidates([3])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101, 102]));
    let recommended = take_out(&mut queue, &[101]);
    queue.undo(&all);
    assert_eq!(upcoming(&queue), [102]);
    queue.leave_heartbeat();
    assert_eq!((now(&queue), upcoming(&queue)), (3, vec![4, 5, 6, 1, 2]));
    // The recommendations are gone.
    assert!(!queue.can_undo(&recommended));
}

#[test]
fn only_the_line_returns_once_another_list_plays() {
    let podcast = Candidate {
        podcast: Some(PodcastId(5)),
        ..episode(11).into()
    };
    let mut queue = playing(PlayMode::LoopAll, 1..=6, 2);
    let _ = queue.line_up([podcast, judged(12, Playability::Playable)], playlist(2));
    queue.update([judged(12, BLOCKED)]);
    let all = clear(&mut queue);
    let lined_up = removed(&mut queue, Section::Line, None);
    let start = |queue: &mut Queue| {
        let _ = queue.play(candidates(1..=5), Some(0), playlist(1));
    };
    start(&mut queue);
    assert!(!queue.can_undo(&all));
    let before = queue.clone();
    queue.undo(&all);
    assert_eq!(queue, before);
    assert!(queue.can_undo(&lined_up));
    queue.undo(&lined_up);
    assert_eq!(line(&queue), [11]);
    assert_eq!(queue.line().next().unwrap().podcast, Some(PodcastId(5)));
    assert!(queue.is_blocked(song(12)));
    assert!(!queue.can_undo(&lined_up));
}

/// What a random test knows about the queue.
struct Model {
    queue: Queue,
    /// The tracks that were the current one since the list was started, in this
    /// round and in all of them.
    played: HashSet<Track>,
    undo: Option<Removed>,
    /// The removed tracks that came after the current one in the list.
    ahead: HashSet<Track>,
    /// Those that kept the list from being played through.
    due: HashSet<Track>,
    /// Those that were already drawn for the next round.
    later: HashSet<Track>,
    /// The rounds in which tracks were removed.
    turns: HashSet<u32>,
    log: Vec<String>,
}

impl Model {
    fn does(&mut self, what: impl Debug, change: impl FnOnce(&mut Queue)) {
        self.log.push(format!("{what:?}"));
        change(&mut self.queue);
        settled(&mut self.queue);
        if let Some(entry) = self.queue.current() {
            self.played.insert(entry.track);
        }
    }

    fn removes(&mut self, section: Section, tracks: Option<Vec<u64>>) {
        self.log.push(format!("remove {section:?} {tracks:?}"));
        let lineup = &self.queue.lineup;
        let ahead = lineup.ahead().to_vec();
        let due: Vec<_> = match self.queue.mode() {
            PlayMode::Shuffle => lineup.due().copied().collect(),
            _ => ahead.clone(),
        };
        let later: Vec<_> = lineup
            .rest
            .iter()
            .skip(lineup.due_count())
            .copied()
            .collect();
        let removed = removed(&mut self.queue, section, tracks.as_deref());
        let gone: HashSet<_> = removed.tracks().collect();
        self.ahead
            .extend(ahead.iter().filter(|it| gone.contains(it)));
        self.later
            .extend(later.iter().filter(|it| gone.contains(it)));
        self.turns.insert(self.queue.lineup.turn);
        if !self.queue.is_played_through() {
            self.due.extend(due.iter().filter(|it| gone.contains(it)));
        }
        settled(&mut self.queue);
        match &mut self.undo {
            Some(earlier) => earlier.join(removed),
            None => self.undo = Some(removed),
        }
    }

    /// One random action.
    fn acts(&mut self, rng: &mut Rng, fresh: &mut u64) {
        let shown = upcoming(&self.queue);
        let lined_up = line(&self.queue);
        let mut new = |count| {
            *fresh += count;
            candidates(*fresh - count..*fresh)
        };
        match rng.u8(..20) {
            0..5 => self.does("next", |queue| {
                let _ = queue.next(0);
            }),
            5 => self.does("finished", |queue| {
                let _ = queue.finished();
            }),
            6 => self.does("previous", |queue| {
                let _ = queue.previous();
            }),
            7..9 => {
                let new = new(rng.u64(1..=2));
                self.does(("play next", &new), |queue| {
                    let _ = queue.play_next(new.clone(), playlist(2));
                });
            }
            9 => {
                let new = new(rng.u64(1..=2));
                self.does(("line up", &new), |queue| {
                    let _ = queue.line_up(new.clone(), playlist(2));
                });
            }
            10..13 if !shown.is_empty() => {
                let track = shown[rng.usize(..shown.len())];
                let place = rng.usize(..=shown.len());
                self.does(("move", track, place), |queue| {
                    queue.move_upcoming(in_list(track), Section::List, place);
                });
            }
            13 => {
                let mode = MODES[rng.usize(..3)];
                self.does(mode, |queue| queue.set_mode(mode));
            }
            14..17 if !shown.is_empty() => {
                let track = shown[rng.usize(..shown.len())];
                self.removes(Section::List, Some(vec![track]));
            }
            17 => self.removes(Section::List, None),
            18 if !lined_up.is_empty() => self.removes(Section::Line, Some(lined_up)),
            _ => {}
        }
    }
}

/// Checks that `part` is in the same order in `all`, which has no duplicates.
fn has_in_order(all: &[u64], part: &[u64]) {
    let different: HashSet<_> = all.iter().collect();
    assert_eq!(different.len(), all.len(), "{all:?}");
    let mut left = all.iter();
    assert!(
        part.iter().all(|id| left.any(|other| other == id)),
        "{part:?} in {all:?}"
    );
}

#[test]
fn whatever_happens_between_removing_and_undoing() {
    let mut undone = [0; 3];
    for seed in 0..6000 {
        let mut rng = Rng::with_seed(seed);
        let count = rng.u64(2..=7);
        let mode = rng.usize(..3);
        let queue = playing(MODES[mode], 1..=count, rng.usize(..count as usize));
        let mut model = Model {
            played: HashSet::from([queue.current().unwrap().track]),
            queue,
            undo: None,
            ahead: HashSet::new(),
            due: HashSet::new(),
            later: HashSet::new(),
            turns: HashSet::new(),
            log: vec![format!("seed {seed}, {count} songs, {:?}", MODES[mode])],
        };
        let mut fresh = 20;
        for _ in 0..rng.usize(1..=14) {
            model.acts(&mut rng, &mut fresh);
        }
        let Some(removed) = model.undo.take() else {
            continue;
        };
        let log = &model.log;
        let checked = panic::catch_unwind(|| check(&model, &removed));
        assert!(checked.is_ok(), "{log:#?}\n{:#?}", model.queue.lineup);
        undone[mode] += 1;
    }
    assert!(undone.iter().all(|count| *count > 1000), "{undone:?}");
}

fn check(model: &Model, removed: &Removed) {
    let (before, played) = (&model.queue, &model.played);
    let mut queue = before.clone();
    queue.undo(removed);
    settled(&mut queue);

    // Nothing is lost or doubled, and the current track stays.
    assert_eq!(queue.current(), before.current());
    assert_eq!(queue.lineup.next.is_some(), before.lineup.next.is_some());
    let list = ids(queue.lineup.list.iter().copied());
    has_in_order(&list, &ids(before.lineup.list.iter().copied()));
    has_in_order(&line(&queue), &line(before));
    assert!(!queue.can_undo(removed));
    let here: HashSet<_> = queue.line().map(|entry| entry.track).collect();
    let returned = removed.tracks();
    let all = |track: &Track| here.contains(track) || queue.lineup.list.contains(track);
    assert!(returned.into_iter().all(|track| all(&track)));

    // The order the user sees changes only where tracks return.
    let shuffles = queue.mode() == PlayMode::Shuffle;
    let old: Vec<_> = before.lineup.due().copied().collect();
    let due: Vec<_> = queue.lineup.due().copied().collect();
    let rest = &queue.lineup.rest;
    if shuffles {
        has_in_order(&ids(due.iter().copied()), &ids(old));
        assert!(rest.iter().all(|track| queue.lineup.list.contains(track)));
    } else {
        assert!(rest.is_empty());
    }

    // What was not played yet is still to come, unless the list was not shuffled
    // and it was already behind.
    let must_come: Vec<_> = removed
        .tracks()
        .filter(|track| !played.contains(track) && queue.lineup.list.contains(track))
        .filter(|track| shuffles || model.ahead.contains(track))
        .collect();
    let ahead = if shuffles {
        &due[..]
    } else {
        queue.lineup.ahead()
    };
    for track in &must_come {
        let is_later = model.later.contains(track) && rest.contains(track);
        assert!(
            is_later || ahead.contains(track),
            "{track:?} is not in this round"
        );
    }
    // So the list was not played through.
    let counts = |track: &&Track| model.due.contains(track) && queue.lineup.origin.contains(track);
    if must_come.iter().any(|track| counts(&track)) {
        assert!(!queue.is_played_through(), "{must_come:?}");
        if !shuffles {
            return;
        }
        let round: HashSet<_> = rest_of_round(&queue).into_iter().collect();
        // Tracks the user added do not count for the end of the list.
        let mut original = must_come.iter().filter(counts);
        assert!(original.all(|track| round.contains(&id(*track))));
    } else if before.is_played_through()
        && model
            .turns
            .iter()
            .all(|turn| *turn == before.lineup.completed)
        && removed.tracks().all(|track| !model.due.contains(&track))
    {
        assert!(queue.is_played_through());
    }
}
