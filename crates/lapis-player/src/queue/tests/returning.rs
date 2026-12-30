use super::*;

const MODES: [PlayMode; 3] = [PlayMode::Sequence, PlayMode::LoopAll, PlayMode::Shuffle];

fn line(queue: &Queue) -> Vec<u64> {
    queue.line().map(|entry| id(entry.track)).collect()
}

/// The third track of six, after some others were played.
fn in_the_middle(mode: PlayMode) -> Queue {
    let mut queue = playing(mode, 1..=6, 0);
    let _ = queue.next(0);
    let _ = queue.next(0);
    queue
}

#[test]
fn a_replaced_queue_goes_on_as_it_would_have() {
    for mode in MODES {
        let mut queue = in_the_middle(mode);
        let mut left = queue.clone();
        let _ = queue.play(candidates(21..=23), Some(0), playlist(2));
        queue.set_mode(PlayMode::LoopOne);
        queue.restore(left.clone());
        assert_eq!(queue.mode(), mode);
        for _ in 0..10 {
            assert_eq!(queue.next(0), left.next(0));
        }
        assert_eq!(queue.previous(), left.previous());
    }
}

#[test]
fn added_tracks_are_not_doubled_by_returning() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    let _ = queue.line_up(candidates([11, 12, 13]), playlist(2));
    let _ = queue.next(0);
    let left = queue.clone();
    let _ = queue.play(candidates(21..=23), Some(0), playlist(3));
    assert_eq!(line(&queue), [12, 13]);
    // Plays 12, and adds another one.
    let _ = queue.next(0);
    let _ = queue.line_up(candidates([14, 11]), playlist(2));
    let other = queue.clone();
    queue.restore(left);
    assert_eq!((now(&queue), line(&queue)), (11, vec![12, 13, 14]));
    queue.restore(other);
    assert_eq!((now(&queue), line(&queue)), (12, vec![13, 14, 11]));
}

#[test]
fn returning_does_not_turn_back_roaming() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 1);
    let left = queue.clone();
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(101..=106), 0);
    let _ = queue.next(1000);
    assert!(!queue.is_worth_keeping());
    queue.restore(left);
    assert_eq!((now(&queue), queue.is_roaming()), (2, false));
    assert_eq!(queue.start_roam(vec![]), play(102));
}

#[test]
fn only_lists_someone_would_miss_are_kept() {
    let mut queue = playing(PlayMode::LoopAll, 1..=3, 0);
    assert!(!queue.is_worth_keeping());
    let _ = queue.line_up(candidates([11, 12]), playlist(2));
    assert!(queue.is_worth_keeping() && queue.is_edited());
    // The added tracks move on to the next list, which is not edited itself.
    let _ = queue.play(candidates([21]), Some(0), playlist(3));
    assert_eq!(line(&queue), [11, 12]);
    queue.set_heard();
    assert!(!queue.is_worth_keeping() && !queue.is_edited());

    let _ = queue.play(candidates(1..=3), Some(0), playlist(1));
    queue.set_heard();
    assert!(queue.is_worth_keeping() && !queue.is_edited());
    queue.clear(Section::Line);
    queue.clear(Section::List);
    assert!(!queue.is_worth_keeping());
}

#[test]
fn the_extent_counts_what_was_added() {
    for mode in MODES {
        let mut queue = in_the_middle(mode);
        assert_eq!(queue.extent(), (2, 6));
        let _ = queue.line_up(candidates([11, 12]), playlist(2));
        assert_eq!(queue.extent(), (2, 8));
        let _ = queue.next(0);
        assert_eq!(queue.extent(), (3, 8));
        let hidden = upcoming(&queue)[0];
        queue.update([judged(hidden, BLOCKED)]);
        assert_eq!(queue.extent(), (3, 7));
    }
}
