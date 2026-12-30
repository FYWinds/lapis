use lapis_model::EpisodeId;

use super::*;

#[test]
fn songs_follow_each_other_without_a_gap() {
    let rig = Rig::with_songs(1..=2);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);

    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert!(heard.len().abs_diff(2 * 2 * RATE as usize) <= 2);
    // One request per song, with the scene it was played from.
    let calls = rig.calls().into_iter();
    let media: Vec<_> = calls
        .filter(|call| matches!(call, Call::Media(..)))
        .collect();
    let expected = [1, 2].map(|song| Call::Media(song, Quality::ExHigh, Scene::Liked));
    assert_eq!(media, expected);
}

#[test]
fn nobody_is_told_when_nothing_is_new() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.player.learn([&details(1, 0), &details(2, 0)]);
    // Loading goes on in the background, and tells about its progress.
    rig.until("both songs", |core| {
        core.is_complete() && core.is_next_complete()
    });
    rig.settle();
    let queue = rig.player.snapshot().queue;
    let mut watch = rig.player.watch();
    rig.player.learn([&details(1, 0), &details(3, 0)]);
    assert!(Arc::ptr_eq(&queue, &rig.player.snapshot().queue));
    assert_eq!(block_on(future::poll_once(watch.changed())), None);
}

#[test]
fn a_song_still_fades_in_when_another_quality_is_wanted_on_the_way() {
    let rig = Rig::with_songs(2..=2);
    // Long enough not to end before song 2 is ready.
    rig.sell([1], 20.0);
    rig.player.set_fade(Fade {
        duration: Duration::from_millis(500),
        on_skip: true,
        ..Fade::default()
    });
    rig.backend.change(|shop| shop.held.insert(2));
    rig.play(1..=2);
    rig.hear(0.1);
    rig.until_playing();
    rig.player.next();
    rig.player.set_quality(Quality::Lossless);
    rig.backend.change(|shop| shop.held.clear());
    rig.until_playing();
    rig.hear(1.0);
    let heard = rig.desk.heard();
    let of_one = |sample: &&f32| is_level(**sample, 1) || is_level(**sample, 2);
    let mixed = heard.len() - heard.iter().filter(of_one).count();
    assert!(mixed > RATE as usize / 4, "{mixed}");
}

#[test]
fn another_quality_goes_on_at_the_same_place() {
    let rig = Setup::default().start();
    rig.sell(1..=2, 5.0);
    // The same song with another level, to tell the qualities apart.
    rig.backend
        .sell(1, Quality::Lossless, wav(level(11), RATE, 5.0));
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.hear(1.0);
    assert_eq!(
        rig.player.snapshot().stream.unwrap().quality,
        Quality::ExHigh
    );
    rig.player.set_quality(Quality::Lossless);
    rig.until("the other quality", |core| {
        core.snapshot()
            .stream
            .is_some_and(|stream| stream.quality == Quality::Lossless)
    });
    rig.until_playing();
    let heard = Duration::from_secs(rig.desk.heard().len() as u64) / RATE;
    let at = rig.player.position().at;
    assert!(
        at >= Duration::from_secs(1) && at <= heard,
        "{at:?} of {heard:?}"
    );
    rig.hear(0.4);
    assert_eq!(songs(&rig.desk.heard()), [1, 11]);
    // The next song has no better quality, but the service has to be asked.
    rig.until_next_is(2);
    assert_eq!(rig.backend.0.get().media(), [1, 2, 1, 2]);
}

#[test]
fn only_episodes_play_at_another_speed() {
    let rig = Rig::with_songs(1..=3);
    let episode = |id| Track::Episode(EpisodeId(id));
    rig.player.set_mode(PlayMode::Sequence);
    rig.player.set_podcast_speed(2.0);
    let list = [episode(1), episode(2), track(3)].map(Candidate::from);
    rig.player.play(list, Some(0), source()).unwrap();
    assert_eq!(rig.player.snapshot().speed, 2.0);
    rig.until_next_is(2);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!((rig.song(), rig.player.snapshot().speed), (3, 1.0));
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2, 3]);
    // Two episodes of two seconds at double speed, and one song.
    let of = |song| heard.iter().filter(|s| is_level(**s, song)).count() as f64;
    let seconds = [1, 2, 3].map(|song| of(song) / f64::from(RATE));
    for (seconds, expected) in seconds.iter().zip([1.0, 1.0, 2.0]) {
        assert!((seconds - expected).abs() < 0.1, "{seconds:?}");
    }
}

