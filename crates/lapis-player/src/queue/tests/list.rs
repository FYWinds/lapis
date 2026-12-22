use super::*;

#[test]
fn a_list_starts_at_the_song_asked_for_and_knows_its_source() {
    let mut queue = Queue::new(1);
    let step = queue.play(candidates([1, 2, 3, 4]), Some(2), playlist(9));
    assert_eq!(step, Ok(play(3)));
    assert_eq!(upcoming(&queue), [4, 1, 2]);
    assert_eq!(queue.source(), Some(&playlist(9)));
    assert_eq!(queue.current().unwrap().source, Some(&playlist(9)));
}

#[test]
fn blocked_and_repeated_songs_do_not_enter() {
    let mut queue = Queue::new(1);
    let list = [
        judged(1, BLOCKED),
        judged(2, Playability::Playable),
        judged(3, BLOCKED),
        SongId(4).into(),
        SongId(2).into(),
        SongId(5).into(),
    ];
    assert_eq!(queue.play(list, Some(3), playlist(1)), Ok(play(4)));
    assert_eq!(queue.lineup.list, [song(2), song(4), song(5)]);

    // Without a song to start at, it is the first one that plays.
    assert_eq!(queue.play(list, None, playlist(1)), Ok(play(2)));
}

#[test]
fn a_refused_list_leaves_the_queue_as_it_was() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 1);
    let before = queue.clone();
    let list = [
        judged(8, Playability::Blocked(Block::Region)),
        judged(9, Playability::Blocked(Block::Payment)),
        judged(1, Playability::Playable),
    ];
    let refused = |block| Err(Refused::Blocked(block));
    assert_eq!(
        queue.play(list, Some(1), playlist(2)),
        refused(Block::Payment)
    );
    assert_eq!(
        queue.play(list[..2].to_vec(), None, playlist(2)),
        refused(Block::Region)
    );
    assert_eq!(queue.play([], None, playlist(2)), Err(Refused::Empty));
    assert_eq!(queue, before);
}

#[test]
fn play_next_goes_right_behind_the_current_song_in_every_order() {
    for mode in [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=6, 2);
        let mut rest = upcoming(&queue);
        // 1 and 5 are in the list already, 3 is playing, 9 cannot play.
        let mut added = candidates([1, 20, 3, 5]);
        added.push(judged(9, BLOCKED));
        assert_eq!(queue.play_next(added, playlist(2)), Step::Stay);

        rest.retain(|id| ![1, 5].contains(id));
        rest.splice(0..0, [1, 20, 5]);
        assert_eq!((now(&queue), upcoming(&queue)), (3, rest), "{mode:?}");

        let sources: Vec<_> = queue.upcoming().take(4).map(|e| e.source).collect();
        let (own, other) = (playlist(1), playlist(2));
        assert_eq!(
            sources,
            [Some(&other), Some(&other), Some(&other), Some(&own)]
        );
    }
}

#[test]
fn play_last_goes_to_the_end_of_the_list() {
    let mut queue = playing(PlayMode::Sequence, 1..=4, 1);
    let _ = queue.play_last(candidates([3, 8]), playlist(2));
    assert_eq!(upcoming(&queue), [4, 3, 8]);

    // Going round, the beginning comes after the end.
    queue.set_mode(PlayMode::LoopAll);
    assert_eq!(upcoming(&queue), [4, 3, 8, 1]);

    let mut queue = playing(PlayMode::Shuffle, 1..=4, 1);
    let _ = queue.play_last(candidates([8]), playlist(2));
    assert_eq!(upcoming(&queue).last(), Some(&8));
    assert_eq!(queue.lineup.list.last(), Some(&song(8)));
}

#[test]
fn adding_to_an_empty_queue_plays_the_first() {
    let mut queue = Queue::new(1);
    queue.set_mode(PlayMode::Shuffle);
    assert_eq!(queue.play_next(candidates([4, 5, 6]), playlist(1)), play(4));
    assert_eq!(queue.source(), Some(&playlist(1)));
    assert_eq!(upcoming(&queue).len(), 2);
}

#[test]
fn removing_leaves_the_current_song() {
    let mut queue = playing(PlayMode::LoopAll, 1..=6, 3);
    queue.remove(Section::List, [song(1), song(4), song(5), song(77)]);
    assert_eq!((now(&queue), upcoming(&queue)), (4, vec![6, 2, 3]));
    assert_eq!(queue.next(0), play(6));

    let mut queue = playing(PlayMode::Shuffle, 1..=6, 3);
    let next = upcoming(&queue);
    queue.remove(Section::List, [song(next[0]), song(next[2])]);
    assert_eq!(upcoming(&queue), [next[1], next[3], next[4]]);
}

