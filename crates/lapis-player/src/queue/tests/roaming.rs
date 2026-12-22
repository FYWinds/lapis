use super::*;

/// Roaming at the first of 1, 2, 3.
fn roaming() -> Queue {
    let mut queue = Queue::new(1);
    assert_eq!(queue.start_roam(vec![]), Step::Restock(None));
    assert_eq!(queue.restock(picks(1..=3), 0), play(1));
    queue
}

fn restock(id: u64) -> Step {
    Step::Restock(Some(song(id)))
}

#[test]
fn a_list_goes_on_until_the_first_songs_are_there() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    assert_eq!(queue.start_roam(vec![]), Step::Restock(None));
    assert_eq!((queue.is_roaming(), queue.next(0)), (false, play(2)));
    assert_eq!(queue.restock(None, 0), Step::Stay);
    assert_eq!((queue.is_roaming(), now(&queue)), (false, 2));

    assert_eq!(queue.start_roam(vec![]), Step::Restock(None));
    assert_eq!(queue.restock(picks(11..=13), 0), play(11));
    assert!(queue.is_roaming());
    assert_eq!(queue.source(), None);

    // Another list was started before they came.
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    let _ = queue.start_roam(vec![]);
    let _ = queue.play(candidates([5]), None, playlist(1));
    assert_eq!(queue.restock(picks(11..=13), 0), Step::Stay);
    assert_eq!(now(&queue), 5);
}

#[test]
fn songs_fetched_ahead_of_time_do_not_start() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    assert_eq!(queue.restock(picks(11..=13), 0), Step::Stay);
    assert_eq!(now(&queue), 1);
    assert_eq!(queue.roam().current().unwrap().track, song(11));
    assert!(!queue.roam().has_begun());
    assert_eq!(queue.start_roam(vec![]), play(11));
    assert!(queue.roam().has_begun());
}

#[test]
fn there_is_no_way_back_and_nothing_to_see_ahead() {
    let mut queue = roaming();
    let _ = queue.next(0);
    let _ = queue.restock(picks(4..=6), 0);
    assert_eq!(now(&queue), 2);
    assert!(upcoming(&queue).is_empty());
    assert_eq!((queue.preceding(), queue.previous()), (None, Step::Stay));
    assert_eq!(queue.jump(Section::List, song(3)), Step::Stay);
    assert_eq!(queue.start_heartbeat(candidates([2])), None);
    // Only for getting it ready.
    assert_eq!(queue.following(), Some(song(3)));
}

#[test]
fn more_songs_are_asked_for_at_every_second_of_three() {
    let mut queue = roaming();
    let mut asked = Vec::new();
    for index in 1..=9 {
        match queue.next(index * 1000) {
            Step::Restock(track) => {
                asked.push(index);
                assert!(queue.roam().is_waiting());
                assert_eq!(track, Some(song(index as u64 + 1)));
                let from = queue.roam.songs.last().unwrap().track;
                let answer = picks(id(from) + 1..=id(from) + 3);
                assert_eq!(queue.restock(answer, 0), Step::Stay);
            }
            step => assert_eq!(step, play(index as u64 + 1)),
        }
    }
    assert_eq!(asked, [1, 4, 7]);
}

#[test]
fn only_ten_songs_are_kept_behind() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(1..=30), 0);
    for index in 1..=15 {
        assert_eq!(queue.next(index * 1000), play(index as u64 + 1));
    }
    assert_eq!(queue.roam.songs[0].track, song(6));
    assert_eq!((now(&queue), queue.roam.at), (16, 10));
}

#[test]
fn songs_it_has_already_keep_their_place() {
    let mut queue = roaming();
    let _ = queue.next(0);
    let _ = queue.restock(picks([3, 1, 4]), 0);
    let tracks: Vec<_> = queue.roam.tracks().map(id).collect();
    assert_eq!(tracks, [1, 2, 3, 4]);
}

