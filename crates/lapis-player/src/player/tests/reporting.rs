use lapis_model::{AlbumId, Membership, PlayEnd, PlayEvent, PlayReport, UserId};

use super::*;

const SECOND: Duration = Duration::from_secs(1);

fn album() -> Source {
    Source {
        origin: Origin::Album(AlbumId(5)),
        name: "an album".into(),
        scene: Scene::Elsewhere,
    }
}

fn ended(why: PlayEnd, listened: Duration) -> PlayEvent {
    PlayEvent::Ended { why, listened }
}

impl Rig {
    /// Waits for this many reports in total and returns the last ones.
    #[track_caller]
    fn reports<const N: usize>(&self, count: usize) -> [PlayReport; N] {
        self.backend
            .0
            .until("the reports", |shop| shop.reports.len() >= count);
        let reports = self.backend.0.get().reports.clone();
        assert_eq!(reports.len(), count, "{reports:#?}");
        reports[count - N..].to_vec().try_into().unwrap()
    }

    /// Lets the current song play for some time.
    #[track_caller]
    fn listen(&self, time: Duration) {
        self.until_playing();
        self.pass(time);
    }
}

#[test]
fn every_song_is_reported_when_it_starts_and_when_it_ends() {
    let rig = Rig::with_songs(1..=9);
    // Failing reports do not affect playback.
    rig.backend
        .change(|shop| shop.refuse_reports = Some(ErrorKind::Storage));
    rig.backend.change(|shop| shop.duration = Some(2 * SECOND));
    rig.play(1..=3);
    rig.listen(3 * SECOND);
    let [first] = rig.reports(1);
    let expected = PlayReport {
        event: PlayEvent::Started,
        track: track(1),
        origin: Origin::Playlist(PlaylistId(1)),
        scene: Scene::Liked,
        whole_list: false,
        picked: Some(track(1)),
        mode: PlayMode::LoopAll,
        alg: None,
        quality: Quality::ExHigh,
        duration: 2 * SECOND,
        trial: None,
        from_file: false,
        focused: true,
        mini: false,
    };
    assert_eq!(first, expected);

    // Paused time does not count as listening time.
    rig.player.pause();
    rig.pass(10 * SECOND);
    rig.player.resume();
    rig.listen(2 * SECOND);
    rig.player.set_mode(PlayMode::Sequence);
    rig.player.set_window(Window {
        focused: false,
        mini: true,
    });
    rig.player.next();
    let [end] = rig.reports(2);
    let expected = PlayReport {
        event: ended(PlayEnd::Skipped, 5 * SECOND),
        mode: PlayMode::Sequence,
        focused: false,
        mini: true,
        ..expected
    };
    assert_eq!(end, expected);

    // Song 2 plays to its end, and song 3 starts.
    rig.until_next_is(3);
    rig.pass(2 * SECOND);
    rig.desk.allow(2 * SECOND);
    let [end, start] = rig.reports(5);
    assert_eq!(
        (end.track, end.event),
        (track(2), ended(PlayEnd::Finished, 2 * SECOND))
    );
    assert_eq!((start.track, start.event), (track(3), PlayEvent::Started));

    // Play another song of the same list, then another list.
    rig.play(4..=5);
    rig.until_playing();
    let [end, _] = rig.reports(7);
    assert_eq!(end.event, ended(PlayEnd::Skipped, Duration::ZERO));
    let list = [6, 7].map(|id| SongId(id).into());
    rig.player.play(list, None, album()).unwrap();
    rig.player.set_adding(Adding::Line);
    rig.player.play_next([SongId(8).into()], source());
    rig.until_playing();
    let [end, start] = rig.reports(9);
    assert_eq!(end.event, ended(PlayEnd::Replaced, Duration::ZERO));
    assert_eq!((start.origin, start.whole_list), (album().origin, true));
    assert_eq!(start.picked, None);
    rig.player.next();
    rig.until_playing();
    let [added] = rig.reports(11);
    assert_eq!((added.origin, added.whole_list), (source().origin, false));
    assert_eq!(added.picked, None);

    // Switching accounts is not reported as skipping.
    rig.switch_to(None);
    rig.play([9]);
    rig.until_playing();
    let [start] = rig.reports(12);
    assert_eq!((start.track, start.event), (track(9), PlayEvent::Started));
}

#[test]
fn a_playlist_counts_once_each_time_it_is_started() {
    let rig = Rig::with_songs(2..=4);
    let counted = || rig.backend.0.get().counted.clone();
    let play = |start, source| {
        let list = [1, 2, 3, 4].map(|id| SongId(id).into());
        rig.player.play(list, start, source).unwrap();
    };
    play(None, album());
    rig.until_failed(ErrorKind::NotFound);
    play(None, source());
    rig.until_failed(ErrorKind::NotFound);
    assert_eq!(counted(), [0; 0], "nothing was audible");
    rig.player.next();
    rig.until_playing();
    rig.backend.0.until("the count", |shop| shop.counted == [1]);

    // Switching to other songs of the playlist does not count again.
    rig.player.next();
    rig.until_playing();
    play(Some(3), source());
    rig.until_playing();
    rig.reports::<1>(5);
    assert_eq!(counted(), [1]);

    // Returning from another list counts, even with a selected song. So does
    // starting the whole playlist again.
    play(Some(1), album());
    rig.until_playing();
    play(Some(2), source());
    rig.until_playing();
    rig.backend
        .0
        .until("the second count", |shop| shop.counted == [1, 1]);
    play(None, source());
    rig.player.next();
    rig.until_playing();
    rig.backend
        .0
        .until("the third count", |shop| shop.counted == [1, 1, 1]);
}