#[test]
fn a_dragged_song_lands_where_it_was_dropped() {
    for mode in [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle] {
        let queue = playing(mode, 1..=7, 2);
        let before = upcoming(&queue);
        for from in 0..before.len() {
            for to in 0..before.len() + 2 {
                let mut queue = queue.clone();
                queue.move_upcoming(Section::List, song(before[from]), Section::List, to);
                let mut expected = before.clone();
                let id = expected.remove(from);
                expected.insert(to.min(expected.len()), id);
                assert_eq!(upcoming(&queue), expected, "{mode:?}, {from} to {to}");
                assert_eq!(now(&queue), 3);
            }
        }
    }
}

#[test]
fn only_what_is_coming_can_be_dragged() {
    let mut queue = playing(PlayMode::Sequence, 1..=5, 2);
    let before = queue.clone();
    queue.move_upcoming(Section::List, song(1), Section::List, 0);
    queue.move_upcoming(Section::List, song(3), Section::List, 1);
    queue.move_upcoming(Section::List, song(99), Section::List, 1);
    assert_eq!(queue, before);
}

#[test]
fn dragging_counts_only_the_songs_one_can_see() {
    let mut queue = playing(PlayMode::Sequence, 1..=6, 0);
    queue.update([judged(2, BLOCKED), judged(4, BLOCKED)]);
    assert_eq!(upcoming(&queue), [3, 5, 6]);
    queue.move_upcoming(Section::List, song(6), Section::List, 1);
    assert_eq!(upcoming(&queue), [3, 6, 5]);
    queue.move_upcoming(Section::List, song(5), Section::List, 0);
    assert_eq!(upcoming(&queue), [5, 3, 6]);
}

#[test]
fn dragging_while_shuffled_keeps_the_order_of_the_list() {
    let mut queue = playing(PlayMode::Shuffle, 1..=5, 0);
    let last = upcoming(&queue)[3];
    queue.move_upcoming(Section::List, song(last), Section::List, 0);
    assert_eq!(upcoming(&queue)[0], last);
    queue.set_mode(PlayMode::Sequence);
    assert_eq!(upcoming(&queue), [2, 3, 4, 5]);
}

#[test]
fn clearing_leaves_only_what_plays() {
    for mode in [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle] {
        let mut queue = playing(mode, 1..=5, 0);
        let _ = queue.next(0);
        let current = now(&queue);
        queue.clear(Section::List);
        assert_eq!((now(&queue), upcoming(&queue)), (current, vec![]));
        assert_eq!(queue.preceding(), None);
    }
}

#[test]
fn a_replacement_takes_the_place() {
    let mut queue = playing(PlayMode::LoopAll, 1..=5, 1);
    assert_eq!(queue.replace(song(4), SongId(40)), Step::Stay);
    assert_eq!(upcoming(&queue), [3, 40, 5, 1]);
    // The current one goes on as the other song.
    assert_eq!(queue.replace(song(2), SongId(20)), play(20));
    assert_eq!(upcoming(&queue), [3, 40, 5, 1]);
    // One that is in the queue already moves, and is not there twice.
    assert_eq!(queue.replace(song(3), SongId(1)), Step::Stay);
    assert_eq!(upcoming(&queue), [1, 40, 5]);
    // The current one does not move.
    assert_eq!(queue.replace(song(40), SongId(20)), Step::Stay);
    assert_eq!((now(&queue), upcoming(&queue)), (20, vec![1, 5]));
    // Nothing comes of one that is blocked or replaces nothing.
    assert_eq!(queue.replace(song(1), judged(50, BLOCKED)), Step::Stay);
    assert_eq!(queue.replace(song(99), SongId(51)), Step::Stay);
    assert_eq!(upcoming(&queue), [1, 5]);

    let mut queue = playing(PlayMode::Shuffle, 1..=5, 1);
    let mut next = upcoming(&queue);
    let _ = queue.replace(song(next[2]), SongId(40));
    next[2] = 40;
    assert_eq!(upcoming(&queue), next);
}

