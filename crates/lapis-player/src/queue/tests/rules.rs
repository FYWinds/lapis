//! Rules that the random walk assumes to be correct.

use super::*;

fn line_up(queue: &mut Queue, ids: impl IntoIterator<Item = u64>) {
    assert_eq!(queue.line_up(candidates(ids), playlist(2)), Step::Stay);
}

#[test]
fn every_mode_ends_in_its_own_way() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 1);
    assert_eq!(queue.finished(), play(3));
    // "Next" does not stop playback, but the end of the last song does.
    assert_eq!(queue.next(0), Step::Stay);
    assert_eq!(queue.finished(), Step::Stop);
    assert_eq!(queue.previous(), play(2));
    assert_eq!(queue.previous(), play(1));
    assert_eq!(queue.previous(), Step::Stay);

    let mut queue = playing(PlayMode::LoopAll, 1..=3, 2);
    assert_eq!(queue.finished(), play(1));
    assert_eq!(queue.previous(), play(3));

    let mut queue = playing(PlayMode::LoopOne, 1..=3, 1);
    line_up(&mut queue, [11]);
    assert_eq!(queue.finished(), play(2));
    assert_eq!(queue.next(0), play(11));
    assert_eq!(queue.finished(), play(11));
    assert_eq!(queue.next(0), play(3));
    // A song that cannot be played is not repeated.
    assert_eq!(queue.failed(), play(1));
}

#[test]
fn episodes_play_in_order_to_the_end_whatever_the_mode() {
    for mode in [PlayMode::LoopAll, PlayMode::LoopOne, PlayMode::Shuffle] {
        let mut queue = Queue::new(3);
        queue.set_mode(mode);
        let list = [3, 2, 1].map(|id| episode(id).into());
        let _ = queue.play(list, None, playlist(1));
        for id in [2, 1] {
            assert_eq!(queue.finished(), Step::Play(episode(id)));
        }
        assert_eq!(queue.finished(), Step::Stop);
    }
    // An episode between songs does not repeat either.
    let mut queue = playing(PlayMode::LoopOne, 1..=2, 0);
    let _ = queue.play_next([episode(1).into()], playlist(2));
    assert_eq!(queue.next(0), Step::Play(episode(1)));
    assert_eq!(queue.finished(), play(2));
}

#[test]
fn shuffled_everything_plays_once_and_previous_leads_back_through_it() {
    let mut firsts = HashSet::new();
    for seed in 0..20 {
        let mut queue = Queue::new(seed);
        queue.set_mode(PlayMode::Shuffle);
        let _ = queue.play(candidates(1..=5), None, playlist(1));
        firsts.insert(now(&queue));
        let mut played = vec![now(&queue)];
        // The last song of a round counts as the first of the next one.
        for _ in 0..2 {
            let from = played.len() - 1;
            for _ in 0..4 {
                let _ = queue.finished();
                played.push(now(&queue));
            }
            let round: HashSet<_> = played[from..].iter().collect();
            assert_eq!(round.len(), 5);
        }
        played.pop();
        for id in played.into_iter().rev() {
            assert_eq!(queue.previous(), play(id));
        }
        assert_eq!(queue.previous(), Step::Stay);
    }
    assert_eq!(firsts.len(), 5, "playback starts at a random song");
}

#[test]
fn previous_leads_back_through_the_line_and_next_again() {
    for mode in [PlayMode::Sequence, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=5, 1);
        let ahead = upcoming(&queue);
        line_up(&mut queue, [11, 12]);
        let there = [11, 12, ahead[0], ahead[1]];
        for song in there {
            assert_eq!(queue.finished(), play(song));
        }
        for song in [ahead[0], 12, 11, 2] {
            assert_eq!(queue.previous(), play(song), "{mode:?}");
        }
        assert_eq!((line(&queue), upcoming(&queue)), (vec![11, 12], ahead));
        for song in there {
            assert_eq!(queue.next(0), play(song), "{mode:?}");
        }
    }
}

