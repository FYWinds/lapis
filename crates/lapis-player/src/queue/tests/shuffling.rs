//! Statistical properties of [`Shuffling::Varied`]. The seeds are fixed.

use std::time::Duration;

use lapis_model::ArtistRef;

use super::*;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn heard(ago: Duration) -> About {
    About {
        heard: Some(ago),
        credits: None,
    }
}

fn by(artist: u64, title: &str) -> About {
    let artist = ArtistRef {
        id: None,
        name: format!("artist {artist}").into(),
    };
    About {
        heard: None,
        credits: Some(Credits {
            title: title.into(),
            artists: Artists::Catalog([artist].into()),
        }),
    }
}

/// The songs from 1 to `count` in the order they play.
fn shuffled(seed: u64, count: u64, start: Option<usize>, about: impl Fn(u64) -> About) -> Vec<u64> {
    let mut queue = Queue::new(seed);
    queue.set_mode(PlayMode::Shuffle);
    let _ = queue.play(candidates(1..=count), start, playlist(1));
    let first = queue.arrange(|tracks| tracks.iter().map(|it| about(id(*it))).collect());
    assert_eq!(first.is_some(), start.is_none());
    assert!(!queue.is_drawn());
    let mut order = vec![now(&queue)];
    order.extend(upcoming(&queue));
    let mut sorted = order.clone();
    sorted.sort_unstable();
    assert!(sorted.into_iter().eq(1..=count), "every song plays once");
    order
}

fn mean(order: &[u64], of: impl Fn(u64) -> bool) -> f64 {
    let places = order.iter().enumerate().filter(|(_, song)| of(**song));
    let places: Vec<_> = places.map(|(place, _)| place as f64).collect();
    places.iter().sum::<f64>() / places.len() as f64 / order.len() as f64
}

#[test]
fn the_later_a_song_was_heard_the_later_it_comes() {
    let about = |song| match song {
        1..=100 => heard(DAY),
        101..=200 => heard(4 * DAY),
        201..=300 => heard(30 * DAY),
        _ => About::default(),
    };
    for seed in 0..20 {
        let order = shuffled(seed, 1000, None, about);
        let [yesterday, before, long_ago] =
            [1..=100, 101..=200, 201..=300].map(|songs| mean(&order, |song| songs.contains(&song)));
        assert!(yesterday > 0.85, "{yesterday}");
        assert!((0.6..0.8).contains(&before), "{before}");
        assert!((0.35..0.55).contains(&long_ago), "{long_ago}");
        assert!(order[..500].iter().all(|song| *song > 100));
    }
}

