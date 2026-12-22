use serde_json::json;

use super::*;

fn line(queue: &Queue) -> Vec<u64> {
    queue.line().map(|entry| id(entry.track)).collect()
}

fn line_up(queue: &mut Queue, ids: impl IntoIterator<Item = u64>) {
    assert_eq!(queue.line_up(candidates(ids), playlist(2)), Step::Stay);
}

/// The song that plays, what waits in line, and what comes of the list.
fn all(queue: &Queue) -> (u64, Vec<u64>, Vec<u64>) {
    (now(queue), line(queue), upcoming(queue))
}

fn origin(entry: Option<Entry<'_>>) -> Origin {
    entry.unwrap().source.unwrap().origin
}

#[test]
fn songs_in_line_play_in_order_before_the_list_goes_on() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    line_up(&mut queue, [11, 12]);
    line_up(&mut queue, [13]);
    assert_eq!(all(&queue), (1, vec![11, 12, 13], vec![2, 3]));

    for song in [11, 12, 13] {
        assert_eq!(queue.following(), Some(Track::Song(SongId(song))));
        assert_eq!(queue.finished(), play(song));
        // The current song has left the line, and the list waits all the while.
        assert!(!line(&queue).contains(&song));
        assert_eq!(upcoming(&queue), [2, 3, 1]);
        let current = queue.current().unwrap();
        assert!(!current.whole_list);
        assert_eq!(origin(Some(current)), playlist(2).origin);
        assert_eq!(queue.source(), Some(&playlist(1)));
    }
    let round: Vec<_> = (0..4).map(|_| queue.finished()).collect();
    assert_eq!(round, [play(2), play(3), play(1), play(2)]);
    assert_eq!(origin(queue.current()), playlist(1).origin);
}

#[test]
fn the_end_of_the_list_comes_after_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=2, 1);
    line_up(&mut queue, [11]);
    assert_eq!(queue.finished(), play(11));
    assert_eq!(queue.following(), None);
    assert_eq!(queue.next(0), Step::Stay);
    assert_eq!(queue.finished(), Step::Stop(Stop::End));
    // What is put behind the list then is what comes.
    let _ = queue.play_last(candidates([3]), playlist(1));
    assert_eq!(queue.finished(), play(3));
}

#[test]
fn adding_from_the_list_leaves_the_list_as_it_is() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    line_up(&mut queue, [3, 1, 3]);
    assert_eq!(all(&queue), (1, vec![3, 1], vec![2, 3]));
    // One that waits keeps its place, and its origin.
    let _ = queue.line_up(candidates([3, 4]), playlist(5));
    assert_eq!(line(&queue), [3, 1, 4]);
    assert_eq!(origin(queue.line().next()), playlist(2).origin);
    let played: Vec<_> = (0..6).map(|_| queue.finished()).collect();
    assert_eq!(played, [3, 1, 4, 2, 3, 1].map(play));
}

#[test]
fn the_first_plays_when_nothing_else_does() {
    let mut queue = Queue::new(1);
    let step = queue.line_up([judged(9, BLOCKED), SongId(1).into()], playlist(2));
    assert_eq!(step, play(1));
    assert_eq!(all(&queue), (1, vec![], vec![]));
    line_up(&mut queue, [2]);
    assert_eq!(queue.finished(), play(2));
    assert_eq!(queue.finished(), Step::Stop(Stop::End));

    // A list can still grow behind it.
    assert_eq!(queue.play_last(candidates([5, 6]), playlist(3)), Step::Stay);
    assert_eq!(all(&queue), (2, vec![], vec![5, 6]));
    assert_eq!(queue.source(), Some(&playlist(3)));
    assert_eq!(queue.finished(), play(5));
}

#[test]
fn another_list_leaves_the_line_alone() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    line_up(&mut queue, [11, 12, 13]);
    let _ = queue.finished();
    let step = queue.play(candidates(21..=23), Some(1), playlist(3));
    assert_eq!(step, Ok(play(22)));
    // The one that played is over.
    assert_eq!(all(&queue), (22, vec![12, 13], vec![23]));
    let played: Vec<_> = (0..3).map(|_| queue.finished()).collect();
    assert_eq!(played, [play(12), play(13), play(23)]);
}

