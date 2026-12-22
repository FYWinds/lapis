use serde_json::{Value, json};

use super::*;

fn reload(queue: &Queue) -> Queue {
    serde_json::from_str(&serde_json::to_string(queue).unwrap()).unwrap()
}

#[test]
fn a_shuffled_queue_goes_on_as_it_would_have() {
    let mut queue = playing(PlayMode::Shuffle, 1..=6, 2);
    let _ = queue.play_next(candidates([20]), playlist(2));
    let _ = queue.next(0);
    queue.update([judged(4, BLOCKED)]);
    let mut loaded = reload(&queue);
    assert_eq!(loaded, queue);
    assert_eq!(loaded.current(), queue.current());
    assert_eq!(loaded.preceding(), Some(song(3)));
    // Across the rounds that are not drawn yet.
    for _ in 0..30 {
        assert_eq!(loaded.next(0), queue.next(0));
    }
}

#[test]
fn the_heartbeat_mode_is_still_on_and_can_be_left() {
    let mut queue = playing(PlayMode::Sequence, 1..=4, 1);
    let seed = queue.start_heartbeat(candidates([2])).unwrap();

    // Nobody will answer the question after loading.
    let loaded = reload(&queue);
    assert_eq!(
        (loaded.mode(), loaded.heartbeat()),
        (PlayMode::Sequence, None)
    );

    let _ = queue.finish_heartbeat(seed, picks([101, 102]));
    let _ = queue.next(0);
    let mut loaded = reload(&queue);
    assert_eq!(loaded, queue);
    assert!(loaded.current().unwrap().recommended);
    loaded.leave_heartbeat();
    assert_eq!((now(&loaded), upcoming(&loaded)), (101, vec![3, 4]));
}

#[test]
fn roaming_goes_on_after_loading() {
    let mut queue = Queue::new(1);
    let _ = queue.start_roam(vec![]);
    let _ = queue.restock(picks(1..=3), 0);
    let _ = queue.next(0);
    // Saved while waiting: the answer is not going to come.
    let mut loaded = reload(&queue);
    assert!(loaded.is_roaming() && !loaded.roam().is_waiting());
    assert_eq!(now(&loaded), 2);
    assert_eq!(loaded.next(1000), Step::Restock(Some(song(3))));
    assert_eq!(loaded.finished(), Step::Restock(None));
    assert_eq!(loaded.restock(picks(4..=6), 0), play(4));
}

#[test]
fn a_damaged_file_does_not_make_an_impossible_queue() {
    let mut queue = playing(PlayMode::Shuffle, 1..=4, 1);
    let _ = queue.next(0);
    let good = serde_json::to_value(&queue).unwrap();
    let load = |change: fn(&mut Value)| {
        let mut value = good.clone();
        change(&mut value);
        serde_json::from_value::<Queue>(value).unwrap()
    };
    let check = |mut queue: Queue| {
        for _ in 0..10 {
            let Some(next) = queue.upcoming().next().map(|entry| entry.track) else {
                break;
            };
            assert_eq!(queue.next(0), Step::Play(next));
        }
    };

    let queue = load(|v| v["lineup"]["at"] = json!(u64::MAX));
    assert_eq!(now(&queue), 1);
    check(queue);
    let queue = load(|v| v["lineup"]["rest"] = json!([{"song": 9}, {"song": 1}, {"song": 1}]));
    assert!(!upcoming(&queue).contains(&9));
    check(queue);
    let queue = load(|v| v["lineup"]["list"] = json!([{"song": 3}, {"song": 3}, {"song": 5}]));
    assert_eq!(queue.lineup.list, [song(3), song(5)]);
    check(queue);
    let queue = load(|v| v["lineup"]["list"] = json!([]));
    assert_eq!(queue.current(), None);
    check(queue);
    let queue = load(|v| v["roaming"] = json!(true));
    assert!(!queue.is_roaming());
    check(queue);
}

#[test]
fn a_heartbeat_mode_without_its_songs_is_over() {
    let mut queue = playing(PlayMode::Sequence, 1..=3, 1);
    let seed = queue.start_heartbeat(candidates([2])).unwrap();
    let _ = queue.finish_heartbeat(seed, picks([101]));
    let mut value = serde_json::to_value(&queue).unwrap();
    value["lineup"]["list"] = json!([]);
    let queue: Queue = serde_json::from_value(value).unwrap();
    assert_eq!((queue.heartbeat(), now(&queue)), (None, 2));
}
