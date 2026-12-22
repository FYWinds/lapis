use lapis_model::{
    ArtistId, ArtistRef, DislikeAbout, DislikeReason, Error, Pick, Picks, Result, Roamed,
};

use super::*;

fn alg(song: u64) -> Option<Arc<str>> {
    Some(format!("alg {song}").into())
}

/// Every song is by an artist of the same number, but those from 100 on are by
/// number 7.
fn picks(songs: impl IntoIterator<Item = u64>) -> Result<Picks> {
    let (picks, songs) = songs
        .into_iter()
        .map(|id| {
            let pick = Pick {
                song: SongId(id),
                play: None,
                recommended: true,
                alg: alg(id),
            };
            let artist = ArtistRef {
                id: Some(ArtistId(if id < 100 { id } else { 7 })),
                name: "".into(),
            };
            let song = Song {
                artists: [artist].into(),
                ..details(id, 0)
            };
            (pick, song)
        })
        .unzip();
    Ok(Picks { picks, songs })
}

fn failure(kind: ErrorKind) -> Result<Picks> {
    Err(Error::new(kind, "as the test wants it"))
}

fn reason(about: DislikeAbout) -> DislikeReason {
    DislikeReason {
        label: "".into(),
        about,
        key: "a key".into(),
        undoable: about == DislikeAbout::Song,
    }
}

impl Rig {
    fn answer(&self, answer: Result<Picks>) {
        self.backend.change(|shop| shop.roams.push_back(answer));
    }

    fn roams(&self) -> usize {
        let calls = self.calls().into_iter();
        calls.filter(|call| matches!(call, Call::Roam(_))).count()
    }

    /// With all these songs there to be bought, at the first of three.
    fn roaming() -> Self {
        let rig = Self::with_songs((1..=9).chain(100..=101));
        rig.answer(picks(1..=3));
        rig.player.start_roam(vec![]);
        rig.until_song(1);
        rig
    }

    #[track_caller]
    fn until_song(&self, song: u64) {
        self.until(&format!("song {song}"), |core| {
            let queue = core.snapshot().queue;
            queue.current().is_some_and(|it| number(it.track) == song)
        });
    }

    #[track_caller]
    fn until_set_back(&self, kind: SetbackKind, error: ErrorKind) -> u64 {
        self.until("the setback", |core| {
            let setback = core.snapshot().setback;
            setback.is_some_and(|it| (it.kind, it.error.kind) == (kind, error))
        });
        self.player.snapshot().setback.unwrap().number
    }
}

#[test]
fn roaming_goes_on_without_a_gap_while_more_songs_are_asked_for() {
    let rig = Rig::roaming();
    rig.until_next_is(2);
    assert_eq!((rig.song(), rig.roams()), (1, 1));
    assert_eq!(rig.calls()[1], Call::Media(1, Quality::ExHigh, Scene::Roam));
    assert_eq!(
        rig.player.picked_song(SongId(3)).unwrap().artists[0].id,
        Some(ArtistId(3))
    );

    rig.desk.allow(Duration::from_secs(2));
    rig.until_song(2);
    rig.until_next_is(3);
    assert_eq!(rig.roams(), 2);

    // The answer takes longer than the songs that are left.
    rig.desk.allow(Duration::from_secs(60));
    rig.until("the end of them", |core| {
        now(&core.snapshot()) == 3 && !core.has_started() && core.engine_is_silent()
    });
    rig.desk.until_silent();
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2, 3]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert!(heard.len().abs_diff(6 * RATE as usize) <= 3);
    assert_eq!(rig.roams(), 2);

    rig.desk.forbid();
    rig.answer(picks(4..=6));
    rig.until_song(4);
    rig.until_playing();
    // Ending is not going on.
    assert!(
        !rig.calls()
            .iter()
            .any(|call| matches!(call, Call::Skipped(..)))
    );
}

#[test]
fn a_short_answer_makes_it_ask_once_more() {
    let rig = Rig::with_songs(1..=2);
    rig.answer(picks([1]));
    rig.answer(picks([2]));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    assert_eq!(rig.roams(), 2);
}