#[test]
fn play_modes_make_no_difference_to_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=6, 2);
    line_up(&mut queue, [11, 12, 13]);
    for (mode, song) in [
        (PlayMode::Shuffle, 11),
        (PlayMode::LoopAll, 12),
        (PlayMode::Shuffle, 13),
    ] {
        queue.set_mode(mode);
        assert_eq!(queue.next(0), play(song));
    }
    queue.set_mode(PlayMode::Sequence);
    assert_eq!(all(&queue), (13, vec![], vec![4, 5, 6]));

    // Shuffled in the middle of the line, the whole list is a new round.
    queue.set_mode(PlayMode::Shuffle);
    let mut round = upcoming(&queue);
    for song in &round {
        assert_eq!(queue.finished(), play(*song));
    }
    round.sort_unstable();
    assert_eq!(round, [1, 2, 3, 4, 5, 6]);
}

#[test]
fn a_shuffled_round_goes_on_after_the_line() {
    let mut queue = playing(PlayMode::Shuffle, 1..=6, 0);
    let _ = queue.finished();
    let round = upcoming(&queue);
    line_up(&mut queue, [11, 12]);
    let _ = queue.finished();
    let _ = queue.finished();
    assert_eq!(all(&queue), (12, vec![], round.clone()));
    assert_eq!(queue.finished(), play(round[0]));
}

#[test]
fn only_pressing_next_leads_from_a_repeated_song_to_the_line() {
    let mut queue = playing(PlayMode::LoopOne, 1..=3, 0);
    line_up(&mut queue, [11, 12]);
    assert_eq!(
        (queue.following(), queue.finished()),
        (Some(song(1)), play(1))
    );
    assert_eq!(line(&queue), [11, 12]);
    assert_eq!(queue.next(0), play(11));
    // One from the line repeats as well.
    assert_eq!(
        (queue.following(), queue.finished()),
        (Some(song(11)), play(11))
    );
    assert_eq!(queue.next(0), play(12));
    assert_eq!(queue.next(0), play(2));
}

#[test]
fn the_heartbeat_mode_goes_on_after_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=4, 1);
    let seed = queue.start_heartbeat(candidates([2])).unwrap();
    line_up(&mut queue, [11, 12]);
    let _ = queue.finish_heartbeat(seed, picks([101, 102]));
    assert_eq!(all(&queue), (2, vec![11, 12], vec![101, 102]));
    assert_eq!(queue.finished(), play(11));
    assert_eq!(queue.finished(), play(12));
    assert_eq!(queue.finished(), play(101));

    // Left from the line, the old list goes on behind the seed.
    line_up(&mut queue, [13, 14]);
    let _ = queue.finished();
    queue.leave_heartbeat();
    assert_eq!(all(&queue), (13, vec![14], vec![3, 4]));
}

#[test]
fn the_heartbeat_mode_can_begin_with_a_song_from_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=4, 1);
    line_up(&mut queue, [11, 12]);
    let _ = queue.finished();
    let seed = queue.start_heartbeat(candidates([11])).unwrap();
    assert_eq!((seed.song, seed.was_playing), (SongId(11), true));
    let answer = picks([101, 11, 102]);
    assert_eq!(queue.finish_heartbeat(seed, answer), Heartbeat::Started);
    assert_eq!(all(&queue), (11, vec![12], vec![101, 102]));
    let _ = queue.finished();
    assert_eq!(queue.finished(), play(101));
    // The song is not in the old list, and the line has nothing to do with it.
    queue.leave_heartbeat();
    assert_eq!(all(&queue), (101, vec![], vec![3, 4]));

    let mut queue = playing(PlayMode::Sequence, 1..=4, 1);
    line_up(&mut queue, [11]);
    let _ = queue.finished();
    let seed = queue.start_heartbeat(candidates([11])).unwrap();
    assert_eq!(queue.finish_heartbeat(seed, None), Heartbeat::Failed);
    assert_eq!(all(&queue), (11, vec![], vec![3, 4, 1, 2]));
}