#[test]
fn the_last_reports_are_handed_over_before_leaving() {
    for answers in [true, false] {
        let rig = Rig::with_songs(1..=3);
        rig.backend.change(|shop| shop.hold_reports = true);
        rig.play(1..=3);
        rig.until_playing();
        rig.player.next();
        rig.until_playing();
        // The first report is being sent, and two more are waiting.
        rig.reports::<1>(1);
        let Rig {
            player,
            backend,
            clock,
            ..
        } = rig;
        let leaving = thread::spawn(move || drop(player));
        clock.until_asleep(SECOND);
        if answers {
            backend.change(|shop| shop.hold_reports = false);
            leaving.join().unwrap();
            assert_eq!(backend.0.get().reports.len(), 3);
        } else {
            // Shutdown does not wait forever.
            clock.pass(SECOND);
            leaving.join().unwrap();
            assert_eq!(backend.0.get().reports.len(), 1);
        }
    }
}

#[test]
fn another_quality_is_a_start_even_if_it_is_the_same_file() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    rig.listen(3 * SECOND);
    rig.player.set_quality(Quality::Lossless);
    let [start] = rig.reports(2);
    assert_eq!(
        (start.event, start.quality),
        (PlayEvent::Started, Quality::ExHigh)
    );

    // Nothing is reported before playback is audible.
    rig.player.pause();
    rig.player.set_quality(Quality::HiRes);
    rig.until("the response", |core| !core.is_switching());
    rig.reports::<1>(2);
    rig.player.resume();
    let [start] = rig.reports(3);
    assert_eq!(start.event, PlayEvent::Started);
    rig.listen(SECOND);
    rig.player.next();
    let [end] = rig.reports(4);
    assert_eq!(end.event, ended(PlayEnd::Skipped, SECOND));
}

#[test]
fn the_last_song_ends_only_once_it_is_over() {
    let rig = Rig::with_songs([1]);
    rig.player.set_mode(PlayMode::Sequence);
    rig.play([1]);
    rig.listen(SECOND);
    // There is no next song, so the current one keeps playing.
    rig.player.next();
    rig.listen(SECOND);
    rig.reports::<1>(1);
    rig.desk.allow(3 * SECOND);
    rig.until_state(PlayState::Paused);
    let [end] = rig.reports(2);
    assert_eq!(end.event, ended(PlayEnd::Finished, 2 * SECOND));
}

#[test]
fn only_what_was_heard_is_reported_as_failed() {
    let rig = Rig::with_songs([1, 3]);
    rig.backend
        .change(|shop| shop.stop_at.insert(3, super::SECOND));
    rig.play(1..=3);
    rig.until_playing();
    rig.player.next();
    rig.until_failed(ErrorKind::NotFound);
    let [end] = rig.reports(2);
    assert_eq!(end.track, track(1));

    rig.player.next();
    rig.listen(SECOND);
    rig.backend.change(|shop| shop.offline = true);
    rig.desk.allow(60 * SECOND);
    rig.clock.sleep_over(Duration::from_millis(500));
    rig.until_failed(ErrorKind::Offline);
    let [start, end] = rig.reports(4);
    assert_eq!((start.track, start.event), (track(3), PlayEvent::Started));
    let PlayEvent::Ended { why, listened } = end.event else {
        panic!("{end:?}");
    };
    assert_eq!(why, PlayEnd::Failed);
    assert!(listened >= SECOND, "{listened:?}");
}

#[test]
fn the_same_recording_is_asked_for_in_place_of_a_song_that_is_not_given() {
    // Song 1 has no audio.
    let rig = Rig::with_songs(5..=5);
    let mut song = details(1, 0);
    song.access.stand_in = Some(SongId(5));
    rig.player.learn([&song]);
    rig.play(1..=1);
    rig.until_playing();
    assert_eq!(rig.song(), 1, "the queue still contains the original song");
    let [report] = rig.reports(1);
    assert_eq!(report.track, track(5));
}

#[test]
fn what_one_account_played_is_not_reported_for_the_next() {
    let other = Some(Listener {
        user: UserId(2),
        membership: Membership::None,
    });
    let ways: [fn(&Rig, Option<Listener>); 2] = [
        |rig, other| {
            rig.switch_to(other);
        },
        |rig, other| rig.player.set_listener(other),
    ];
    for change in ways {
        let rig = Rig::with_songs(1..=4);
        rig.backend.change(|shop| shop.hold_reports = true);
        rig.play(1..=3);
        rig.until_playing();
        rig.player.next();
        rig.until_playing();
        // The first report is being sent, and two more are waiting.
        rig.reports::<1>(1);
        change(&rig, other);
        rig.backend.change(|shop| shop.hold_reports = false);
        rig.play([4]);
        rig.until_playing();
        let [start] = rig.reports(2);
        assert_eq!((start.track, start.event), (track(4), PlayEvent::Started));
    }
}