#[test]
fn a_track_can_wait_more_than_once() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    line_up(&mut queue, [11, 12, 11, 11]);
    // The current track, and one that is waiting.
    line_up(&mut queue, [1, 12]);
    assert_eq!(line(&queue), [11, 12, 11, 11, 1, 12]);
    let spots = queue.spots(Section::Line);

    // Only the chosen one is moved, removed or jumped to.
    queue.move_upcoming(spots[5], Section::Line, 0);
    assert_eq!(line(&queue), [12, 11, 12, 11, 11, 1]);
    let before = Arc::new(queue.clone());
    queue.remove([spots[2]]);
    assert_eq!(line(&queue), [12, 11, 12, 11, 1]);
    let removed = Removed::new(before.clone(), Arc::new(queue.clone()), false, 0);
    assert!(removed.tracks().eq([song(11)]) && queue.can_undo(&removed));
    queue.undo(&removed);
    assert_eq!(queue.spots(Section::Line), before.spots(Section::Line));
    assert!(!queue.can_undo(&removed));
    assert_eq!(queue.jump(spots[2]), play(11));
    assert_eq!(line(&queue), [11, 1]);

    // The one that is playing waits again after going back.
    assert_eq!(queue.next(0), play(11));
    assert_eq!(queue.following(), Some(song(1)));
    assert_eq!(queue.previous(), play(11));
    assert_eq!(line(&queue), [11, 1]);

    // One of them can move to the list, which has every track once.
    let _ = queue.play_next(candidates([11, 2]), playlist(2));
    assert_eq!(line(&queue), [11, 2, 11, 1]);
    queue.move_upcoming(in_line(&queue, 2), Section::List, 9);
    assert_eq!(
        (line(&queue), upcoming(&queue)),
        (vec![11, 11, 1], vec![3, 1, 2])
    );
    queue.move_upcoming(in_list(3), Section::Line, 0);
    queue.move_upcoming(in_list(1), Section::Line, 9);
    assert_eq!(
        (line(&queue), upcoming(&queue)),
        (vec![3, 11, 11, 1, 1], vec![2])
    );
    for id in [3, 11, 11, 1, 1, 2] {
        assert_eq!(queue.finished(), play(id));
    }
}

#[test]
fn failures_in_a_row_come_to_an_end() {
    type Act = fn(&mut Queue) -> Step;
    // Both of these reset the failure count.
    let acts: [Act; 2] = [|queue| queue.finished(), |queue| queue.next(0)];
    for act in acts {
        let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
        let _ = queue.failed();
        let _ = queue.failed();
        let _ = act(&mut queue);
        assert!(matches!(queue.failed(), Step::Play(_)));
        assert!(matches!(queue.failed(), Step::Play(_)));
        assert_eq!(queue.failed(), Step::Stop);
    }

    // Failures in the line do not count for the list.
    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    line_up(&mut queue, [11, 12, 13]);
    let steps: Vec<_> = (0..5).map(|_| queue.failed()).collect();
    assert_eq!(steps[..4], [11, 12, 13, 2].map(play));
    assert_eq!(steps[4], Step::Stop);
}

#[test]
fn leaving_the_heartbeat_mode_returns_to_the_place_in_the_old_list() {
    let heartbeat = || {
        let mut queue = playing(PlayMode::Sequence, 1..=6, 2);
        let seed = queue.start_heartbeat(candidates([50])).unwrap();
        let _ = queue.finish_heartbeat(seed, picks([101, 5, 102]));
        queue
    };
    let left_at = |song: u64| {
        let mut queue = heartbeat();
        while now(&queue) != song {
            let _ = queue.next(0);
        }
        queue.leave_heartbeat();
        assert_eq!((now(&queue), queue.mode()), (song, PlayMode::Sequence));
        upcoming(&queue)
    };
    assert_eq!(left_at(3), [4, 5, 6]);
    // A recommended song is inserted at the old position in the list. If the list
    // already contains the song, playback continues from there.
    assert_eq!(left_at(101), [4, 5, 6]);
    assert_eq!(left_at(5), [6]);

    // Tracks added by the user are kept, even after being replaced.
    let mut queue = heartbeat();
    let _ = queue.play_next(candidates([70, 71]), playlist(2));
    let _ = queue.replace(song(71), SongId(72));
    queue.leave_heartbeat();
    assert_eq!(upcoming(&queue), [70, 72, 4, 5, 6]);
}

