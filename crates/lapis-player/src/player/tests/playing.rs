use lapis_model::{Block, EpisodeId, Playability, PodcastId};

use super::*;

#[test]
fn songs_follow_each_other_without_a_gap() {
    let rig = Rig::with_songs(1..=3);
    let mut watch = rig.player.watch();
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=3);
    assert!(block_on(watch.changed()));
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    rig.desk.allow(Duration::from_millis(100));
    rig.until_playing();
    rig.until_next_is(2);
    rig.desk.allow(Duration::from_secs(2));
    rig.until("the second song", |core| now(&core.snapshot()) == 2);
    rig.until_next_is(3);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);

    rig.desk.until_silent();
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2, 3]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert!(
        heard.len().abs_diff(3 * 2 * RATE as usize) <= 2,
        "{}",
        heard.len()
    );
    // One question for each, all told where the song is from.
    let calls = rig.calls().into_iter();
    let media: Vec<_> = calls
        .filter(|call| matches!(call, Call::Media(..)))
        .collect();
    let expected = [1, 2, 3].map(|song| Call::Media(song, Quality::ExHigh, Scene::Liked));
    assert_eq!(media, expected);

    // It can be played once more.
    assert_eq!(rig.song(), 3);
    rig.desk.forbid();
    rig.player.resume();
    rig.until_playing();
}

#[test]
fn one_song_repeats_without_a_gap_and_without_asking_again() {
    let rig = Rig::with_songs(1..=2);
    rig.player.set_mode(PlayMode::LoopOne);
    rig.play(1..=2);
    let mut last = None;
    for _ in 0..4 {
        // Not the one from before the song started over.
        rig.until_playing();
        rig.until("it is next again", |core| core.next_in_engine() != last);
        rig.until_next_is(1);
        last = rig.player.shared.core().next_in_engine();
        // Into the next round, thanks to what was heard before.
        rig.hear(2.0);
    }
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert_eq!(rig.backend.0.get().media(), [1]);

    rig.player.next();
    assert_eq!(rig.song(), 2);
}

#[test]
fn only_the_last_of_quick_skips_is_heard() {
    let rig = Rig::with_songs(1..=5);
    rig.backend.change(|shop| shop.held.extend([2, 3, 4]));
    rig.play(1..=5);
    rig.hear(0.1);
    for song in 2..=5 {
        rig.player.next();
        assert_eq!(rig.song(), song);
    }
    rig.until_open();
    rig.hear(0.5);
    // What was asked for is given up. Most of it was not even asked for.
    rig.backend
        .0
        .until("the old questions are dropped", |shop| {
            let old = shop
                .media()
                .iter()
                .filter(|song| (2..5).contains(*song))
                .count();
            let calls = shop.calls.iter();
            calls
                .filter(|call| matches!(call, Call::Dropped(_)))
                .count()
                == old
        });
    // Answers that come all the same are for nobody.
    rig.backend.change(|shop| shop.held.clear());
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1, 5]);
    rig.until_playing();
    assert_eq!(
        (rig.song(), rig.player.snapshot().state),
        (5, PlayState::Playing)
    );
}

#[test]
fn the_old_song_stops_when_the_user_skips() {
    let rig = Rig::with_songs(1..=2);
    rig.backend.change(|shop| shop.held.insert(2));
    rig.play(1..=2);
    rig.hear(0.1);
    rig.player.next();
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    assert_eq!(rig.player.position().at, Duration::ZERO);
    rig.until("the engine stops", |core| core.engine_is_silent());
    rig.backend.change(|shop| shop.held.clear());
    rig.hear(0.1);
    assert!(rig.desk.has_heard(2));
}

#[test]
fn pausing_while_a_song_loads_keeps_it_silent() {
    let rig = Rig::with_songs(1..=2);
    rig.backend.change(|shop| shop.held.insert(1));
    rig.play(1..=2);
    rig.player.pause();
    rig.desk.allow(Duration::from_secs(1));
    rig.backend.change(|shop| shop.held.clear());
    rig.until("the song is there", |core| core.is_open());
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    assert!(rig.desk.heard().is_empty());
    rig.player.resume();
    rig.until_playing();
    rig.desk.sound.until("sound", |sound| sound.count > 0);
}