#[test]
fn roaming_goes_on_after_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    line_up(&mut queue, [11, 12, 13]);
    let _ = queue.finished();
    let _ = queue.start_roam(vec![]);
    assert_eq!(queue.restock(picks(21..=23), 0), play(21));
    assert_eq!(all(&queue), (21, vec![12, 13], vec![]));
    assert_eq!(queue.following(), Some(song(12)));
    assert_eq!(queue.finished(), play(12));
    assert_eq!(origin(queue.current()), playlist(2).origin);
    // It is not for the roaming to judge, nor is there a way back.
    assert_eq!(queue.dislike(5000, |_| true), Step::Stay);
    assert_eq!(queue.previous(), Step::Stay);
    assert_eq!(queue.next(9000), play(13));
    assert_eq!(queue.next(9100), Step::Stay, "too soon");
    assert_eq!(queue.finished(), Step::Restock(Some(song(22))));
    assert_eq!(now(&queue), 22);

    // A dislike leads to the line too, and undoing it back.
    let _ = queue.restock(picks(24..=26), 0);
    line_up(&mut queue, [14]);
    assert_eq!(queue.dislike(20_000, |_| false), play(14));
    assert_eq!(queue.undo_dislike(), play(22));
}

#[test]
fn the_line_helps_out_when_the_roaming_has_nothing() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(1..=3), 0);
    assert_eq!(queue.finished(), Step::Restock(Some(song(2))));
    assert_eq!(queue.finished(), Step::Restock(Some(song(3))));
    assert_eq!(queue.finished(), Step::Restock(None));
    assert_eq!(queue.line_up(candidates([11, 12]), playlist(2)), play(11));
    assert_eq!(line(&queue), [12]);
    // The answer comes in time now, and interrupts nothing.
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    assert_eq!(queue.finished(), play(12));
    assert_eq!(queue.finished(), play(4));
}

#[test]
fn previous_leads_back_through_the_line_and_next_again() {
    for mode in [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=5, 1);
        let ahead = upcoming(&queue);
        line_up(&mut queue, [11, 12]);
        let there = [11, 12, ahead[0], ahead[1]];
        for song in there {
            assert_eq!(queue.finished(), play(song));
        }
        for song in [ahead[0], 12, 11, 2] {
            assert_eq!(queue.preceding(), Some(Track::Song(SongId(song))));
            assert_eq!(queue.previous(), play(song), "{mode:?}");
        }
        assert_eq!(all(&queue), (2, vec![11, 12], ahead.clone()));
        for song in there {
            assert_eq!(queue.next(0), play(song), "{mode:?}");
        }
    }
}

#[test]
fn the_line_can_be_changed_on_its_own() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    line_up(&mut queue, [11, 12, 13, 14, 2]);
    let shift = |queue: &mut Queue, id, to| {
        queue.move_upcoming(Section::Line, song(id), Section::Line, to);
    };
    shift(&mut queue, 13, 0);
    assert_eq!(line(&queue), [13, 11, 12, 14, 2]);
    shift(&mut queue, 13, 3);
    assert_eq!(line(&queue), [11, 12, 14, 13, 2]);
    shift(&mut queue, 11, 99);
    assert_eq!(line(&queue), [12, 14, 13, 2, 11]);
    // Places are those one can see.
    queue.update([judged(14, BLOCKED)]);
    shift(&mut queue, 11, 1);
    assert_eq!(line(&queue), [12, 11, 13, 2]);
    // What is not in line does not get there like this.
    shift(&mut queue, 3, 0);
    assert_eq!(line(&queue), [12, 11, 13, 2]);

    queue.remove(Section::Line, [song(2), song(12), song(3)]);
    assert_eq!(all(&queue), (1, vec![11, 13], vec![2, 3]));
    queue.remove(Section::List, [song(2), song(11)]);
    assert_eq!(all(&queue), (1, vec![11, 13], vec![3]));

    assert_eq!(queue.jump(Section::Line, song(11)), play(11));
    assert_eq!(line(&queue), [13]);
    assert_eq!(queue.jump(Section::Line, song(3)), Step::Stay);
    assert_eq!(queue.jump(Section::List, song(3)), play(3));
    assert_eq!(all(&queue), (3, vec![13], vec![1]));

    queue.clear(Section::Line);
    assert_eq!(all(&queue), (3, vec![], vec![1]));
    line_up(&mut queue, [11]);
    queue.clear(Section::List);
    assert_eq!(all(&queue), (3, vec![11], vec![]));
}