#[test]
fn a_short_answer_is_followed_by_one_more_question() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    assert_eq!(queue.restock(picks([1]), 0), Step::Restock(None));
    assert!(!queue.is_roaming());
    assert_eq!(queue.restock(picks([2]), 0), play(1));
}

#[test]
fn pressing_next_does_not_count_while_waiting_or_too_soon() {
    let mut queue = roaming();
    assert_eq!(queue.next(1000), restock(2));
    assert_eq!(queue.next(9000), Step::Stay);
    assert_eq!(queue.dislike(9000, |_| false), Step::Stay);
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    assert_eq!(now(&queue), 2);

    assert_eq!(queue.next(1249), Step::Stay);
    assert_eq!(queue.dislike(1249, |_| false), Step::Stay);
    assert_eq!(queue.next(1250), play(3));
    // The end of a song is not a press, and neither is a failure.
    assert_eq!(queue.failed(), play(4));
    // The clock was set back.
    assert_eq!(queue.next(-5000), restock(5));
}

#[test]
fn without_more_songs_the_ones_there_play_to_the_end() {
    let mut queue = roaming();
    // Also when a song is over before the answer comes.
    assert_eq!(queue.finished(), restock(2));
    assert_eq!(queue.finished(), restock(3));
    assert_eq!(queue.restock(None, 0), Step::Stay);
    // No song to show in its place yet.
    assert_eq!((queue.finished(), now(&queue)), (Step::Restock(None), 3));
    assert_eq!(queue.restock(None, 0), Step::Stop(Stop::End));
    assert_eq!(queue.next(0), Step::Restock(None));
    assert_eq!(queue.restock(picks(4..=6), 0), play(4));
}

#[test]
fn its_own_repeat_is_apart_from_the_play_modes() {
    let mut queue = roaming();
    queue.set_mode(PlayMode::LoopOne);
    assert_eq!(queue.finished(), restock(2));
    let _ = queue.restock(picks(4..=6), 0);

    queue.set_mode(PlayMode::LoopAll);
    queue.set_roam_repeat(true);
    assert_eq!(queue.following(), Some(song(2)));
    assert_eq!(queue.finished(), play(2));
    assert_eq!(queue.next(0), play(3));
}

#[test]
fn blocked_songs_are_passed_over() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let mut answer = picks(1..=6).unwrap();
    answer[1].play = Some(BLOCKED);
    let _ = queue.restock(Some(answer), 0);
    queue.update([judged(3, BLOCKED)]);
    assert_eq!(queue.next(0), play(4));
}

#[test]
fn failures_in_a_row_end_roaming_too() {
    let mut queue = roaming();
    assert_eq!(queue.failed(), restock(2));
    assert_eq!(queue.failed(), restock(3));
    assert_eq!(queue.failed(), Step::Stop(Stop::Failures));
}

#[test]
fn a_dislike_leads_on_and_can_be_undone() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(1..=9), 0);
    assert_eq!(queue.dislike(1000, |_| false), play(2));
    assert_eq!(queue.undo_dislike(), play(1));
    assert_eq!(queue.undo_dislike(), Step::Stay);
    assert_eq!(queue.next(2000), play(2));

    // Undone while more songs are on their way: they are not waited for.
    let mut queue = roaming();
    assert_eq!(queue.dislike(0, |_| false), restock(2));
    assert_eq!(queue.undo_dislike(), play(1));
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    assert_eq!(now(&queue), 1);

    // Along with others by an artist one does not want to hear, but not with
    // what the user put in.
    let _ = queue.play_last(candidates([7]), playlist(1));
    let goes = |track| [song(1), song(2), song(4), song(5), song(7)].contains(&track);
    assert_eq!(queue.dislike(1000, goes), play(3));
    assert_eq!(queue.next(2000), restock(6));
}