#[test]
fn without_songs_to_roam_it_fails_until_told_to_go_on() {
    let rig = Rig::roaming();
    for _ in 0..3 {
        rig.answer(failure(ErrorKind::Offline));
    }
    rig.desk.allow(Duration::from_secs(60));
    rig.until_failed(ErrorKind::Offline);
    rig.desk.until_silent();
    assert_eq!(songs(&rig.desk.heard()), [1, 2, 3]);
    let asked = rig.roams();
    // What went on in between was nobody's concern.
    assert_eq!(rig.player.snapshot().setback, None);
    rig.clock.pass(Duration::from_secs(60));
    rig.until_failed(ErrorKind::Offline);
    assert_eq!(rig.roams(), asked);
    rig.desk.forbid();
    // Two questions may have become one while the songs rushed by.
    rig.backend.change(|shop| shop.roams.clear());

    rig.player.resume();
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    rig.player.pause();
    rig.answer(picks(4..=6));
    rig.until_song(4);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    rig.player.resume();
    rig.until_playing();
}

#[test]
fn the_kind_of_roaming_changes_behind_the_current_song() {
    let rig = Rig::roaming();
    rig.until_next_is(2);
    rig.player.next();
    rig.until_next_is(3);
    let asked = |rig: &Rig| {
        let calls = rig.calls().into_iter().filter_map(|call| match call {
            Call::Roam(like) => Some(like),
            _ => None,
        });
        calls.collect::<Vec<_>>()
    };
    // More of the old kind are on their way, and are not wanted any more.
    rig.player.start_roam(vec![SongId(8), SongId(9)]);
    rig.backend.0.until("the question", |shop| {
        shop.calls.contains(&Call::Roam(vec![8, 9]))
    });
    assert_eq!(rig.song(), 2);
    rig.until("nothing is next", |core| core.next_in_engine().is_none());
    rig.answer(picks(4..=6));
    rig.until_next_is(4);
    assert_eq!(rig.song(), 2);

    // It stays that kind.
    let second = Duration::from_secs(1);
    for song in [4, 5] {
        rig.clock.pass(second);
        rig.player.next();
        assert_eq!(rig.song(), song);
    }
    rig.backend.0.until("another question", |shop| {
        let roams = shop.calls.iter();
        roams.filter(|call| matches!(call, Call::Roam(_))).count() == 4
    });
    assert_eq!(asked(&rig), [vec![], vec![], vec![8, 9], vec![8, 9]]);
    rig.until_playing();
}

#[test]
fn an_answer_that_comes_while_something_else_is_asked_counts_for_nothing() {
    let rig = Rig::roaming();
    rig.until_next_is(2);
    rig.player.next();
    rig.until_next_is(3);
    let mut core = rig.player.shared.core();
    rig.answer(picks(4..=6));
    // Time for it to come as far as it can.
    thread::sleep(Duration::from_millis(100));
    core.start_roam(vec![SongId(8)]);
    drop(core);
    rig.backend.0.until("the question", |shop| {
        shop.calls.contains(&Call::Roam(vec![8]))
    });
    rig.answer(picks(7..=9));
    rig.until_next_is(7);
}

#[test]
fn another_kind_of_roaming_is_another_try() {
    let rig = Rig::with_songs(1..=9);
    rig.answer(picks(1..=3));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    rig.player.clear(Section::List);
    rig.answer(failure(ErrorKind::Offline));
    rig.player.next();
    rig.until_failed(ErrorKind::Offline);
    rig.player.start_roam(vec![SongId(9)]);
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    rig.answer(picks(4..=6));
    rig.until_song(4);
    rig.until_playing();
}

#[test]
fn the_last_song_goes_on_until_there_is_another() {
    let rig = Rig::with_songs(1..=9);
    rig.answer(picks([1]));
    rig.answer(failure(ErrorKind::Server));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    rig.until_playing();
    rig.answer(failure(ErrorKind::Server));
    rig.clock.pass(Duration::from_secs(1));
    rig.player.next();
    rig.until_set_back(SetbackKind::Roam, ErrorKind::Server);
    assert_eq!(rig.song(), 1);
    assert_eq!(rig.player.snapshot().state, PlayState::Playing);

    rig.answer(picks(4..=6));
    rig.clock.pass(Duration::from_secs(1));
    rig.player.next();
    rig.until_song(4);
    rig.until_playing();
}