#[test]
fn picking_a_song_in_line_passes_over_those_before_it() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    line_up(&mut queue, [11, 12, 13, 14]);
    queue.update([judged(12, BLOCKED)]);
    assert_eq!(queue.jump(Section::Line, song(13)), play(13));
    assert_eq!(all(&queue), (13, vec![14], vec![2, 3]));
    // Also the one that could not play: its turn is over.
    queue.update([judged(12, Playability::Playable)]);
    assert_eq!(line(&queue), [14]);
    // They were not heard, so the way back does not lead through them.
    assert_eq!(queue.previous(), play(1));
    assert_eq!(all(&queue), (1, vec![13, 14], vec![2, 3]));

    // One that cannot be picked moves nothing.
    queue.update([judged(14, BLOCKED)]);
    assert_eq!(queue.jump(Section::Line, song(14)), Step::Stay);
    assert_eq!(queue.jump(Section::Line, song(2)), Step::Stay);
    assert_eq!(line(&queue), [13]);
}

#[test]
fn a_song_dragged_into_the_line_is_one_the_user_added() {
    let mut queue = playing(PlayMode::LoopAll, 1..=4, 0);
    line_up(&mut queue, [11, 12, 4]);
    let drag = |queue: &mut Queue, id, to| {
        queue.move_upcoming(Section::List, song(id), Section::Line, to);
    };
    drag(&mut queue, 3, 1);
    assert_eq!(all(&queue), (1, vec![11, 3, 12, 4], vec![2, 4]));
    // The other one of the same song makes room.
    drag(&mut queue, 4, 0);
    assert_eq!(all(&queue), (1, vec![4, 11, 3, 12], vec![2]));
    assert_eq!(origin(queue.line().next()), playlist(1).origin);
    assert!(queue.line().all(|entry| !entry.whole_list));
    // Not the current one, although the list goes round.
    drag(&mut queue, 1, 0);
    assert_eq!(all(&queue), (1, vec![4, 11, 3, 12], vec![2]));

    for _ in 0..4 {
        let _ = queue.finished();
    }
    // Once played they are gone from both.
    assert_eq!(all(&queue), (12, vec![], vec![2, 1]));
}

#[test]
fn a_song_dragged_into_the_list_stays_there() {
    for mode in [PlayMode::LoopAll, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=4, 0);
        let mut ahead = upcoming(&queue);
        line_up(&mut queue, [11, 12, 1, ahead[0]]);
        let drag = |queue: &mut Queue, id, to| {
            queue.move_upcoming(Section::Line, song(id), Section::List, to);
        };
        drag(&mut queue, 11, 2);
        ahead.insert(2, 11);
        assert_eq!(all(&queue), (1, vec![12, 1, ahead[0]], ahead.clone()));
        let entry = queue.upcoming().nth(2);
        assert_eq!(origin(entry), playlist(2).origin);
        // The list has its own of this one, which moves.
        let first = ahead.remove(0);
        drag(&mut queue, first, 1);
        ahead.insert(1, first);
        assert_eq!(all(&queue), (1, vec![12, 1], ahead.clone()));
        // The list stands at that song: there is no place for it.
        drag(&mut queue, 1, 0);
        assert_eq!(line(&queue), [12, 1]);

        // Between two songs of the list too.
        let _ = queue.finished();
        drag(&mut queue, 1, 0);
        ahead.insert(0, 1);
        assert_eq!((line(&queue), &upcoming(&queue)[..5]), (vec![], &ahead[..]));
        assert_eq!(queue.finished(), play(1));
    }

    // Roaming has no list.
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(1..=3), 0);
    line_up(&mut queue, [11]);
    queue.move_upcoming(Section::Line, song(11), Section::List, 0);
    assert_eq!(line(&queue), [11]);
}