#[test]
fn a_saved_queue_waits_paused_where_it_was() {
    let mut queue = Queue::new(1);
    let songs = [1, 2].map(|id| SongId(id).into());
    let _ = queue.play(songs, Some(1), source());
    let rig = Setup {
        queue: Paused {
            queue: queue.into(),
            at: Duration::from_secs(1),
        },
        ..Setup::default()
    }
    .start();
    rig.sell(1..=2, 2.0);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    assert_eq!(rig.player.position().at, Duration::from_secs(1));
    assert_eq!(rig.calls(), []);

    rig.player.resume();
    rig.until_next_is(1);
    rig.hear(1.5);
    // Half of what is left of a second is of the next song.
    let heard = rig.desk.heard();
    let second = heard.iter().filter(|sample| is_level(**sample, 2)).count();
    assert!(second.abs_diff(RATE as usize) < 1000, "{second}");
}

#[test]
fn changing_what_comes_next_drops_what_was_loaded_for_it() {
    let rig = Rig::with_songs(1..=5);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=3);
    rig.until_next_is(2);
    rig.player.set_mode(PlayMode::LoopOne);
    rig.until_next_is(1);
    rig.player.set_mode(PlayMode::Sequence);
    rig.until_next_is(2);
    rig.player.play_next([SongId(5).into()], source());
    rig.until_next_is(5);
    rig.player.remove(Section::List, [track(5)]);
    rig.player
        .move_upcoming(Section::List, track(3), Section::List, 0);
    rig.until_next_is(3);
    rig.player.clear(Section::List);
    assert_eq!(rig.player.shared.core().next_in_engine(), None);
    rig.player.play_next([SongId(4).into()], source());
    rig.until_next_is(4);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!(songs(&rig.desk.heard()), [1, 4]);
}

#[test]
fn songs_in_line_are_loaded_ahead_and_play_before_the_list() {
    let rig = Rig::with_songs(1..=5);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=2);
    rig.until_next_is(2);
    // Added the other way, it stays where it is.
    rig.player.play_next([SongId(3).into()], source());
    rig.until_next_is(3);
    rig.player.set_adding(Adding::Line);
    rig.player.play_next([SongId(5).into()], source());
    rig.until_next_is(5);
    rig.player.play_next([SongId(4).into()], source());
    rig.player
        .move_upcoming(Section::Line, track(4), Section::Line, 0);
    rig.until_next_is(4);
    rig.player.set_mode(PlayMode::LoopOne);
    rig.until_next_is(1);
    rig.player.set_mode(PlayMode::Sequence);
    rig.until_next_is(4);
    rig.player.clear(Section::Line);
    rig.until_next_is(3);
    rig.player
        .play_next([4, 5].map(|id| SongId(id).into()), source());
    rig.until_next_is(4);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    assert_eq!(songs(&rig.desk.heard()), [1, 4, 5, 3, 2]);
}

#[test]
fn a_blocked_song_is_passed_over_as_soon_as_that_is_known() {
    let rig = Rig::with_songs(1..=3);
    rig.play(1..=3);
    rig.until_next_is(2);
    let mut song = details(2, 0);
    song.access.play = Playability::Blocked(Block::NoCopyright);
    rig.player.learn([&song]);
    rig.until_next_is(3);
    // Also when it comes back in a list of mere numbers.
    let list = [1, 2].map(|id| SongId(id).into());
    let refused = rig.player.play(list, Some(1), source());
    assert_eq!(refused, Err(Refused::Blocked(Block::NoCopyright)));
    assert_eq!(rig.song(), 1);
}

#[test]
fn nobody_is_told_when_nothing_is_new() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.player.learn([&details(1, 0), &details(2, 0)]);
    let queue = rig.player.snapshot().queue;
    let mut watch = rig.player.watch();
    rig.player.learn([&details(1, 0), &details(3, 0)]);
    assert!(Arc::ptr_eq(&queue, &rig.player.snapshot().queue));
    assert_eq!(block_on(future::poll_once(watch.changed())), None);
}