#[test]
fn every_shuffle_is_different_whatever_was_heard() {
    type Case = (&'static str, fn(u64) -> About);
    let cases: [Case; 3] = [
        ("nothing", |_| About::default()),
        ("everything yesterday, in order", |song| {
            heard(DAY - Duration::from_secs(200) * song as u32)
        }),
        ("everything just now", |_| heard(Duration::ZERO)),
    ];
    for (what, about) in cases {
        let firsts = (0..40).map(|seed| {
            let order = shuffled(seed, 100, None, about);
            let next: HashSet<_> = order[..20].iter().copied().collect();
            (order[0], next)
        });
        let firsts: Vec<_> = firsts.collect();
        let different: HashSet<_> = firsts.iter().map(|(first, _)| first).collect();
        assert!(different.len() > 20, "{what}: {}", different.len());
        // Two random choices of 20 songs out of 100 share 4 on average.
        let pairs = firsts.windows(2);
        let shared: usize = pairs.map(|pair| (&pair[0].1 & &pair[1].1).len()).sum();
        assert!(shared < 39 * 7, "{what}: {shared}");
    }
}

#[test]
fn songs_of_an_artist_are_apart() {
    // Every third song is by the same artist, the others are by eight more.
    let artist = |song: u64| match song % 12 {
        0 | 3 | 6 | 9 => 0,
        other => other,
    };
    let gaps = |order: &[u64]| -> Vec<usize> {
        let mut last = HashMap::new();
        let places = order.iter().enumerate();
        let gaps =
            places.filter_map(|(place, song)| Some(place - last.insert(artist(*song), place)?));
        gaps.collect()
    };
    let mut adjacent = 0;
    for seed in 0..50 {
        let order = shuffled(seed, 120, None, |song| by(artist(song), &song.to_string()));
        adjacent += gaps(&order).into_iter().filter(|gap| *gap == 1).count();
    }
    // By chance, there would be about 16 in each of them.
    assert!(adjacent < 50, "{adjacent}");

    // The songs of an artist who has 60 out of 100 cannot all be apart, but the
    // others are spread between them. At best, 19 follow each other.
    let about = |song| by(if song <= 60 { 0 } else { song }, &song.to_string());
    for seed in 0..50 {
        let order = shuffled(seed, 100, None, about);
        let pairs = order.windows(2);
        let adjacent = pairs.filter(|pair| pair[0] <= 60 && pair[1] <= 60).count();
        // By chance, there would be about 36.
        assert!(adjacent < 30, "{adjacent}");
    }
}

#[test]
fn songs_that_return_keep_away_from_others_of_the_artist() {
    let artist = |song: u64| song % 6;
    let mut adjacent = 0;
    for seed in 0..50 {
        let mut queue = Queue::new(seed);
        let _ = queue.play(candidates(1..=60), Some(0), playlist(1));
        let before = Arc::new(queue.clone());
        let gone: Vec<_> = (31..=60).map(song).collect();
        queue.remove(Section::List, gone.iter().copied());
        let after = Arc::new(queue.clone());
        let removed = Removed::new(before, after, Section::List, false, 0);
        queue.set_mode(PlayMode::Shuffle);
        let about = |tracks: &[Track]| {
            let about = |track: &Track| by(artist(id(*track)), &id(*track).to_string());
            tracks.iter().map(about).collect()
        };
        let _ = queue.arrange(about);
        let others = upcoming(&queue);
        queue.undo(&removed);
        assert!(queue.is_drawn());
        let _ = queue.arrange(about);

        let order = upcoming(&queue);
        assert_eq!(order.len(), 59);
        // The user has already seen the order of the others.
        let stayed = order.iter().filter(|song| **song <= 30);
        assert!(stayed.eq(&others));
        let pairs = order.windows(2);
        adjacent += pairs.filter(|it| artist(it[0]) == artist(it[1])).count();
    }
    // By chance, there would be about 9 in each of them.
    assert!(adjacent < 150, "{adjacent}");
}

#[test]
fn versions_of_a_song_are_apart() {
    const TITLES: [&str; 4] = ["Song", "Song (Live)", "Song（现场版）", "Song - Remix"];
    let mut close = 0;
    for seed in 0..200 {
        let order = shuffled(seed, 400, None, |song| match song {
            1..=4 => by(song, TITLES[song as usize - 1]),
            _ => by(song, &song.to_string()),
        });
        let places = order.iter().enumerate().filter(|(_, song)| **song <= 4);
        let places: Vec<_> = places.map(|(place, _)| place).collect();
        let gaps = places.windows(2).map(|pair| pair[1] - pair[0]);
        close += gaps.filter(|gap| *gap <= 10).count();
    }
    // By chance, there would be about 90.
    assert!(close < 15, "{close}");
}

#[test]
fn the_picked_song_plays_first_and_the_next_one_is_by_somebody_else() {
    for seed in 0..50 {
        let order = shuffled(seed, 60, Some(4), |song| About {
            heard: (song == 5).then_some(Duration::ZERO),
            ..by(song % 6, &song.to_string())
        });
        assert_eq!(order[0], 5);
        assert_ne!(order[1] % 6, 5);
    }
}
