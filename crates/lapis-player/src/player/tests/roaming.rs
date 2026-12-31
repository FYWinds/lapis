use lapis_model::{
    ArtistId, ArtistRef, DislikeAbout, DislikeReason, Error, Pick, Picks, Result, Roamed,
};

use super::*;
use crate::testing::{Halt, Shop, Watched};

fn alg(song: u64) -> Option<Arc<str>> {
    Some(format!("alg {song}").into())
}

/// Every song has an artist with the same number, except that songs from 100 on
/// are by artist 7.
pub(super) fn picks(songs: impl IntoIterator<Item = u64>) -> Result<Picks> {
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
    Err(Error::new(kind, "test error"))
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

    /// Starts roaming with three songs, at the first one.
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
fn an_answer_that_comes_while_something_else_is_asked_counts_for_nothing() {
    let rig = Rig::roaming();
    rig.until_next_is(2);
    rig.player.next();
    rig.until_next_is(3);
    let halt = Arc::new(Watched::new(Halt::Awaited));
    rig.backend.change(|shop| shop.halt = Some(halt.clone()));
    rig.answer(picks(4..=6));
    halt.until("the response", |halt| *halt == Halt::Reached);
    rig.player.start_roam(vec![SongId(8)]);
    halt.change(|halt| *halt = Halt::Over);
    rig.backend.0.until("the request", |shop| {
        shop.calls.contains(&Call::Roam(vec![8]))
    });
    rig.answer(picks(7..=9));
    rig.until_next_is(7);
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
    rig.pass(Duration::from_secs(1));
    rig.player.next();
    rig.until_set_back(SetbackKind::Roam, ErrorKind::Server);
    assert_eq!(rig.song(), 1);
    assert_eq!(rig.player.snapshot().state, PlayState::Playing);

    rig.answer(picks(4..=6));
    rig.pass(Duration::from_secs(1));
    rig.player.next();
    rig.until_song(4);
    rig.until_playing();
}

#[test]
fn songs_that_come_after_the_timer_do_not_start() {
    let rig = Rig::with_songs(1..=9);
    rig.answer(picks([1]));
    rig.answer(failure(ErrorKind::Server));
    rig.player.set_timer_finishes(true);
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    rig.until_playing();
    rig.desk.allow(Duration::from_secs(60));
    rig.until("the end of the song", |core| {
        core.engine_is_silent() && core.snapshot().state == PlayState::Loading
    });
    let second = Duration::from_secs(1);
    rig.player.stop_in(second);
    rig.pass(second);
    let snapshot = rig.player.snapshot();
    assert_eq!((snapshot.state, snapshot.timer), (PlayState::Paused, None));

    rig.answer(picks(4..=6));
    rig.until_song(4);
    rig.until("the engine to have the song", Core::engine_is_paused);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
}

#[test]
fn the_service_learns_what_is_skipped_and_disliked() {
    let rig = Rig::with_songs((1..=9).chain(100..=101));
    rig.answer(picks([1, 2, 7, 100, 4, 101, 5, 6]));
    rig.player.start_roam(vec![]);
    let second = Duration::from_secs(1);
    let told = |rig: &Rig, count: usize| {
        let about = |call: &Call| matches!(call, Call::Skipped(..) | Call::Disliked(..));
        rig.backend.0.until("the feedback", |shop| {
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
    rig.pass(3 * second);
    rig.player.next();
    assert_eq!(told(&rig, 1), Call::Skipped(roamed(1), 3 * second));
    // Too soon after the last press.
    rig.player.next();
    assert!(!rig.player.dislike(reason(DislikeAbout::Song)));
    assert_eq!(rig.song(), 2);

    rig.until_playing();
    rig.pass(second);
    rig.player.next();
    assert_eq!(told(&rig, 2), Call::Skipped(roamed(2), second));
    rig.until_playing();
    rig.pass(2 * second);
    rig.backend
        .change(|shop| shop.refuse_dislike = Some(ErrorKind::Refused));
    assert!(rig.player.dislike(reason(DislikeAbout::Artist)));
    // Song 100 is by the same artist and is removed.
    assert_eq!(rig.song(), 4);
    assert_eq!(told(&rig, 4), Call::Skipped(roamed(7), 2 * second));
    let disliked = Call::Disliked(roamed(7), "a key".into());
    assert!(rig.calls().contains(&disliked));
    rig.until_set_back(SetbackKind::Dislike, ErrorKind::Refused);
    rig.pass(second);
    rig.player.next();
    assert_eq!(rig.song(), 5, "song 101 by the same artist is removed too");

    // Songs added by the user are not reported to the service.
    rig.player.play_next([SongId(9).into()], source());
    rig.answer(picks(31..=33));
    rig.until("more songs", |core| {
        !core.snapshot().queue.roam().is_waiting()
    });
    rig.pass(second);
    rig.player.next();
    told(&rig, 6);
    rig.pass(second);
    assert!(!rig.player.dislike(reason(DislikeAbout::Song)));
    rig.player.next();
    assert_eq!(rig.song(), 6);
    let skipped = |call: &Call| matches!(call, Call::Skipped(song, _) if song.song.0 == 9);
    assert!(!rig.calls().iter().any(skipped));
}

#[test]
fn roaming_goes_on_without_a_gap_while_more_songs_are_asked_for() {
    let rig = Rig::roaming();
    rig.until_next_is(2);
    assert_eq!((rig.song(), rig.roams()), (1, 1));
    rig.desk.allow(Duration::from_secs(2));
    rig.until_song(2);
    rig.until_next_is(3);

    // The response takes longer than the remaining songs.
    rig.desk.allow(Duration::from_secs(60));
    rig.until("the last song to end", |core| {
        now(&core.snapshot()) == 3 && !core.has_started() && core.engine_is_silent()
    });
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2, 3]);
    assert!(heard.iter().all(|sample| *sample != 0.0));
    assert_eq!(rig.roams(), 2);

    rig.desk.forbid();
    rig.answer(picks(4..=6));
    rig.until_song(4);
    rig.until_playing();
    // A song that played to its end is not reported as skipped.
    let skipped = |call: &Call| matches!(call, Call::Skipped(..));
    assert!(!rig.calls().iter().any(skipped));
}

#[test]
fn without_songs_to_roam_it_fails_until_told_to_go_on() {
    let rig = Rig::roaming();
    rig.until_playing();
    rig.player.clear(Section::List);
    rig.answer(failure(ErrorKind::Offline));
    rig.desk.allow(Duration::from_secs(10));
    rig.until_failed(ErrorKind::Offline);
    rig.pass(Duration::from_secs(60));
    rig.until_failed(ErrorKind::Offline);
    assert_eq!(rig.roams(), 2);
    rig.desk.forbid();

    rig.player.resume();
    assert_eq!(rig.player.snapshot().state, PlayState::Loading);
    rig.player.pause();
    rig.answer(picks(4..=6));
    rig.until_song(4);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
}

#[test]
fn a_dislike_is_taken_back_only_after_it_was_told() {
    let rig = Rig::with_songs(1..=9);
    rig.backend.change(|shop| shop.hold_dislikes = true);
    rig.answer(picks(1..=9));
    rig.player.start_roam(vec![]);
    rig.until_song(1);
    let second = Duration::from_secs(1);
    for next in [2, 3] {
        assert!(rig.player.dislike(reason(DislikeAbout::Song)));
        assert_eq!(rig.song(), next);
        rig.pass(second);
    }
    // Song 2 stays disliked and is not played again.
    assert!(rig.player.undo_dislike(SongId(1)));
    assert_eq!(rig.song(), 1);
    rig.player.next();
    assert_eq!(rig.song(), 3);
    rig.until_playing();
    rig.settle();
    let is_undone = |call: &Call| matches!(call, Call::Undone(..));
    assert!(!rig.calls().iter().any(is_undone));
    rig.backend.change(|shop| shop.hold_dislikes = false);
    let undone = Call::Undone(1, "a key".into());
    let is_told = |shop: &Shop| shop.calls.contains(&undone);
    rig.backend.0.until("the undo request", is_told);
    assert!(!rig.player.undo_dislike(SongId(1)), "already undone");

    // Not every reason can be undone.
    rig.pass(second);
    assert!(rig.player.dislike(reason(DislikeAbout::Artist)));
    assert!(rig.player.undo_dislike(SongId(3)));
    rig.until_playing();
    assert_eq!(rig.calls().iter().filter(|call| is_undone(call)).count(), 1);
}

#[test]
fn the_heartbeat_mode_does_not_touch_the_current_song() {
    let rig = Rig::with_songs(1..=9);
    let heart = |answer| rig.backend.change(|shop| shop.hearts.push_back(answer));
    rig.play(1..=3);
    rig.until_next_is(2);
    // The current song is not a liked one, so another one is used as the seed.
    assert!(rig.player.start_heartbeat([SongId(8).into()]));
    heart(picks([4, 5]));
    rig.until_next_is(4);
    assert!(rig.calls().contains(&Call::Heartbeat(8)));
    rig.player.leave_heartbeat();
    rig.until_next_is(2);

    heart(failure(ErrorKind::Server));
    assert!(rig.player.start_heartbeat([SongId(1).into()]));
    rig.until_set_back(SetbackKind::Heartbeat, ErrorKind::Server);
    rig.hear(0.5);
    assert_eq!(songs(&rig.desk.heard()), [1]);
}

#[test]
fn picking_a_song_in_heartbeat_mode_does_what_the_setting_says() {
    let rig = Rig::with_songs(1..=9);
    let heart = |answer| rig.backend.change(|shop| shop.hearts.push_back(answer));
    let mode = || rig.player.snapshot().queue.mode();
    let pick = |picking, start| {
        rig.player.set_picking(picking);
        let list = [6, 7, 8].map(|id| SongId(id).into());
        rig.player.play(list, start, source()).unwrap();
    };
    rig.play(1..=3);
    heart(picks([4, 5]));
    assert!(rig.player.start_heartbeat([SongId(1).into()]));
    rig.until_next_is(4);

    pick(Picking::CutIn, Some(1));
    assert_eq!(rig.song(), 7);
    rig.until_next_is(4);
    assert_eq!(mode(), PlayMode::Heartbeat);

    // The song is the seed although it is not a liked one.
    heart(picks([9]));
    pick(Picking::Restart, Some(1));
    assert_eq!((rig.song(), mode()), (7, PlayMode::Heartbeat));
    rig.until_next_is(9);
    assert!(rig.calls().contains(&Call::Heartbeat(7)));
    rig.player.leave_heartbeat();
    rig.until_next_is(8);

    heart(picks([9]));
    assert!(rig.player.start_heartbeat([SongId(7).into()]));
    rig.until_next_is(9);
    // Starting the whole list always replaces the queue.
    pick(Picking::CutIn, None);
    assert_ne!(mode(), PlayMode::Heartbeat);
}

#[test]
fn asking_for_another_song_ends_the_pause_for_a_program() {
    let rig = Rig::roaming();
    rig.player.set_other_sound(OtherSound::Pause);
    let second = Duration::from_secs(1);
    // There are no more songs than these. While some are requested, nothing can
    // be skipped.
    for song in 2..=3 {
        rig.pass(second);
        rig.player.next();
        rig.until_song(song);
        rig.answer(failure(ErrorKind::Offline));
        rig.settle();
    }
    rig.until_playing();
    rig.pause_for("video");
    rig.pass(second);
    rig.player.next();
    rig.check(PlayState::Loading, None);
    rig.answer(picks(4..=6));
    rig.until_song(4);
    rig.until_playing();
    rig.check(PlayState::Playing, None);
}