#[test]
fn songs_fade_over_unless_they_are_of_one_album() {
    let fade = Fade {
        duration: Duration::from_millis(500),
        at_end: true,
        ..Fade::default()
    };
    let is_mixed = |keep_albums, albums: [u64; 2]| {
        let rig = Setup {
            settings: Settings {
                fade: Fade {
                    keep_albums,
                    ..fade
                },
                ..Setup::default().settings
            },
            ..Setup::default()
        }
        .start();
        rig.sell(1..=2, 2.0);
        rig.player
            .learn(&[details(1, albums[0]), details(2, albums[1])]);
        rig.player.set_mode(PlayMode::Sequence);
        rig.play(1..=2);
        rig.until_next_is(2);
        rig.desk.allow(Duration::from_secs(60));
        rig.until_state(PlayState::Paused);
        let heard = rig.desk.heard();
        let mixed = heard
            .iter()
            .filter(|s| !is_level(**s, 1) && !is_level(**s, 2));
        let mixed = mixed.count();
        assert!(mixed == 0 || mixed > RATE as usize / 4, "{mixed}");
        mixed > 0
    };
    assert!(is_mixed(true, [7, 8]));
    assert!(!is_mixed(true, [7, 7]));
    assert!(is_mixed(false, [7, 7]));
    // Not in any album is not the same album.
    assert!(is_mixed(true, [0, 0]));
}

/// The catalogue tells before any of them is asked for.
#[test]
fn an_album_of_the_service_keeps_its_loud_and_quiet_songs() {
    for (second, expected) in [(Some(-1800), [-4.0, -4.0]), (None, [-6.0, -6.0])] {
        let rig = Setup {
            settings: Settings::default(),
            ..Setup::default()
        }
        .start();
        rig.sell(1..=2, 2.0);
        rig.backend.change(|shop| shop.gain = Some(-8.0));
        let song = |id, loudness| Song {
            loudness,
            ..details(id, 7)
        };
        rig.player.learn(&[song(1, Some(-1000)), song(2, second)]);
        rig.player.set_mode(PlayMode::Sequence);
        rig.play(1..=2);
        rig.until_next_is(2);
        rig.desk.allow(Duration::from_secs(60));
        rig.until_state(PlayState::Paused);
        let heard = rig.desk.heard();
        let turned = [1, 2].map(|song: u64| {
            let sample = heard[(2 * song as usize - 1) * RATE as usize];
            20.0 * (sample / level(song)).log10()
        });
        let is_near = |(one, other): (&f32, &f32)| (one - other).abs() < 0.05;
        assert!(turned.iter().zip(&expected).all(is_near), "{turned:?}");
    }
}

#[test]
fn a_fade_when_skipping_lets_the_old_song_go_on_until_the_new_one_is_there() {
    let rig = Rig::with_songs(1..=2);
    rig.player.set_fade(Fade {
        duration: Duration::from_millis(200),
        on_skip: true,
        ..Fade::default()
    });
    rig.backend.change(|shop| shop.held.insert(2));
    rig.play(1..=2);
    rig.hear(0.1);
    rig.until_playing();
    rig.player.next();
    assert_eq!(
        (rig.song(), rig.player.snapshot().state),
        (2, PlayState::Loading)
    );
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    rig.backend.change(|shop| shop.held.clear());
    rig.until_playing();
    rig.hear(0.5);
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
}

#[test]
fn a_song_still_fades_in_when_another_quality_is_wanted_on_the_way() {
    let rig = Rig::with_songs(1..=2);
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
    // The same song at another level, to tell them apart.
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
    // The next song has nothing better, but that has to be asked for.
    rig.until_next_is(2);
    assert_eq!(rig.backend.0.get().media(), [1, 2, 1, 2]);

    rig.player.set_quality(Quality::HiRes);
    rig.until("there is nothing better", |core| !core.is_switching());
    rig.hear(0.2);
    assert_eq!(rig.backend.0.get().media()[4..], [1, 2]);
    assert_eq!(songs(&rig.desk.heard()), [1, 11]);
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
    rig.clock.pass(Duration::from_secs(60));
    assert_eq!(rig.song(), 1);
    rig.desk.set_devices(&["headphones"]);
    rig.desk.allow(Duration::from_millis(100));
    rig.until_playing();
    assert_eq!(rig.song(), 1);
    assert_eq!(
        rig.player.snapshot().output.unwrap().name.as_ref(),
        "headphones"
    );
}