#[test]
fn roaming_goes_on_where_it_was_left() {
    let mut queue = roaming();
    let _ = queue.next(0);
    let _ = queue.restock(picks(4..=6), 0);
    let _ = queue.play(candidates([50, 51]), None, playlist(1));
    assert_eq!((queue.is_roaming(), now(&queue)), (false, 50));
    assert_eq!(
        queue.roam().current().unwrap().alg.unwrap().as_ref(),
        "alg 2"
    );
    let _ = queue.next(0);
    assert_eq!(queue.start_roam(vec![]), play(2));
    assert_eq!(queue.next(1000), play(3));
}

#[test]
fn songs_like_others_take_the_place_of_what_would_have_come() {
    let like = |id| vec![SongId(id)];
    let mut queue = roaming();
    let _ = queue.play_last(candidates([70]), playlist(1));
    assert_eq!(queue.start_roam(vec![]), Step::Stay);
    // The current song plays on, and what the user put in stays.
    assert_eq!(queue.start_roam(like(90)), Step::Restock(None));
    assert!(!queue.roam().is_exhausted());
    assert_eq!((now(&queue), queue.following()), (1, Some(song(70))));
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    assert_eq!(queue.roam().like(), like(90));
    assert_eq!(queue.start_roam(like(90)), Step::Stay);

    // Left and taken up again: the same goes on, something else starts anew.
    let _ = queue.play(candidates([50]), None, playlist(1));
    assert!(!queue.prepare_roam(like(90)));
    assert_eq!(queue.start_roam(like(90)), play(1));
    let _ = queue.play(candidates([50]), None, playlist(1));
    assert!(queue.prepare_roam(vec![]));
    assert_eq!(queue.start_roam(vec![]), Step::Restock(None));
    assert_eq!((queue.is_roaming(), now(&queue)), (false, 50));
    assert_eq!(queue.restock(picks(7..=9), 0), play(7));
}

#[test]
fn roaming_ends_the_heartbeat_mode() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 0);
    let seed = queue.start_heartbeat(candidates([1])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([8, 9]));
    let _ = queue.restock(picks(11..=13), 0);
    let _ = queue.start_roam(vec![]);
    assert_eq!(
        (queue.heartbeat(), queue.mode()),
        (None, PlayMode::Sequence)
    );
}

#[test]
fn a_song_can_be_put_in_between() {
    let mut queue = roaming();
    assert_eq!(queue.play_next(candidates([70]), playlist(1)), Step::Stay);
    assert_eq!(queue.next(0), play(70));
    assert_eq!(queue.current().unwrap().source, Some(&playlist(1)));
    assert!(upcoming(&queue).is_empty());
    assert_eq!(queue.next(1000), restock(2));
}

#[test]
fn dropping_what_comes_keeps_the_current_song() {
    let mut queue = roaming();
    queue.clear(Section::List);
    assert_eq!((now(&queue), queue.next(0)), (1, Step::Restock(None)));
    assert_eq!(queue.restock(picks(21..=23), 0), play(21));
}

#[test]
fn old_choices_of_the_service_expire() {
    const HOUR: i64 = 60 * 60 * 1000;
    let mut queue = roaming();
    queue.expire_roam(2 * HOUR);
    assert_eq!(queue.following(), Some(song(2)));
    queue.expire_roam(2 * HOUR + 1);
    assert_eq!((now(&queue), queue.following()), (1, None));

    let mut queue = roaming();
    queue.set_roam_repeat(true);
    let _ = queue.play(candidates([50]), None, playlist(1));
    queue.expire_roam(3 * HOUR);
    assert_eq!(queue.roam().current(), None);
    assert!(queue.roam().repeats() && !queue.roam().has_begun());
}

#[test]
fn a_change_of_account_leaves_nothing_but_the_mode() {
    let mut queue = roaming();
    queue.set_mode(PlayMode::Shuffle);
    queue.reset();
    assert_eq!((queue.current(), queue.is_roaming()), (None, false));
    assert_eq!(queue.roam().current(), None);
    assert_eq!(queue.mode(), PlayMode::Shuffle);
}