#[test]
fn it_stops_after_the_track_and_goes_on_with_the_next() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    // This has to work even if the next track is already prepared.
    rig.until_next_is(2);
    rig.player.stop_after_track();
    let snapshot = rig.player.snapshot();
    assert_eq!(snapshot.timer, Some(Timer::TrackEnd));
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!((rig.song(), rig.player.snapshot().timer), (2, None));
    rig.desk.until_silent();
    assert_eq!(songs(&rig.desk.heard()), [1]);
    rig.desk.forbid();

    rig.player.resume();
    rig.hear(1.0);
    assert_eq!(songs(&rig.desk.heard()), [1, 2]);
}

#[test]
fn each_account_has_its_own_queue() {
    let rig = Rig::with_songs(1..=4);
    rig.play(1..=2);
    rig.hear(1.0);
    let left = rig.switch_to(None);
    rig.until("silence", |core| core.engine_is_silent());
    assert!(left.at >= Duration::from_millis(500), "{:?}", left.at);
    rig.play([3]);
    rig.until_playing();
    let other = rig.player.switch_account(None, left.clone());
    assert_eq!(number(other.queue.current().unwrap().track), 3);
    let snapshot = rig.player.snapshot();
    assert_eq!((snapshot.state, rig.song()), (PlayState::Paused, 1));
    assert_eq!(rig.player.position().at, left.at);
    rig.player.resume();
    rig.until_playing();
    assert!(rig.player.position().at >= left.at);
}

#[test]
fn only_the_last_of_quick_skips_is_heard() {
    let rig = Rig::with_songs(1..=4);
    rig.backend.change(|shop| shop.held.extend([2, 3, 4]));
    rig.play(1..=4);
    rig.until_playing();
    for song in 2..=4 {
        rig.player.next();
        assert_eq!(rig.song(), song);
    }
    rig.until("the old song to stop", |core| core.engine_is_silent());
    // All pending requests are answered now, in any order.
    rig.backend.change(|shop| shop.held.clear());
    rig.until_playing();
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1, 4]);
    assert_eq!(rig.song(), 4);
}

#[test]
fn a_saved_queue_waits_paused_where_it_was() {
    let mut queue = Queue::new(1);
    let _ = queue.play([SongId(1).into()], None, source());
    let at = Duration::from_secs(1);
    let rig = Setup {
        queue: Paused {
            queue: queue.into(),
            at,
        },
        ..Setup::default()
    }
    .start();
    rig.sell([1], 2.0);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    assert_eq!(rig.calls(), []);
    rig.player.resume();
    rig.until_playing();
    assert!(rig.player.position().at >= at);
}

#[test]
fn changing_what_comes_next_drops_what_was_loaded_for_it() {
    let rig = Rig::with_songs(1..=4);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=3);
    rig.until_next_is(2);
    rig.player.remove(Section::List, [track(2)]);
    rig.until_next_is(3);
    rig.player.play_next([SongId(4).into()], source());
    rig.until_next_is(4);
    rig.player.clear(Section::List);
    assert_eq!(rig.player.shared.core().next_in_engine(), None);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!(songs(&rig.desk.heard()), [1]);
}

#[test]
fn songs_fade_over_unless_they_are_of_one_album() {
    for (albums, fades) in [([7, 8], true), ([7, 7], false)] {
        let rig = Rig::with_songs(1..=2);
        rig.player.set_fade(Fade {
            duration: Duration::from_millis(500),
            at_end: true,
            ..Fade::default()
        });
        rig.player
            .learn(&[details(1, albums[0]), details(2, albums[1])]);
        rig.player.set_mode(PlayMode::Sequence);
        rig.play(1..=2);
        rig.until_next_is(2);
        rig.desk.allow(Duration::from_secs(60));
        rig.until_state(PlayState::Paused);
        let heard = rig.desk.heard();
        let is_mixed = |sample: &&f32| !is_level(**sample, 1) && !is_level(**sample, 2);
        let mixed = heard.iter().filter(is_mixed).count();
        assert_eq!(mixed > RATE as usize / 4, fades, "{mixed}");
    }
}

