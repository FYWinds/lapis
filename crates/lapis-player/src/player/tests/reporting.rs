use lapis_model::{AlbumId, PlayEnd, PlayEvent, PlayReport, Trial};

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
    /// Waits for this many reports in total, and gives the last ones.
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
        self.clock.pass(time);
    }
}

#[test]
fn every_song_is_reported_when_it_starts_and_when_it_ends() {
    let rig = Rig::with_songs(1..=9);
    // That this fails is nothing to the music.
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

    // Silence is not listening.
    rig.player.pause();
    rig.clock.pass(10 * SECOND);
    rig.player.resume();
    rig.listen(2 * SECOND);
    rig.player.set_mode(PlayMode::Sequence);
    rig.player.set_window(false, true);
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

    // To its end, and into the next one.
    rig.until_next_is(3);
    rig.clock.pass(2 * SECOND);
    rig.desk.allow(2 * SECOND);
    let [end, start] = rig.reports(5);
    assert_eq!(
        (end.track, end.event),
        (track(2), ended(PlayEnd::Finished, 2 * SECOND))
    );
    assert_eq!((start.track, start.event), (track(3), PlayEvent::Started));

    // Another song of the same list, and then another list.
    rig.play(4..=5);
    rig.until_playing();
    let [end, _] = rig.reports(7);
    assert_eq!(end.event, ended(PlayEnd::Skipped, Duration::ZERO));
    let list = [6, 7].map(|id| SongId(id).into());
    rig.player.play(list, None, album()).unwrap();
    rig.player.play_next([SongId(8).into()], source());
    rig.until_playing();
    let [end, start] = rig.reports(9);
    assert_eq!(end.event, ended(PlayEnd::Replaced, Duration::ZERO));
    assert_eq!((start.origin, start.whole_list), (album().origin, true));
    rig.player.next();
    rig.until_playing();
    let [added] = rig.reports(11);
    assert_eq!((added.origin, added.whole_list), (source().origin, false));

    // Leaving is not going to another song.
    rig.player.clear();
    rig.play([9]);
    rig.until_playing();
    let [start] = rig.reports(12);
    assert_eq!((start.track, start.event), (track(9), PlayEvent::Started));
}

#[test]
fn a_playlist_that_is_started_as_a_whole_counts_once() {
    let rig = Rig::with_songs(2..=3);
    let counted = || rig.backend.0.get().counted.clone();
    let list = || [1, 2, 3].map(|id| SongId(id).into());
    rig.play(2..=3);
    rig.until_playing();
    rig.player.play(list(), None, album()).unwrap();
    rig.until_failed(ErrorKind::NotFound);
    rig.player.play(list(), None, source()).unwrap();
    rig.until_failed(ErrorKind::NotFound);
    assert_eq!(counted(), [0; 0], "nothing was heard");
    rig.player.next();
    rig.until_playing();
    rig.backend.0.until("the count", |shop| shop.counted == [1]);
    rig.player.next();
    rig.until_playing();
    rig.reports::<1>(5);
    assert_eq!(counted(), [1]);
}

#[test]
fn another_quality_is_a_start_but_no_end() {
    let rig = Rig::with_songs(1..=2);
    let trial = Trial {
        start: 30 * SECOND,
        end: 32 * SECOND,
    };
    rig.backend.change(|shop| {
        shop.trial = Some(trial);
        shop.duration = Some(200 * SECOND);
    });
    let file = wav(level(11), RATE, 2.0);
    rig.backend.sell(1, Quality::Lossless, file);
    rig.play(1..=2);
    rig.listen(3 * SECOND);
    rig.player.set_quality(Quality::Lossless);
    rig.until("the other quality", |core| {
        let stream = core.snapshot().stream;
        stream.is_some_and(|stream| stream.quality == Quality::Lossless)
    });
    rig.listen(SECOND);
    let [low, high] = rig.reports(2);
    assert_eq!(high.event, PlayEvent::Started);
    assert_eq!(
        (low.quality, high.quality),
        (Quality::ExHigh, Quality::Lossless)
    );
    assert_eq!((high.trial, high.duration), (Some(trial), 200 * SECOND));
    rig.player.next();
    let [end] = rig.reports(3);
    assert_eq!(end.event, ended(PlayEnd::Skipped, SECOND));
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