#[test]
fn both_ways_of_adding_can_be_mixed() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    let _ = queue.play_next(candidates([21]), playlist(3));
    let _ = queue.play_next(candidates([22]), playlist(3));
    line_up(&mut queue, [11, 12]);
    assert_eq!(all(&queue), (1, vec![11, 12], vec![22, 21, 2, 3]));
    // Next is next, also with others in line.
    let _ = queue.play_next(candidates([23, 12, 1]), playlist(3));
    assert_eq!(all(&queue), (1, vec![23, 12, 11], vec![22, 21, 2, 3]));
    let _ = queue.play_last(candidates([31, 11]), playlist(3));
    assert_eq!(line(&queue), [23, 12, 11]);
    assert_eq!(upcoming(&queue), [22, 21, 2, 3, 31, 11]);

    // With the last one of the line playing, next is in the list again.
    for _ in 0..3 {
        let _ = queue.finished();
    }
    let _ = queue.play_next(candidates([24]), playlist(3));
    assert_eq!(all(&queue).1, [0; 0]);
    assert_eq!(queue.finished(), play(24));
    assert_eq!(queue.finished(), play(22));
}

#[test]
fn blocked_songs_do_not_play_from_the_line() {
    let mut queue = playing(PlayMode::Sequence, 1..=2, 0);
    let tracks = [judged(11, BLOCKED), SongId(12).into(), SongId(13).into()];
    let _ = queue.line_up(tracks, playlist(2));
    assert_eq!(line(&queue), [12, 13]);
    queue.update([judged(12, BLOCKED)]);
    assert_eq!(
        (line(&queue), queue.following()),
        (vec![13], Some(song(13)))
    );
    assert_eq!(queue.jump(Section::Line, song(12)), Step::Stay);
    assert_eq!(queue.finished(), play(13));
    // It is known of the current one too, and neither is forgotten with a list.
    queue.update([judged(13, BLOCKED)]);
    assert_eq!(queue.finished(), play(2));
    let _ = queue.play(candidates(5..=6), None, playlist(3));
    assert_eq!(line(&queue), [0; 0]);
    queue.update([judged(12, Playability::Playable)]);
    assert_eq!(line(&queue), [12]);
}

#[test]
fn failing_songs_in_line_are_over_and_the_list_has_its_chance() {
    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    line_up(&mut queue, [11, 12, 13]);
    // However many fail, the list was not tried yet.
    let steps: Vec<_> = (0..5).map(|_| queue.failed()).collect();
    assert_eq!(steps[..4], [11, 12, 13, 2].map(play));
    assert_eq!(steps[4], Step::Stop(Stop::Failures));

    let mut queue = Queue::new(1);
    let _ = queue.line_up(candidates([11, 12]), playlist(2));
    assert_eq!(queue.failed(), play(12));
    assert!(matches!(queue.failed(), Step::Stop(_)));
}

#[test]
fn a_replacement_keeps_the_place_in_line() {
    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    line_up(&mut queue, [11, 12, 13]);
    assert_eq!(queue.replace(song(12), SongId(13)), Step::Stay);
    assert_eq!(line(&queue), [11, 13]);
    let _ = queue.finished();
    assert_eq!(queue.replace(song(11), SongId(14)), play(14));
    assert_eq!(all(&queue), (14, vec![13], vec![2, 1]));
    assert_eq!(origin(queue.current()), playlist(2).origin);
}

#[test]
fn the_scene_is_that_of_where_it_was_added_from() {
    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    let source = Source {
        scene: Scene::Search,
        ..playlist(2)
    };
    let _ = queue.line_up(candidates([1, 11]), source);
    assert_eq!(queue.scene(song(1)), Scene::Liked, "the one that plays");
    assert_eq!(queue.scene(song(11)), Scene::Search);
    let _ = queue.finished();
    assert_eq!(queue.scene(song(1)), Scene::Search);
}