#[test]
fn a_list_goes_on_until_there_is_something_to_roam() {
    let rig = Rig::with_songs(1..=9);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.answer(failure(ErrorKind::Server));
    rig.player.start_roam(vec![]);
    let first = rig.until_set_back(SetbackKind::Roam, ErrorKind::Server);
    assert_eq!(rig.song(), 1);
    rig.answer(failure(ErrorKind::Server));
    rig.player.start_roam(vec![]);
    rig.until("another one", |core| {
        core.snapshot().setback.is_some_and(|it| it.number != first)
    });
    rig.until_state(PlayState::Playing);

    // Fetched ahead of time, they do not start by themselves.
    rig.answer(picks(4..=6));
    rig.player.prepare_roam(vec![]);
    rig.until("songs", |core| {
        core.snapshot().queue.roam().current().is_some()
    });
    assert_eq!((rig.song(), rig.roams()), (1, 3));
    rig.player.prepare_roam(vec![]);
    rig.player.start_roam(vec![]);
    assert_eq!((rig.song(), rig.roams()), (4, 3));
    rig.until_playing();
}

#[test]
fn the_service_learns_what_is_skipped_and_disliked() {
    let rig = Rig::with_songs((1..=9).chain(100..=101));
    rig.answer(picks([1, 2, 7, 100, 4, 101, 5, 6]));
    rig.player.start_roam(vec![]);
    let second = Duration::from_secs(1);
    let told = |rig: &Rig, count: usize| {
        let about = |call: &Call| matches!(call, Call::Skipped(..) | Call::Disliked(..));
        rig.backend.0.until("word of it", |shop| {
            shop.calls.iter().filter(|call| about(call)).count() == count
        });
        let mut calls: Vec<_> = rig.calls().into_iter().filter(about).collect();
        calls.split_off(count - 1).remove(0)
    };
    let roamed = |song| Roamed {
        song: SongId(song),
        alg: alg(song),
    };

    rig.until_song(1);
    rig.until_playing();
    rig.clock.pass(3 * second);
    rig.player.next();
    assert_eq!(told(&rig, 1), Call::Skipped(roamed(1), 3 * second));
    // Too soon after that.
    rig.player.next();
    assert!(!rig.player.dislike(reason(DislikeAbout::Song)));
    assert_eq!(rig.song(), 2);

    rig.until_playing();
    rig.clock.pass(second);
    rig.player.next();
    assert_eq!(told(&rig, 2), Call::Skipped(roamed(2), second));
    rig.until_playing();
    rig.clock.pass(2 * second);
    rig.backend
        .change(|shop| shop.refuse_dislike = Some(ErrorKind::Refused));
    assert!(rig.player.dislike(reason(DislikeAbout::Artist)));
    // The next one is by the same artist.
    assert_eq!(rig.song(), 4);
    assert_eq!(told(&rig, 4), Call::Skipped(roamed(7), 2 * second));
    let disliked = Call::Disliked(roamed(7), "a key".into());
    assert!(rig.calls().contains(&disliked));
    rig.until_set_back(SetbackKind::Dislike, ErrorKind::Refused);
    rig.clock.pass(second);
    rig.player.next();
    assert_eq!(rig.song(), 5, "there was another by that artist");

    // What the user put in is none of the service's business.
    rig.player.play_next([SongId(9).into()], source());
    rig.answer(picks(31..=33));
    rig.until("more songs", |core| {
        !core.snapshot().queue.roam().is_waiting()
    });
    rig.clock.pass(second);
    rig.player.next();
    told(&rig, 6);
    rig.clock.pass(second);
    assert!(!rig.player.dislike(reason(DislikeAbout::Song)));
    rig.player.next();
    assert_eq!(rig.song(), 6);
    let skipped = |call: &Call| matches!(call, Call::Skipped(song, _) if song.song.0 == 9);
    assert!(!rig.calls().iter().any(skipped));
}

