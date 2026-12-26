use super::*;

/// Roaming with songs 1, 2 and 3, at the first one.
fn roaming() -> Queue {
    let mut queue = Queue::new(1);
    assert_eq!(queue.start_roam(vec![]), Step::Restock);
    assert_eq!(queue.restock(picks(1..=3), 0), play(1));
    queue
}

fn restock(id: u64) -> Step {
    Step::PlayAndRestock(song(id))
}

#[test]
fn songs_that_come_too_late_do_not_interrupt_another_list() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    let _ = queue.start_roam(vec![]);
    let _ = queue.play(candidates([5]), None, playlist(1));
    assert_eq!(queue.restock(picks(11..=13), 0), Step::Stay);
    assert_eq!(now(&queue), 5);
}

#[test]
fn a_short_answer_is_followed_by_one_more_question() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    assert_eq!(queue.restock(picks([1]), 0), Step::Restock);
    assert_eq!(queue.restock(picks([2]), 0), play(1));
}

#[test]
fn pressing_next_does_not_count_while_waiting_or_too_soon() {
    let mut queue = roaming();
    assert_eq!(queue.next(1000), restock(2));
    assert_eq!(queue.next(9000), Step::Stay);
    assert_eq!(queue.dislike(9000, |_| false), Step::Stay);
    let _ = queue.restock(picks(4..=6), 0);

    assert_eq!(queue.next(1100), Step::Stay);
    assert_eq!(queue.dislike(1100, |_| false), Step::Stay);
    assert_eq!(queue.next(2000), play(3));
    // The system clock was set back.
    assert_eq!(queue.next(-5000), play(4));
}

#[test]
fn the_line_helps_out_when_the_roaming_has_nothing() {
    let mut queue = roaming();
    assert_eq!(queue.finished(), restock(2));
    assert_eq!(queue.finished(), restock(3));
    assert_eq!(queue.finished(), Step::RunDry);
    assert_eq!(queue.line_up(candidates([11, 12]), playlist(2)), play(11));
    // The response no longer interrupts anything.
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    // This track came from the line, so it cannot be disliked.
    assert_eq!(queue.dislike(5000, |_| true), Step::Stay);
    assert_eq!(queue.finished(), play(12));
    assert_eq!(queue.finished(), play(4));
}

#[test]
fn a_dislike_spares_what_the_user_put_in_and_can_be_undone() {
    let mut queue = roaming();
    assert_eq!(queue.dislike(0, |_| false), restock(2));
    assert_eq!(queue.undo_dislike(song(1)), play(1));
    // The request for more songs is still pending, but nothing waits for it.
    assert_eq!(queue.restock(picks(4..=6), 0), Step::Stay);
    assert_eq!(now(&queue), 1);

    let _ = queue.play_next(candidates([7]), playlist(1));
    let goes = |track| [2, 4, 5, 7].contains(&id(track));
    assert_eq!(queue.dislike(1000, goes), play(7));
    assert_eq!(queue.next(2000), restock(3));
}

#[test]
fn roaming_goes_on_where_it_was_left_unless_it_is_to_be_like_others() {
    let like = |id| vec![SongId(id)];
    let mut queue = roaming();
    let _ = queue.play_next(candidates([70]), playlist(1));
    // The current song keeps playing, and songs added by the user are kept.
    assert_eq!(queue.start_roam(like(90)), Step::Restock);
    assert_eq!((now(&queue), queue.following()), (1, Some(song(70))));
    let _ = queue.restock(picks(4..=6), 0);
    assert_eq!(queue.next(0), play(70));

    let _ = queue.play(candidates([50]), None, playlist(1));
    assert_eq!(queue.start_roam(like(90)), play(70));
    let _ = queue.play(candidates([50]), None, playlist(1));
    assert_eq!(queue.start_roam(vec![]), Step::Restock);
    assert_eq!(now(&queue), 50);
    assert_eq!(queue.restock(picks(7..=9), 0), play(7));
}

#[test]
fn old_choices_of_the_service_expire() {
    const HOUR: i64 = 60 * 60 * 1000;
    let mut queue = roaming();
    queue.expire_roam(HOUR);
    assert_eq!(queue.following(), Some(song(2)));
    queue.expire_roam(3 * HOUR);
    assert_eq!((now(&queue), queue.following()), (1, None));

    let mut queue = roaming();
    let _ = queue.play(candidates([50]), None, playlist(1));
    queue.expire_roam(3 * HOUR);
    assert_eq!(queue.roam().current(), None);
}

#[test]
fn a_track_can_cut_in_without_ending_the_roaming() {
    let mut queue = roaming();
    let cut_in = |queue: &mut Queue, id: u64| queue.cut_in(song(id).into(), playlist(2));
    assert_eq!(cut_in(&mut queue, 7), Ok(play(7)));
    assert!(queue.is_roaming());
    assert_eq!(queue.finished(), restock(2));

    // The song that a track from the line has interrupted.
    let _ = queue.restock(picks(4..=6), 0);
    let _ = queue.line_up(candidates([11]), playlist(2));
    assert_eq!(queue.next(1000), play(11));
    assert_eq!(cut_in(&mut queue, 2), Ok(play(2)));
    assert_eq!(now(&queue), 2);
}