#[test]
fn the_line_is_saved_with_the_queue() {
    for mode in PlayMode::ALL {
        let mut queue = playing(mode, 1..=5, 1);
        line_up(&mut queue, [11, 12, 13]);
        let _ = queue.next(0);
        let _ = queue.next(0);
        let json = serde_json::to_string(&queue).unwrap();
        let mut loaded: Queue = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, queue);
        assert_eq!(all(&loaded).0, 12);
        assert_eq!(loaded.preceding(), Some(song(11)));
        for _ in 0..12 {
            assert_eq!(loaded.next(0), queue.next(0));
        }
    }
}

#[test]
fn a_file_from_before_there_was_a_line_can_be_read() {
    let mut queue = playing(PlayMode::Shuffle, 1..=4, 1);
    let _ = queue.next(0);
    let mut value = serde_json::to_value(&queue).unwrap();
    assert_eq!(value["past"], json!([{ "song": 2 }]));
    for new in ["line", "podcasts"] {
        value.as_object_mut().unwrap().remove(new).unwrap();
    }
    for new in ["next", "origin"] {
        let lineup = value["lineup"].as_object_mut().unwrap();
        lineup.remove(new).unwrap();
    }
    let loaded: Queue = serde_json::from_value(value).unwrap();
    assert_eq!(all(&loaded), all(&queue));
    assert_eq!((queue.place().is_some(), loaded.place()), (true, None));
    assert_eq!(loaded.preceding(), Some(song(2)));
}

#[test]
fn a_damaged_line_does_not_make_an_impossible_queue() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 1);
    line_up(&mut queue, [11, 12]);
    let _ = queue.next(0);
    let good = serde_json::to_value(&queue).unwrap();
    let load = |change: fn(&mut serde_json::Value)| {
        let mut value = good.clone();
        change(&mut value);
        serde_json::from_value::<Queue>(value).unwrap()
    };
    let queue = load(|v| v["line"]["current"] = json!(null));
    assert_eq!(all(&queue), (2, vec![12], vec![3, 1]));
    let queue = load(|v| v["lineup"]["next"] = json!(null));
    assert_eq!(all(&queue), (11, vec![12], vec![3, 1, 2]));
    let queue = load(|v| v["lineup"]["next"] = json!(u32::MAX));
    assert_eq!(all(&queue), (11, vec![12], vec![1, 2, 3]));
    let queue = load(|v| {
        let twice = v["line"]["waiting"][0].clone();
        v["line"]["waiting"].as_array_mut().unwrap().push(twice);
    });
    assert_eq!(line(&queue), [12]);
    // With nothing else left, the first in line is what plays.
    let queue = load(|v| {
        v["line"]["current"] = json!(null);
        v["lineup"]["list"] = json!([]);
    });
    assert_eq!(all(&queue), (12, vec![], vec![]));
}

/// Random operations against a naive line: a list of songs that things are put
/// into and taken out of. What it shows of both parts has to be what plays.
struct Run {
    queue: Queue,
    rng: Rng,
    now: i64,
    /// What the list holds, unless the heartbeat mode or roaming has its own.
    list: HashSet<Track>,
}

impl Run {
    fn some(&mut self) -> Vec<Candidate> {
        let count = self.rng.usize(..4);
        let mut one = || song(self.rng.u64(1..30)).into();
        (0..count).map(|_| one()).collect()
    }

    /// One that the section shows, if it shows any.
    fn any(&mut self, section: Section) -> Track {
        let shown: Vec<_> = match section {
            Section::Line => self.queue.line().map(|entry| entry.track).collect(),
            Section::List => self.queue.upcoming().map(|entry| entry.track).collect(),
        };
        let other = song(self.rng.u64(1..30));
        self.rng.choice(shown).unwrap_or(other)
    }

    fn section(&mut self) -> Section {
        if self.rng.bool() {
            Section::Line
        } else {
            Section::List
        }
    }