#[test]
fn a_track_can_cut_in_without_ending_the_heartbeat_mode() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    let seed = queue.start_heartbeat(candidates([50])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101, 102, 103]));
    let cut_in = |queue: &mut Queue, id: u64| {
        assert_eq!(queue.cut_in(song(id).into(), playlist(2)), Ok(play(id)));
        assert_eq!((now(queue), queue.mode()), (id, PlayMode::Heartbeat));
    };
    cut_in(&mut queue, 7);
    assert_eq!(upcoming(&queue)[..3], [101, 102, 103]);
    // A recommended song is moved, and the ones before it are not skipped.
    cut_in(&mut queue, 103);
    assert_eq!(upcoming(&queue)[..2], [101, 102]);
    // The songs in the line stay there.
    line_up(&mut queue, [11, 12]);
    cut_in(&mut queue, 8);
    assert_eq!(line(&queue), [11, 12]);
    // One that is waiting plays now instead of later.
    cut_in(&mut queue, 12);
    assert_eq!(line(&queue), [11]);

    let blocked = queue.cut_in(judged(9, BLOCKED), playlist(2));
    assert!(matches!(blocked, Err(Refused::Blocked(_))));
    assert_eq!(now(&queue), 12);
}

#[test]
fn the_place_is_that_in_the_list_as_it_was_given() {
    let mut queue = Queue::new(1);
    let mut list = candidates(1..=6);
    list[1] = judged(2, BLOCKED);
    let _ = queue.play(list, Some(2), playlist(1));
    let place = |index| Place {
        index,
        count: 6,
        shuffled: false,
    };
    assert_eq!(queue.place(), Some(place(2)));
    queue.remove([in_list(1), in_list(4)]);
    let _ = queue.play_next(candidates([6]), playlist(1));
    let _ = queue.line_up(candidates([5]), playlist(1));
    // The user added both, so they have no place although the list contains them.
    for id in [5, 6] {
        assert_eq!(queue.next(0), play(id));
        assert_eq!(queue.place(), None);
    }
    assert_eq!(queue.next(0), play(5));
    assert_eq!(queue.place(), Some(place(4)));
}

#[test]
fn shuffled_the_place_is_that_in_the_round() {
    let mut queue = Queue::new(1);
    queue.set_mode(PlayMode::Shuffle);
    let mut list = candidates(1..=6);
    list[1] = judged(2, BLOCKED);
    let _ = queue.play(list, Some(5), playlist(1));
    let place = |index, count| {
        Some(Place {
            index,
            count,
            shuffled: true,
        })
    };
    for index in 0..4 {
        assert_eq!(queue.place(), place(index, 5));
        let _ = queue.finished();
    }
    // The next round is already known while the last song plays.
    assert_eq!(upcoming(&queue).len(), 4);
    let json = serde_json::to_string(&queue).unwrap();
    let mut queue: Queue = serde_json::from_str(&json).unwrap();
    assert_eq!(queue.place(), place(4, 5));
    for index in [3, 2] {
        let _ = queue.previous();
        assert_eq!(queue.place(), place(index, 5));
    }
    // Songs the user adds do not change the progress, removed ones do.
    let _ = queue.play_next(candidates([11]), playlist(2));
    assert_eq!(queue.place(), place(2, 5));
    assert_eq!(queue.next(0), play(11));
    assert_eq!(queue.place(), None);
    let next = upcoming(&queue)[0];
    queue.remove([in_list(next)]);
    let _ = queue.next(0);
    assert_eq!(queue.place(), place(3, 4));

    // Another mode starts a new round.
    let mut queue = playing(PlayMode::LoopAll, 1..=6, 3);
    queue.set_mode(PlayMode::Shuffle);
    assert_eq!(queue.place(), place(0, 6));
    // Reordering the next round does not add songs to this one.
    while queue.place() != place(5, 6) {
        let _ = queue.finished();
    }
    let last = *upcoming(&queue).last().unwrap();
    queue.move_upcoming(in_list(last), Section::List, 0);
    assert_eq!(upcoming(&queue)[0], last);
    assert_eq!(queue.place(), place(5, 6));
}

