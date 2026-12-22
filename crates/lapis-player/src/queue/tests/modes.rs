use std::collections::BTreeSet;

use super::*;

#[test]
fn a_sequence_ends_with_its_last_song() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 1);
    assert_eq!(queue.finished(), play(3));
    assert_eq!((upcoming(&queue), queue.following()), (vec![], None));
    // The button does not stop the music, the end of the song does.
    assert_eq!(queue.next(0), Step::Stay);
    assert_eq!(queue.finished(), Step::Stop(Stop::End));
    assert_eq!(now(&queue), 3);

    assert_eq!(queue.previous(), play(2));
    assert_eq!(queue.previous(), play(1));
    assert_eq!(queue.previous(), Step::Stay);
}

#[test]
fn a_loop_goes_round_both_ways() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 2);
    assert_eq!(queue.finished(), play(1));
    assert_eq!(queue.previous(), play(3));
    assert_eq!(queue.next(0), play(1));
}

#[test]
fn repeating_one_song_ends_when_the_user_presses_next() {
    let mut queue = playing(PlayMode::LoopOne, 1..=3, 1);
    assert_eq!(queue.following(), Some(song(2)));
    assert_eq!(queue.finished(), play(2));
    assert_eq!(queue.finished(), play(2));
    assert_eq!(upcoming(&queue), [3, 1]);
    assert_eq!(queue.next(0), play(3));
    assert_eq!(queue.finished(), play(3));
    assert_eq!(queue.previous(), play(2));
    // One that does not play is not tried over and over.
    assert_eq!(queue.failed(), play(3));
}

#[test]
fn a_single_song_starts_over_unless_in_sequence() {
    for mode in [PlayMode::LoopAll, PlayMode::LoopOne, PlayMode::Shuffle] {
        let mut queue = playing(mode, [1], 0);
        assert_eq!(
            (upcoming(&queue), queue.following()),
            (vec![], Some(song(1)))
        );
        assert_eq!(queue.finished(), play(1));
        assert_eq!(queue.next(0), play(1));
        assert_eq!(queue.failed(), Step::Stop(Stop::Failures));
    }
}

#[test]
fn a_shuffled_round_plays_everything_once() {
    let mut queue = playing(PlayMode::Shuffle, 1..=20, 4);
    let mut orders = BTreeSet::new();
    for _ in 0..5 {
        // The last song of a round is the first of the next.
        let round = upcoming(&queue);
        orders.insert(round.clone());
        let mut heard = BTreeSet::from([now(&queue)]);
        for id in round {
            assert_eq!(queue.finished(), play(id));
            heard.insert(id);
        }
        assert_eq!(heard, (1..=20).collect());
    }
    assert_eq!(orders.len(), 5, "every round has an order of its own");
}

#[test]
fn play_all_shuffled_starts_anywhere() {
    let firsts: BTreeSet<_> = (0..50)
        .map(|seed| {
            let mut queue = Queue::new(seed);
            queue.set_mode(PlayMode::Shuffle);
            let _ = queue.play(candidates(1..=5), None, playlist(1));
            now(&queue)
        })
        .collect();
    assert_eq!(firsts, (1..=5).collect());
}

#[test]
fn shuffled_previous_leads_through_what_really_played() {
    let mut queue = playing(PlayMode::Shuffle, 1..=5, 0);
    let mut played = vec![1];
    // Two rounds and a half, with a song picked by hand in between.
    for step in 0..11 {
        let next = upcoming(&queue);
        if step == 4 {
            let _ = queue.jump(Section::List, song(next[2]));
        } else {
            let _ = queue.next(0);
        }
        played.push(now(&queue));
    }
    let mut back = played.clone();
    back.pop();
    while let Some(id) = back.pop() {
        assert_eq!(queue.previous(), play(id));
    }
    assert_eq!(queue.previous(), Step::Stay);
}

#[test]
fn next_after_previous_leads_back() {
    let mut queue = playing(PlayMode::Shuffle, 1..=8, 0);
    let _ = queue.next(0);
    let _ = queue.next(0);
    let (here, after) = (now(&queue), upcoming(&queue));
    let _ = queue.previous();
    assert_eq!(upcoming(&queue)[0], here);
    assert_eq!(queue.next(0), play(here));
    assert_eq!(upcoming(&queue), after);
}