#[test]
fn episodes_play_in_order_to_the_end_whatever_the_mode() {
    for mode in [PlayMode::LoopAll, PlayMode::LoopOne, PlayMode::Shuffle] {
        let mut queue = Queue::new(3);
        queue.set_mode(mode);
        let list = [3, 2, 1].map(|id| episode(id).into());
        assert_eq!(
            queue.play(list, None, playlist(1)),
            Ok(Step::Play(episode(3)))
        );
        assert_eq!(upcoming(&queue), [2, 1]);
        assert_eq!(queue.finished(), Step::Play(episode(2)));
        assert_eq!(queue.previous(), Step::Play(episode(3)));
        let _ = queue.jump(Section::List, episode(1));
        assert_eq!(queue.finished(), Step::Stop(Stop::End));
        // The mode is still there for the next songs.
        assert_eq!(queue.mode(), mode);
        assert_eq!(queue.start_heartbeat(candidates([1])), None);
    }
}

#[test]
fn an_episode_among_songs_is_not_repeated() {
    let mut queue = playing(PlayMode::LoopOne, 1..=2, 0);
    let _ = queue.play_next([episode(1).into()], playlist(2));
    assert_eq!(queue.next(0), Step::Play(episode(1)));
    assert_eq!(queue.following(), Some(song(2)));
    assert_eq!(queue.finished(), play(2));
    assert_eq!(queue.finished(), play(2));
}

#[test]
fn the_place_is_that_in_the_list_as_it_was_given() {
    let mut queue = Queue::new(1);
    queue.set_mode(PlayMode::Sequence);
    let mut list = candidates(1..=6);
    list[1] = judged(2, BLOCKED);
    list.push(SongId(3).into());
    let _ = queue.play(list, Some(2), playlist(1));
    assert_eq!(queue.place(), Some((2, 7)));
    queue.remove(Section::List, [song(1), song(4)]);
    let _ = queue.play_next(candidates([11, 6]), playlist(1));
    let _ = queue.line_up(candidates([5]), playlist(1));
    // The user added all of these, also the ones from the same list.
    for id in [5, 11, 6] {
        assert_eq!(queue.next(0), play(id));
        assert_eq!(queue.place(), None);
    }
    assert_eq!(queue.next(0), play(5));
    assert_eq!(queue.place(), Some((4, 7)));
    let _ = queue.replace(song(5), SongId(50));
    assert_eq!(queue.place(), Some((4, 7)));

    let json = serde_json::to_string(&queue).unwrap();
    let mut loaded: Queue = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.place(), Some((4, 7)));

    // Songs of the heartbeat mode have none, and the list keeps its places.
    let seed = loaded.start_heartbeat(candidates([50])).unwrap();
    let _ = loaded.finish_heartbeat(seed, picks([101]));
    assert_eq!(loaded.next(0), play(101));
    assert_eq!(loaded.place(), None);
    loaded.leave_heartbeat();
    assert_eq!(loaded.jump(Section::List, song(3)), play(3));
    assert_eq!(loaded.place(), Some((2, 7)));
    let _ = loaded.start_roam(vec![]);
    let _ = loaded.restock(picks(21..=23), 0);
    assert_eq!(loaded.place(), None);

    // A queue the user puts together is no list to come back to.
    let mut queue = Queue::new(1);
    let _ = queue.play_next(candidates([1]), playlist(1));
    assert_eq!(queue.place(), None);
}

#[test]
fn an_episode_knows_its_podcast() {
    let of = |id: u64, podcast| Candidate {
        podcast: Some(PodcastId(podcast)),
        ..episode(id).into()
    };
    let podcast = |entry: Option<Entry<'_>>| entry.unwrap().podcast;
    let mut queue = Queue::new(1);
    let _ = queue.play([of(1, 7), episode(2).into()], None, playlist(1));
    let _ = queue.line_up([of(3, 8)], playlist(2));
    assert_eq!(podcast(queue.current()), Some(PodcastId(7)));
    assert_eq!(podcast(queue.line().next()), Some(PodcastId(8)));
    assert_eq!(podcast(queue.upcoming().next()), None);

    let json = serde_json::to_string(&queue).unwrap();
    let mut queue: Queue = serde_json::from_str(&json).unwrap();
    // The one in line is still known with another list, whose source tells
    // about its own episodes, but not about songs.
    let source = Source {
        origin: Origin::Podcast(PodcastId(9)),
        ..playlist(1)
    };
    let list = [episode(4).into(), SongId(5).into()];
    let _ = queue.play(list, None, source);
    assert_eq!(podcast(queue.current()), Some(PodcastId(9)));
    assert_eq!(podcast(queue.line().next()), Some(PodcastId(8)));
    assert_eq!(podcast(queue.upcoming().next()), None);
    let _ = queue.next(0);
    assert!(queue.is_from_line());
    assert_eq!(podcast(queue.current()), Some(PodcastId(8)));
    let _ = queue.next(0);
    assert!(!queue.is_from_line());
}