#[test]
fn a_dislike_is_taken_back_after_it_was_told() {
    let rig = Rig::with_songs(1..=9);
    rig.answer(picks(1..=9));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    let second = Duration::from_secs(1);
    // Not every reason can be taken back.
    for about in [DislikeAbout::Artist, DislikeAbout::Song] {
        assert!(rig.player.dislike(reason(about)));
        assert_eq!(rig.song(), 2);
        assert!(rig.player.undo_dislike(SongId(1)));
        assert_eq!(rig.song(), 1);
        rig.clock.pass(second);
    }
    let undone = Call::Undone(1, "a key".into());
    rig.backend
        .0
        .until("the last word", |shop| shop.calls.contains(&undone));
    let mut calls = rig.calls();
    calls.retain(|call| matches!(call, Call::Disliked(..) | Call::Undone(..)));
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[2], undone);
    // Only once.
    assert!(!rig.player.undo_dislike(SongId(1)));
    assert_eq!(rig.song(), 1);
}

#[test]
fn every_dislike_is_taken_back_on_its_own() {
    let rig = Rig::with_songs(1..=9);
    rig.answer(picks(1..=9));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    let second = Duration::from_secs(1);
    let until_undone = |song| {
        let undone = Call::Undone(song, "a key".into());
        let told = |shop: &crate::testing::Shop| shop.calls.contains(&undone);
        rig.backend.0.until("the service knows", told);
    };
    for next in [2, 3] {
        assert!(rig.player.dislike(reason(DislikeAbout::Song)));
        assert_eq!(rig.song(), next);
        rig.clock.pass(second);
    }
    // The other one stays disliked, and does not come up again.
    assert!(rig.player.undo_dislike(SongId(1)));
    assert_eq!(rig.song(), 1);
    until_undone(1);
    rig.player.next();
    assert_eq!(rig.song(), 3);

    // The service is told even if there is no going back to the song.
    rig.play([9]);
    assert!(!rig.player.undo_dislike(SongId(2)));
    assert_eq!(rig.song(), 9);
    until_undone(2);
    let queue = rig.player.snapshot().queue;
    assert_eq!(number(queue.roam().current().unwrap().track), 3);
}

#[test]
fn the_heartbeat_mode_does_not_touch_the_current_song() {
    let rig = Rig::with_songs(1..=9);
    let heart = |answer| rig.backend.change(|shop| shop.hearts.push_back(answer));
    let mode = || rig.player.snapshot().queue.mode();
    rig.player.set_mode(PlayMode::Sequence);
    rig.play(1..=3);
    rig.until_next_is(2);

    // The current song is not a liked one, so another stands in for it.
    assert!(rig.player.start_heartbeat([SongId(8).into()]));
    assert!(!rig.player.start_heartbeat([SongId(8).into()]));
    rig.backend.0.until("the question", |shop| {
        shop.calls.contains(&Call::Heartbeat(8))
    });
    rig.until_next_is(2);
    heart(picks([4, 5]));
    rig.until_next_is(4);
    assert_eq!((rig.song(), mode()), (1, PlayMode::Heartbeat));
    rig.player.leave_heartbeat();
    rig.until_next_is(2);
    assert_eq!((rig.song(), mode()), (1, PlayMode::Sequence));

    // An answer that comes too late changes nothing.
    assert!(rig.player.start_heartbeat([SongId(1).into()]));
    rig.backend.0.until("the question", |shop| {
        shop.calls.contains(&Call::Heartbeat(1))
    });
    rig.player.set_mode(PlayMode::LoopOne);
    heart(picks([6]));
    rig.backend
        .0
        .until("the answer is taken", |shop| shop.hearts.is_empty());
    rig.until_next_is(1);
    assert_eq!(mode(), PlayMode::LoopOne);

    heart(failure(ErrorKind::Server));
    assert!(rig.player.start_heartbeat([SongId(1).into()]));
    rig.until_set_back(SetbackKind::Heartbeat, ErrorKind::Server);
    assert_eq!(mode(), PlayMode::LoopAll);
    rig.until_next_is(2);

    rig.hear(0.5);
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
}