#[test]
fn a_list_is_played_through_after_one_round() {
    type Act = fn(&mut Queue) -> Step;
    let acts: [Act; 2] = [|queue| queue.finished(), |queue| queue.next(0)];
    for act in acts {
        for mode in [PlayMode::LoopAll, PlayMode::Shuffle] {
            for count in [1, 4] {
                let mut queue = playing(mode, 1..=count, 0);
                for index in 1..=count {
                    assert_eq!(queue.is_last(), index == count, "{mode:?}");
                    assert!(!queue.is_played_through(), "{mode:?}");
                    let _ = act(&mut queue);
                }
                // It stays that way in the next round and after a restart.
                for _ in 0..count {
                    let json = serde_json::to_string(&queue).unwrap();
                    queue = serde_json::from_str(&json).unwrap();
                    assert!(queue.is_played_through(), "{mode:?}");
                    let _ = act(&mut queue);
                }
                let _ = queue.play(candidates(1..=count), Some(0), playlist(1));
                assert!(!queue.is_played_through());
            }
        }
    }
    let mut queue = playing(PlayMode::Sequence, 1..=2, 1);
    let _ = queue.next(0);
    assert!(queue.is_last() && !queue.is_played_through());
    assert_eq!(queue.finished(), Step::Stop);
    assert!(queue.is_played_through());

    // Repeating a song does not lead to the end of the list.
    for list in [1..=1, 1..=3] {
        let last = list.clone().count() - 1;
        let mut queue = playing(PlayMode::LoopOne, list, last);
        let _ = queue.finished();
        assert!(!queue.is_last() && !queue.is_played_through());
    }
}

#[test]
fn songs_that_cannot_be_played_or_were_added_do_not_prolong_a_list() {
    for mode in [PlayMode::LoopAll, PlayMode::Shuffle] {
        // Known in advance, and found out while playing.
        let mut queue = playing(mode, 1..=4, 0);
        let last = upcoming(&queue)[1..].to_vec();
        let _ = queue.next(0);
        assert!(!queue.is_last());
        queue.update(last.iter().map(|id| judged(*id, BLOCKED)));
        assert!(queue.is_last(), "{mode:?}");
        let _ = queue.finished();
        assert!(queue.is_played_through(), "{mode:?}");

        let mut queue = playing(mode, 1..=4, 0);
        for _ in 0..3 {
            let _ = queue.next(0);
        }
        let _ = queue.failed();
        assert!(queue.is_played_through(), "{mode:?}");

        type Add = fn(&mut Queue) -> Step;
        let adds: [Add; 2] = [
            |queue| queue.play_next(candidates([11, 12]), playlist(2)),
            |queue| queue.line_up(candidates([11, 12]), playlist(2)),
        ];
        for add in adds {
            let mut queue = playing(mode, 1..=2, 0);
            let _ = add(&mut queue);
            for id in [11, 12, 2] {
                assert_eq!(queue.next(0), play(id));
                assert!(!queue.is_played_through());
            }
            let _ = add(&mut queue);
            assert!(queue.is_last(), "{mode:?}");
            assert_eq!(queue.next(0), play(11));
            assert!(queue.is_played_through(), "{mode:?}");
        }
    }
}

#[test]
fn going_back_past_the_beginning_does_not_complete_a_list() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    assert_eq!(queue.previous(), play(3));
    line_up(&mut queue, [11]);
    for id in [11, 1, 2, 3] {
        assert_eq!(queue.next(0), play(id));
        assert!(!queue.is_played_through());
    }
    assert_eq!(queue.next(0), play(1));
    assert!(queue.is_played_through());
    let _ = queue.previous();
    assert!(queue.is_played_through());
}

/// The scene is sent to the service.
#[test]
fn the_scene_is_that_of_where_a_song_was_added_from() {
    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    let source = Source {
        scene: Scene::Search,
        ..playlist(2)
    };
    let _ = queue.line_up(candidates([1, 11]), source.clone());
    assert_eq!(queue.scene(song(1)), Scene::Liked, "the current song");
    assert_eq!(queue.scene(song(11)), Scene::Search);
    let _ = queue.finished();
    assert_eq!(queue.scene(song(1)), Scene::Search);

    let mut queue = playing(PlayMode::LoopAll, 1..=2, 0);
    let seed = queue.start_heartbeat(candidates([1])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101]));
    let _ = queue.play_next(candidates([12]), source);
    assert_eq!(queue.scene(song(101)), Scene::Heartbeat);
    assert_eq!(queue.scene(song(12)), Scene::Search);
}