#[test]
fn shuffling_remembers_what_played_before_it() {
    let mut queue = playing(PlayMode::LoopAll, 1..=9, 2);
    let _ = queue.jump(Section::List, song(7));
    queue.set_mode(PlayMode::Shuffle);
    assert_eq!(now(&queue), 7);
    assert_eq!(queue.previous(), play(3));
    assert_eq!(queue.next(0), play(7));
}

#[test]
fn a_picked_song_leaves_the_rest_of_the_round_to_come() {
    let mut queue = playing(PlayMode::Shuffle, 1..=6, 0);
    let mut next = upcoming(&queue);
    assert_eq!(queue.jump(Section::List, song(next[3])), play(next[3]));
    next.remove(3);
    assert_eq!(upcoming(&queue), next);
}

#[test]
fn back_in_sequence_the_list_goes_on_from_the_current_song() {
    let mut queue = playing(PlayMode::Shuffle, 1..=30, 0);
    while !(5..25).contains(&now(&queue)) {
        let _ = queue.next(0);
    }
    let current = now(&queue);
    queue.set_mode(PlayMode::Sequence);
    assert_eq!(upcoming(&queue), (current + 1..=30).collect::<Vec<_>>());
    queue.set_mode(PlayMode::LoopOne);
    assert_eq!(queue.next(0), play(current + 1));
}

#[test]
fn choosing_the_same_mode_again_does_not_reshuffle() {
    let mut queue = playing(PlayMode::Shuffle, 1..=30, 0);
    let before = queue.clone();
    queue.set_mode(PlayMode::Shuffle);
    assert_eq!(queue, before);
}

#[test]
fn a_song_that_turns_out_blocked_is_skipped_and_comes_back_when_it_plays() {
    for mode in [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=6, 0);
        let next = upcoming(&queue);
        queue.update([judged(next[1], BLOCKED), judged(88, BLOCKED)]);
        assert_eq!(upcoming(&queue), [&next[..1], &next[2..]].concat());
        // What is not in the queue is none of its business.
        assert_eq!(queue.blocked.len(), 1);
        queue.update([judged(next[1], Playability::Playable)]);
        assert_eq!(upcoming(&queue), next, "{mode:?}");
    }
}

#[test]
fn the_current_song_can_turn_out_blocked() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    queue.update([judged(1, BLOCKED)]);
    assert_eq!(now(&queue), 1);
    assert_eq!(queue.failed(), play(2));
    assert_eq!(upcoming(&queue), [3]);
    // It is not something one heard.
    queue.set_mode(PlayMode::Shuffle);
    assert_eq!(queue.preceding(), None);
}

#[test]
fn a_blocked_last_song_of_a_round_does_not_end_the_shuffle() {
    let mut queue = playing(PlayMode::Shuffle, 1..=3, 0);
    let next = upcoming(&queue);
    let _ = queue.next(0);
    queue.update([judged(next[1], BLOCKED)]);
    assert_eq!(upcoming(&queue), [1]);
}

#[test]
fn failures_in_a_row_come_to_an_end() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 1);
    assert_eq!(queue.failed(), play(3));
    assert_eq!(queue.failed(), play(1));
    assert_eq!(queue.failed(), Step::Stop(Stop::Failures));

    let mut queue = playing(PlayMode::Shuffle, 1..=500, 0);
    let skipped = (0..).take_while(|_| queue.failed() != Step::Stop(Stop::Failures));
    assert_eq!(skipped.count(), 99);
}

#[test]
fn a_song_that_played_starts_the_count_of_failures_anew() {
    type Act = fn(&mut Queue) -> Step;
    let acts: [Act; 4] = [
        |queue| queue.finished(),
        |queue| queue.next(0),
        |queue| queue.previous(),
        |queue| queue.jump(Section::List, song(3)),
    ];
    for act in acts {
        let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
        let _ = queue.failed();
        let _ = queue.failed();
        let _ = act(&mut queue);
        assert!(matches!(queue.failed(), Step::Play(_)));
        assert!(matches!(queue.failed(), Step::Play(_)));
        assert_eq!(queue.failed(), Step::Stop(Stop::Failures));
    }
}