    fn step(&mut self) {
        self.now += 1000;
        let queue = &self.queue;
        let current = queue.track();
        let lined_up = queue.line.current.is_some();
        let shown: Vec<_> = queue.line().map(|entry| entry.track).collect();
        let first = shown.first().copied();
        let has_own_list = |queue: &Queue| queue.roaming || queue.heart.is_some();
        let had_own_list = has_own_list(queue);
        let plays = |queue: &Queue, track: &Track| !queue.blocked.contains_key(track);
        let mut expected = shown.clone();
        let mut line_is_known = true;
        match self.rng.u8(..100) {
            0..20 => {
                let to = first.or_else(|| self.queue.next_track());
                let step = self.queue.next(self.now);
                if let Some(track) = to.filter(|_| !self.queue.roaming || first.is_some()) {
                    assert_eq!(step, Step::Play(track));
                }
                expected.drain(..first.map_or(0, |_| 1));
            }
            20..32 => {
                let following = self.queue.following();
                let repeats = self.queue.starts_over();
                let step = self.queue.finished();
                if let Step::Play(track) = step {
                    assert_eq!(Some(track), following);
                }
                if !repeats {
                    expected.drain(..first.map_or(0, |_| 1));
                }
            }
            32..36 => {
                let _ = self.queue.failed();
                expected.drain(..first.map_or(0, |_| 1));
            }
            36..46 => {
                let back = self.queue.preceding();
                let step = self.queue.previous();
                assert_eq!(step, back.map_or(Step::Stay, Step::Play));
                if let Some(left) = current.filter(|_| back.is_some()) {
                    if lined_up {
                        expected.retain(|track| *track != left);
                        if plays(&self.queue, &left) {
                            expected.insert(0, left);
                        }
                    } else if plays(&self.queue, &left) {
                        assert_eq!(self.queue.next_track(), Some(left));
                    }
                }
            }
            46..58 => {
                let tracks = self.some();
                for candidate in &tracks {
                    let track = candidate.track;
                    if plays(&self.queue, &track) && !expected.contains(&track) {
                        expected.push(track);
                    }
                }
                let step = self.queue.line_up(tracks, playlist(2));
                if let Step::Play(track) = step {
                    assert_eq!(track, expected.remove(0));
                }
            }
            58..64 => {
                let tracks = self.some();
                let mut new: Vec<Track> = Vec::new();
                for candidate in &tracks {
                    let track = candidate.track;
                    if plays(&self.queue, &track) && !new.contains(&track) {
                        new.push(track);
                    }
                }
                if self.rng.bool() {
                    let to_line = !self.queue.line.waiting.is_empty();
                    let _ = self.queue.play_next(tracks, playlist(2));
                    if to_line {
                        new.retain(|track| Some(*track) != current);
                        expected.retain(|track| !new.contains(track));
                        expected.splice(..0, new);
                    } else {
                        self.list.extend(new);
                    }
                } else {
                    let _ = self.queue.play_last(tracks, playlist(2));
                    self.list.extend(new);
                }
            }
            64..70 => {
                let section = self.section();
                let track = self.any(section);
                let step = self.queue.jump(section, track);
                let at = expected.iter().position(|other| *other == track);
                if section == Section::Line {
                    assert_eq!(step, at.map_or(Step::Stay, |_| Step::Play(track)));
                    expected.drain(..at.map_or(0, |at| at + 1));
                }
            }
            70..74 => {
                let section = self.section();
                let track = self.any(section);
                let stands_at = self.queue.stands_at();
                self.queue.remove(section, [track]);
                match section {
                    Section::Line => expected.retain(|other| *other != track),
                    Section::List if stands_at != Some(track) => {
                        self.list.remove(&track);
                    }
                    Section::List => {}
                }
            }
            74..86 => {
                let (from, to) = (self.section(), self.section());
                let (track, place) = (self.any(from), self.rng.usize(..8));
                let listed: Vec<_> = self.queue.upcoming().map(|entry| entry.track).collect();
                let is_shown = match from {
                    Section::Line => shown.contains(&track),
                    Section::List => listed.contains(&track),
                };
                let has_place = !self.queue.roaming && self.queue.stands_at() != Some(track);
                self.queue.move_upcoming(from, track, to, place);
                if is_shown && (to == Section::Line || has_place) {
                    if from == Section::Line || to == Section::Line {
                        expected.retain(|other| *other != track);
                    }
                    if to == Section::Line {
                        expected.insert(place.min(expected.len()), track);
                        if from == Section::List {
                            self.list.remove(&track);
                        }
                    } else {
                        self.list.insert(track);
                        let mut listed = listed;
                        listed.retain(|other| *other != track);
                        listed.insert(place.min(listed.len()), track);
                        let now = self.queue.upcoming().map(|entry| entry.track);
                        assert!(now.eq(listed));
                    }
                }
                assert_eq!(self.queue.track(), current);
            }
            86..90 => {
                self.queue.set_mode(PlayMode::ALL[self.rng.usize(..4)]);
                assert_eq!(self.queue.track(), current);
            }
            90..92 => {
                let blocked = self.rng.bool();
                let play = if blocked {
                    BLOCKED
                } else {
                    Playability::Playable
                };
                self.queue.update([judged(self.rng.u64(1..30), play)]);
                line_is_known = false;
            }
            92..94 => {
                let liked = self.some();
                if let Some(seed) = self.queue.start_heartbeat(liked) {
                    let answer = picks((0..5).map(|_| self.rng.u64(1..60)));
                    let _ = self.queue.finish_heartbeat(seed, answer);
                }
                assert_eq!(self.queue.track(), current);
            }
            94 => {
                let _ = self.queue.start_roam(vec![]);
            }
            95 | 96 => {
                let answer = picks((0..5).map(|_| self.rng.u64(1..60)));
                let _ = self.queue.restock(answer, self.now);
                // An answer may be what the line was waiting for.
                line_is_known = false;
            }
            97 => {
                let list = candidates((0..8).map(|_| self.rng.u64(1..30)));
                let tracks: Vec<_> = list.iter().map(|one| one.track).collect();
                let known: Vec<_> = tracks
                    .into_iter()
                    .filter(|track| plays(&self.queue, track))
                    .collect();
                if self.queue.play(list, None, playlist(1)).is_ok() {
                    self.list = known.into_iter().collect();
                }
            }
            98 if self.rng.u8(..4) == 0 => {
                self.queue.clear(Section::Line);
                expected.clear();
            }
            _ => {
                let json = serde_json::to_string(&self.queue).unwrap();
                let loaded: Queue = serde_json::from_str(&json).unwrap();
                assert_eq!(loaded.track(), current);
                assert!(loaded.upcoming().eq(self.queue.upcoming()));
                self.queue = loaded;
            }
        }
        if line_is_known {
            let shown: Vec<_> = self.queue.line().map(|entry| entry.track).collect();
            assert_eq!(shown, expected);
        }
        let list: HashSet<_> = self.queue.lineup.list.iter().copied().collect();
        assert_eq!(list.len(), self.queue.lineup.list.len());
        if had_own_list || has_own_list(&self.queue) {
            self.list = list;
        } else {
            assert_eq!(list, self.list, "a track was lost or came from nowhere");
        }
        self.check();
    }

    /// All that is shown plays, in that order.
    fn check(&self) {
        let queue = &self.queue;
        assert_eq!(
            queue.lineup.next.is_some(),
            queue.line.current.is_some() && !queue.roaming
        );
        let mut ahead = queue.clone();
        for (at, entry) in queue.line().chain(queue.upcoming()).enumerate() {
            let now = self.now + 1000 * (at as i64 + 1);
            assert_eq!(ahead.next(now), Step::Play(entry.track));
        }
    }
}

#[test]
fn random_operations_keep_the_line_in_order() {
    for seed in 0..4 {
        let mut run = Run {
            queue: Queue::new(seed),
            rng: Rng::with_seed(seed + 200),
            now: 0,
            list: HashSet::new(),
        };
        for _ in 0..20_000 {
            run.step();
        }
    }
}

#[test]
fn a_song_from_the_line_goes_on_after_loading_with_the_heartbeat_mode() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    line_up(&mut queue, [11]);
    let _ = queue.finished();
    let seed = queue.start_heartbeat(candidates([11])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101]));
    // The list is empty for a good reason, and not because of the file.
    queue.clear(Section::List);
    let json = serde_json::to_string(&queue).unwrap();
    let loaded: Queue = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded, queue);
}