#[test]
fn episodes_play_from_where_they_were_left() {
    let episode = |id| Track::Episode(EpisodeId(id));
    let rig = Rig::with_songs(2..=2);
    // Long enough that preloading the other one, however slow the machine, is
    // over well before this one is.
    rig.sell([1], 20.0);
    let half = Duration::from_millis(500);
    rig.player.set_start(episode(1), Some(half));
    rig.player.set_start(episode(2), Some(half));
    let list = [1, 2].map(|id| episode(id).into());
    let podcast = Source {
        origin: Origin::Podcast(PodcastId(1)),
        name: "a podcast".into(),
        scene: Scene::Elsewhere,
    };
    rig.player.play(list, Some(0), podcast).unwrap();
    rig.until_next_is(2);
    assert!(rig.player.position().at >= half);
    // Also when that changes after it was made ready.
    let before = rig.player.shared.core().next_in_engine();
    rig.player.set_start(episode(2), Some(3 * half));
    assert_ne!(rig.player.shared.core().next_in_engine(), before);
    rig.desk.allow(Duration::from_secs(60));
    rig.until_state(PlayState::Paused);
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2]);
    assert!(
        heard.len().abs_diff(20 * RATE as usize) < 10,
        "{}",
        heard.len()
    );
    // Beginning anew is the caller's to say.
    rig.desk.forbid();
    rig.player.set_start(episode(1), None);
    rig.player.jump(Section::List, episode(1));
    assert_eq!(rig.player.position().at, Duration::ZERO);
}

#[test]
fn only_episodes_play_at_another_speed() {
    let rig = Rig::with_songs(1..=3);
    let episode = |id| Track::Episode(EpisodeId(id));
    rig.player.set_mode(PlayMode::Sequence);
    rig.player.set_podcast_speed(f32::NAN);
    assert_eq!(rig.player.snapshot().settings.podcast_speed, 1.0);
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
    // Two episodes of two seconds at twice the speed, and a song.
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
    // Also when the next one was made ready before.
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
    // Taken back, one follows the other as before.
    rig.player.stop_after_track();
    rig.player.cancel_timer();
    rig.until_next_is(1);
}

#[test]
fn it_stops_after_some_time() {
    let rig = Rig::with_songs(1..=2);
    let minute = Duration::from_secs(60);
    rig.play(1..=2);
    rig.until_playing();
    rig.player.stop_in(minute);
    rig.player.stop_in(2 * minute);
    let at = rig.clock.now() + 2 * minute;
    assert_eq!(rig.player.snapshot().timer, Some(Timer::At(at)));
    rig.clock.pass(minute);
    rig.until_playing();
    rig.clock.pass(minute);
    rig.until_state(PlayState::Paused);
    assert_eq!(rig.player.snapshot().timer, None);
    // It rings once.
    rig.player.resume();
    rig.player.stop_in(minute);
    rig.player.cancel_timer();
    rig.clock.pass(minute);
    rig.until_playing();
    rig.player.stop_in(Duration::MAX);
    assert_eq!(rig.player.snapshot().timer, None);
}

#[test]
fn each_account_has_its_own_queue() {
    let rig = Rig::with_songs(1..=4);
    rig.play(1..=2);
    rig.hear(1.0);
    let left = rig.switch_to(None);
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
fn clearing_forgets_everything_and_watchers_learn_of_the_end() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    rig.hear(0.1);
    rig.switch_to(None);
    let snapshot = rig.player.snapshot();
    assert_eq!((snapshot.state, snapshot.stream), (PlayState::Empty, None));
    rig.until("silence", |core| core.engine_is_silent());

    let mut watch = rig.player.watch();
    let watcher = thread::spawn(move || block_on(async { while watch.changed().await {} }));
    drop(rig);
    watcher.join().unwrap();
}