#[test]
fn a_failing_last_song_ends_a_sequence() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 2);
    assert_eq!(queue.failed(), Step::Stop(Stop::End));
}

#[test]
fn nothing_happens_in_an_empty_queue() {
    let mut queue = Queue::new(1);
    for mode in PlayMode::ALL {
        queue.set_mode(mode);
        assert_eq!(queue.next(0), Step::Stay);
        assert_eq!(queue.previous(), Step::Stay);
        assert_eq!(queue.finished(), Step::Stay);
        assert_eq!(queue.failed(), Step::Stay);
        assert_eq!(queue.jump(Section::List, song(1)), Step::Stay);
        assert_eq!((queue.following(), queue.preceding()), (None, None));
        queue.clear(Section::List);
        assert_eq!(queue.start_heartbeat(candidates([1])), None);
    }
}

// The heartbeat mode.

/// Heartbeat mode from the song at `start` in 1..=9, with 101..=104 as answer.
fn heartbeat(mode: PlayMode, start: usize) -> Queue {
    let mut queue = playing(mode, 1..=9, start);
    let seed = queue.start_heartbeat(candidates([50, 51])).unwrap();
    assert_eq!(
        queue.finish_heartbeat(seed, picks(101..=104)),
        Heartbeat::Started
    );
    queue
}

#[test]
fn a_liked_song_that_plays_is_the_seed() {
    let mut queue = playing(PlayMode::LoopAll, 1..=4, 1);
    let seed = queue.start_heartbeat(candidates([9, 2, 8]));
    let expected = Seed {
        song: SongId(2),
        was_playing: true,
    };
    assert_eq!(seed, Some(expected));
    assert_eq!(queue.heartbeat(), seed);
    // One question at a time.
    assert_eq!(queue.start_heartbeat(candidates([9, 2, 8])), None);
}

#[test]
fn otherwise_a_liked_song_that_plays_is_picked_at_random() {
    let mut seeds = BTreeSet::new();
    for random in 0..60 {
        let mut queue = Queue::new(random);
        let _ = queue.play(candidates(1..=4), None, playlist(1));
        let mut liked = candidates([21, 22, 23]);
        liked.push(judged(24, BLOCKED));
        let seed = queue.start_heartbeat(liked).unwrap();
        assert!(!seed.was_playing);
        seeds.insert(seed.song.0);
    }
    assert_eq!(seeds, BTreeSet::from([21, 22, 23]));

    let mut queue = playing(PlayMode::LoopAll, 1..=4, 1);
    assert_eq!(queue.start_heartbeat([]), None);
    assert_eq!(queue.start_heartbeat([judged(24, BLOCKED)]), None);
    assert_eq!(queue.mode(), PlayMode::LoopAll);
}

#[test]
fn the_queue_goes_on_until_the_recommendations_arrive() {
    let mut queue = playing(PlayMode::Sequence, 1..=5, 1);
    let seed = queue.start_heartbeat(candidates([50])).unwrap();
    assert_eq!(queue.mode(), PlayMode::Heartbeat);
    assert_eq!(upcoming(&queue), [3, 4, 5]);
    assert_eq!(queue.finished(), play(3));

    // The current song, the seed, repeated and blocked ones are left out.
    let mut answer: Vec<_> = [101, 3, 50, 102, 101, 103].map(|id| pick(id, true)).into();
    answer[3].recommended = false;
    answer[5].play = Some(BLOCKED);
    assert_eq!(
        queue.finish_heartbeat(seed, Some(answer)),
        Heartbeat::Started
    );
    assert_eq!((now(&queue), upcoming(&queue)), (3, vec![101, 102]));
    let marks: Vec<_> = queue
        .upcoming()
        .map(|entry| (entry.recommended, entry.alg.unwrap().to_string()))
        .collect();
    assert_eq!(marks, [(true, "alg 101".into()), (false, "alg 102".into())]);
    assert!(!queue.current().unwrap().recommended);
    // From the last back to the first.
    let _ = queue.finished();
    let _ = queue.finished();
    assert_eq!(queue.finished(), play(3));
}

