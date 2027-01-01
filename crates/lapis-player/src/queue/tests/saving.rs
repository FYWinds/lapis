use serde_json::{Value, json};

use super::*;

/// A queue that is playing from the line, shuffled or in heartbeat mode.
fn saved(mode: PlayMode) -> Queue {
    let mut queue = playing(mode, 1..=6, 2);
    if mode == PlayMode::Sequence {
        let seed = queue.start_heartbeat(candidates([3])).unwrap();
        let _ = queue.finish_heartbeat(seed, picks(101..=104));
    }
    let _ = queue.line_up(candidates([11, 12, 13]), playlist(2));
    let _ = queue.next(0);
    let _ = queue.next(0);
    queue.update([judged(4, BLOCKED)]);
    queue
}

#[test]
fn a_saved_queue_goes_on_as_it_would_have() {
    for mode in [PlayMode::Sequence, PlayMode::Shuffle] {
        let mut queue = saved(mode);
        let json = serde_json::to_string(&queue).unwrap();
        let mut loaded: Queue = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, queue);
        assert_eq!(loaded.preceding(), Some(song(11)));
        // Includes shuffle rounds that have not been drawn yet.
        for _ in 0..20 {
            assert_eq!(loaded.next(0), queue.next(0));
        }
        queue.leave_heartbeat();
        loaded.leave_heartbeat();
        assert_eq!(loaded, queue);
    }
}

#[test]
fn a_file_of_an_earlier_version_can_be_read() {
    let mut queue = playing(PlayMode::Shuffle, 1..=4, 1);
    let _ = queue.next(0);
    let mut value = serde_json::to_value(&queue).unwrap();
    assert_eq!(value["past"], json!([{ "song": 2 }]));
    for new in ["line", "podcasts", "lists"] {
        value.as_object_mut().unwrap().remove(new).unwrap();
    }
    let news = "next origin whole picked later round turn completed number edits is_heard";
    for new in news.split(' ') {
        let lineup = value["lineup"].as_object_mut().unwrap();
        lineup.remove(new).unwrap();
    }
    value["roam"]
        .as_object_mut()
        .unwrap()
        .remove("like")
        .unwrap();
    let loaded: Queue = serde_json::from_value(value).unwrap();
    assert_eq!(
        (now(&loaded), upcoming(&loaded)),
        (now(&queue), upcoming(&queue))
    );
    assert_eq!(loaded.preceding(), Some(song(2)));

    // The entries of the line had no numbers.
    let queue = saved(PlayMode::Shuffle);
    let mut value = serde_json::to_value(&queue).unwrap();
    let object = |value: &mut Value, old: &str| {
        value.as_object_mut().unwrap().remove(old).unwrap();
    };
    object(&mut value["line"], "last");
    object(&mut value["line"]["current"], "number");
    object(&mut value["line"]["waiting"][0], "number");
    object(&mut value["past"][1], "number");
    let mut loaded: Queue = serde_json::from_value(value).unwrap();
    let _ = loaded.line_up(candidates([13, 13]), playlist(2));
    assert_eq!((now(&loaded), line(&loaded)), (12, vec![13, 13, 13]));
    loaded.remove([in_line(&loaded, 13)]);
    assert_eq!(line(&loaded), [13, 13]);
    assert_eq!(loaded.previous(), play(11));
    assert_eq!(line(&loaded), [12, 13, 13]);
}

/// Loads a queue from a modified file and plays through it. The upcoming tracks
/// have to match what is played.
#[track_caller]
fn load_damaged(good: &Queue, change: impl FnOnce(&mut Value)) -> Queue {
    let mut value = serde_json::to_value(good).unwrap();
    change(&mut value);
    let queue: Queue = serde_json::from_value(value).unwrap();
    let mut ahead = queue.clone();
    for entry in queue.line().chain(queue.upcoming()) {
        assert_eq!(ahead.next(0), Step::Play(entry.track));
    }
    queue
}

#[test]
fn a_damaged_file_does_not_make_an_impossible_queue() {
    let mut good = playing(PlayMode::Shuffle, 1..=4, 1);
    let _ = good.next(0);
    let queue = load_damaged(&good, |v| v["lineup"]["at"] = json!(u64::MAX));
    assert_eq!(now(&queue), 1);
    let foreign = json!([{"song": 9}, {"song": 1}, {"song": 1}]);
    let queue = load_damaged(&good, |v| v["lineup"]["rest"] = foreign);
    assert!(!upcoming(&queue).contains(&9));
    let _ = load_damaged(&good, |v| v["lineup"]["later"] = json!(u32::MAX));
    let twice = json!([{"song": 3}, {"song": 3}, {"song": 5}]);
    let queue = load_damaged(&good, |v| v["lineup"]["list"] = twice);
    assert_eq!(queue.lineup.list, [song(3), song(5)]);
    let queue = load_damaged(&good, |v| v["lineup"]["list"] = json!([]));
    assert_eq!(queue.current(), None);
    let queue = load_damaged(&good, |v| v["roaming"] = json!(true));
    assert!(!queue.is_roaming());

    // While a track from the line is playing, the list is between two songs.
    let mut good = playing(PlayMode::LoopAll, 1..=3, 1);
    let _ = good.line_up(candidates([11, 12]), playlist(2));
    let _ = good.next(0);
    let queue = load_damaged(&good, |v| v["line"]["current"] = json!(null));
    assert_eq!((now(&queue), upcoming(&queue)), (2, vec![3, 1]));
    let queue = load_damaged(&good, |v| v["lineup"]["next"] = json!(null));
    assert_eq!((now(&queue), upcoming(&queue)), (11, vec![3, 1, 2]));
    let _ = load_damaged(&good, |v| v["lineup"]["next"] = json!(u32::MAX));
    let queue = load_damaged(&good, |v| {
        let twice = v["line"]["waiting"][0].clone();
        v["line"]["waiting"].as_array_mut().unwrap().push(twice);
    });
    // The song can wait twice, but not as the same entry.
    let spots: HashSet<_> = queue.spots(Section::Line).into_iter().collect();
    assert_eq!(spots.len(), 2);
    // If nothing else is left, the first track in the line becomes current.
    let queue = load_damaged(&good, |v| {
        v["line"]["current"] = json!(null);
        v["lineup"]["list"] = json!([]);
    });
    assert_eq!(now(&queue), 12);

    // If the heartbeat songs are lost, the old list is restored.
    let mut good = playing(PlayMode::Sequence, 1..=3, 1);
    let seed = good.start_heartbeat(candidates([2])).unwrap();
    let _ = good.finish_heartbeat(seed, picks([101]));
    let queue = load_damaged(&good, |v| v["lineup"]["list"] = json!([]));
    assert_eq!((queue.heartbeat(), now(&queue)), (None, 2));
}