/// The loudness values come from the catalog before any song is requested.
#[test]
fn an_album_keeps_its_loud_and_quiet_songs() {
    let rig = Setup {
        settings: Settings::default(),
        ..Setup::default()
    }
    .start();
    rig.sell(1..=2, 2.0);
    rig.backend.change(|shop| shop.gain = Some(-8.0));
    let song = |id, loudness| Song {
        loudness: Some(loudness),
        ..details(id, 7)
    };
    rig.player.learn(&[song(1, -1000), song(2, -1800)]);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.hear(3.0);
    let heard = rig.desk.heard();
    // The louder song is played at -14, and the other keeps its distance to it.
    for song in [1, 2] {
        let sample = heard[(2 * song - 1) * RATE as usize];
        let turned = 20.0 * (sample / level(song as u64)).log10();
        assert!((turned + 4.0).abs() < 0.05, "{turned}");
    }
}

#[test]
fn without_a_device_the_song_waits() {
    let rig = Setup {
        devices: vec![],
        ..Setup::default()
    }
    .start();
    rig.sell(1..=2, 2.0);
    rig.play(1..=2);
    rig.until_failed(ErrorKind::NoOutput);
    rig.pass(Duration::from_secs(60));
    rig.set_devices(&["headphones"]);
    let headphones = DeviceId("headphones".into());
    rig.player.select_device(Some(headphones));
    rig.until_playing();
    assert_eq!(rig.song(), 1);

    // When the device is unplugged, playback must not continue on another one.
    rig.set_devices(&["speakers"]);
    rig.until_state(PlayState::Paused);
}

#[test]
fn episodes_play_from_where_they_were_left() {
    let episode = |id| Track::Episode(EpisodeId(id));
    let rig = Rig::with_songs(1..=2);
    let half = Duration::from_millis(500);
    for id in 1..=2 {
        rig.player.set_start(episode(id), Some(half));
    }
    let list = [1, 2].map(|id| episode(id).into());
    rig.player.play(list, Some(0), source()).unwrap();
    rig.until_next_is(2);
    assert!(rig.player.position().at >= half);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2]);
    assert!(heard.len().abs_diff(3 * RATE as usize) < 10);
}

#[test]
fn it_stops_after_some_time() {
    let rig = Rig::with_songs(1..=2);
    let minute = Duration::from_secs(60);
    rig.play(1..=2);
    rig.until_playing();
    rig.player.stop_in(minute);
    // Setting the timer again restarts it.
    rig.player.stop_in(2 * minute);
    rig.pass(minute);
    rig.until_playing();
    rig.pass(minute);
    rig.until_state(PlayState::Paused);
    assert_eq!(rig.player.snapshot().timer, None);

    // A canceled timer has no effect.
    rig.player.resume();
    rig.player.stop_in(minute);
    rig.player.cancel_timer();
    rig.pass(minute);
    rig.until_playing();
}

#[test]
fn a_song_that_loads_while_paused_stays_silent() {
    let rig = Rig::with_songs([1]);
    rig.backend.change(|shop| shop.held.insert(1));
    rig.play([1]);
    rig.player.pause();
    rig.desk.allow(Duration::from_secs(1));
    rig.backend.change(|shop| shop.held.clear());
    rig.until("the engine to have the song", Core::engine_is_paused);
    assert!(rig.desk.heard().is_empty());
}

#[test]
fn a_shuffled_list_starts_with_songs_that_were_not_heard_lately() {
    let rig = Rig::with_songs(1..=40);
    let list = || (1..=40).map(|id| SongId(id).into());
    let order = || -> Vec<u64> {
        let queue = rig.player.snapshot().queue;
        let tracks = queue.current().into_iter().chain(queue.upcoming());
        tracks.map(|entry| number(entry.track)).collect()
    };
    let hour_ago = 1_700_000_000_000 - 60 * 60 * 1000;
    let heard = (1..=20).map(|id| (track(id), hour_ago));
    rig.player.recall_heard(heard);
    rig.player.set_mode(PlayMode::Shuffle);
    rig.player.play(list(), None, source()).unwrap();
    let first = order();
    assert!(first[..20].iter().all(|song| *song > 20), "{first:?}");

    // The current song also counts as heard.
    rig.until_playing();
    rig.pass(Duration::from_secs(1));
    rig.player.play(list(), None, source()).unwrap();
    let second = order();
    assert_ne!(first, second);
    assert!(!second[..20].contains(&first[0]), "{second:?}");

    rig.player.set_shuffling(Shuffling::Random);
    assert_eq!(order(), second);
    rig.player.play(list(), None, source()).unwrap();
    let random = order();
    assert!(random[..20].iter().any(|song| *song <= 20), "{random:?}");
}