#[test]
fn a_failed_heartbeat_leaves_the_queue_to_loop() {
    let useless = [None, Some(vec![]), picks([2, 50])];
    for answer in useless {
        let mut queue = playing(PlayMode::Shuffle, 1..=4, 1);
        let seed = queue.start_heartbeat(candidates([50])).unwrap();
        assert_eq!(queue.finish_heartbeat(seed, answer), Heartbeat::Failed);
        assert_eq!((queue.mode(), queue.heartbeat()), (PlayMode::LoopAll, None));
        assert_eq!((now(&queue), upcoming(&queue)), (2, vec![3, 4, 1]));
    }
}

#[test]
fn an_answer_nobody_waits_for_changes_nothing() {
    type Act = fn(&mut Queue);
    let acts: [Act; 4] = [
        |queue| queue.set_mode(PlayMode::LoopAll),
        |queue| queue.leave_heartbeat(),
        |queue| {
            let _ = queue.play(candidates([7, 8]), None, playlist(2));
        },
        |queue| queue.reset(),
    ];
    for act in acts {
        let mut queue = playing(PlayMode::LoopAll, 1..=4, 1);
        let seed = queue.start_heartbeat(candidates([50])).unwrap();
        act(&mut queue);
        let before = queue.clone();
        assert_eq!(
            queue.finish_heartbeat(seed, picks([101])),
            Heartbeat::Outdated
        );
        assert_eq!(queue, before);
        assert_eq!(queue.mode(), PlayMode::LoopAll);
    }
}

#[test]
fn leaving_the_heartbeat_mode_returns_to_the_old_queue_after_the_current_song() {
    // With a recommended song playing: it goes in where the old queue stood.
    let mut queue = heartbeat(PlayMode::Sequence, 3);
    let _ = queue.next(0);
    let _ = queue.next(0);
    queue.leave_heartbeat();
    assert_eq!(queue.mode(), PlayMode::Sequence);
    assert_eq!((now(&queue), upcoming(&queue)), (102, vec![5, 6, 7, 8, 9]));
    assert_eq!(queue.finished(), play(5));

    // Still with the song it began with.
    let mut queue = heartbeat(PlayMode::Sequence, 3);
    queue.set_mode(PlayMode::LoopAll);
    assert_eq!(
        (now(&queue), upcoming(&queue)),
        (4, vec![5, 6, 7, 8, 9, 1, 2, 3])
    );

    // With a song that the old queue has too: on from its place there.
    let mut queue = playing(PlayMode::Sequence, 1..=9, 3);
    let seed = queue.start_heartbeat(candidates([50])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101, 7, 102]));
    let _ = queue.jump(Section::List, song(7));
    queue.leave_heartbeat();
    assert_eq!((now(&queue), upcoming(&queue)), (7, vec![8, 9]));
    assert_eq!(queue.lineup.list.len(), 9);
}

#[test]
fn leaving_the_heartbeat_mode_returns_to_the_same_shuffled_order() {
    let mut queue = playing(PlayMode::Shuffle, 1..=9, 3);
    let before = upcoming(&queue);
    let seed = queue.start_heartbeat(candidates([50])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks(101..=104));
    assert_eq!(upcoming(&queue), [101, 102, 103, 104]);
    let _ = queue.next(0);
    queue.leave_heartbeat();
    assert_eq!((now(&queue), upcoming(&queue)), (101, before));
}

#[test]
fn songs_added_during_the_heartbeat_mode_are_not_lost_with_it() {
    let mut queue = heartbeat(PlayMode::Sequence, 3);
    let _ = queue.play_next(candidates([70, 71, 6, 103]), playlist(2));
    assert!(queue.upcoming().nth(3).unwrap().recommended);
    let _ = queue.next(0);
    queue.leave_heartbeat();
    assert_eq!(now(&queue), 70);
    assert_eq!(upcoming(&queue), [71, 6, 103, 5, 7, 8, 9]);
}

#[test]
fn another_list_ends_the_heartbeat_mode() {
    let mut queue = heartbeat(PlayMode::Sequence, 3);
    let _ = queue.play(candidates([1, 2]), None, playlist(2));
    assert_eq!(
        (queue.mode(), queue.heartbeat()),
        (PlayMode::Sequence, None)
    );
    assert_eq!((now(&queue), upcoming(&queue)), (1, vec![2]));
}
