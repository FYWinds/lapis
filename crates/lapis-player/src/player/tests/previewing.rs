use lapis_model::PlayEvent;

use super::*;

const SECONDS: f64 = 30.0;

/// A rig that is playing song 1, with other songs in the catalog.
fn playing() -> Rig {
    let rig = Setup::default().start();
    rig.sell(1..=4, SECONDS);
    for song in 2..=4 {
        let file = wav(level(song), RATE, SECONDS);
        rig.backend.sell(song, Quality::Standard, file);
    }
    rig.play([1, 4]);
    rig.until_playing();
    rig.hear(0.5);
    rig
}

fn chorus(at: Option<u64>) -> PreviewStart {
    PreviewStart::Chorus(Box::pin(async move { at.map(Duration::from_secs) }))
}

#[track_caller]
fn until_state(rig: &Rig, preview: &Preview, state: PreviewState) {
    let what = format!("{state:?}, not {:?}", preview.state());
    rig.until(&what, |core| {
        if rig.desk.is_done() {
            rig.desk.allow(Duration::from_millis(10));
        }
        core.preview_state(preview.number) == Some(state.clone())
    });
}

/// Waits until the current song continues after `held`.
#[track_caller]
fn until_continued(rig: &Rig, held: Duration) {
    rig.until("the current song to continue", |core| {
        if rig.desk.is_done() {
            rig.desk.allow(Duration::from_millis(10));
        }
        core.position().at > held + Duration::from_millis(20)
    });
}

#[test]
fn a_song_is_previewed_from_its_chorus_and_nobody_is_told() {
    let rig = playing();
    let before = rig.player.snapshot();
    let reports = rig.backend.0.get().reports.len();
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    // Until both fades are over.
    rig.hear(1.0);
    let held = rig.player.position().at;
    let at = preview.position().at;
    let played = at.checked_sub(Duration::from_secs(12));
    let played = played.expect("it started at the chorus").as_secs_f64();
    assert!(played < SECONDS / 3.0, "{at:?}");
    // The time that passes now is not spent listening to song 1.
    rig.pass(Duration::from_secs(1000));
    rig.hear(1.0);
    // The last block may not have been heard before.
    let further = rig.player.position().at - held;
    assert!(further < Duration::from_millis(20), "{further:?}");
    assert!(rig.player.snapshot() == before);

    drop(preview);
    until_continued(&rig, held);
    rig.hear(1.0);
    let heard = rig.desk.heard();
    assert_eq!(songs(&heard), [1, 2]);
    assert!(heard[heard.len() - 480..].iter().all(|it| is_level(*it, 1)));
    // Only what is played is loaded.
    let loaded = rig.backend.0.get().given(2);
    let most = ((played + 5.0) * SECOND as f64) as u64;
    assert!(loaded < most, "{loaded}");

    rig.player.next();
    rig.until_playing();
    let reports = rig.backend.0.get().reports[reports..].to_vec();
    assert!(reports.iter().all(|report| report.track != track(2)));
    let PlayEvent::Ended { listened, .. } = reports[0].event else {
        panic!("{reports:?}");
    };
    assert!(listened < Duration::from_secs(1000), "{listened:?}");
    let heard = rig.heard.lock().unwrap().clone();
    assert!(heard.iter().all(|heard| heard.track == track(1)));
}

#[test]
fn a_song_that_is_let_go_of_before_it_is_ready_changes_nothing() {
    let rig = playing();
    rig.backend.change(|shop| shop.held.insert(2));
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    rig.hear(0.5);
    assert_eq!(preview.state(), PreviewState::Loading);
    drop(preview);
    rig.backend.change(|shop| shop.held.clear());
    rig.hear(0.5);
    let heard = rig.desk.heard();
    assert!(heard.iter().all(|sample| is_level(*sample, 1)));
}

#[test]
fn without_a_chorus_it_starts_a_third_into_the_song() {
    let rig = playing();
    let third = Duration::from_secs_f64(SECONDS / 3.0);
    let is_there = |preview: &Preview| {
        let at = preview.position().at;
        assert!((third..third * 2).contains(&at), "{at:?}");
    };
    // There is none, or it is not in the file.
    for start in [None, Some(500)] {
        let preview = rig.player.preview(track(2), chorus(start));
        until_state(&rig, &preview, PreviewState::Playing);
        is_there(&preview);
    }
    // The service does not answer in time.
    let never = PreviewStart::Chorus(Box::pin(std::future::pending()));
    let preview = rig.player.preview(track(3), never);
    rig.clock.sleep_over(Duration::from_millis(1500));
    until_state(&rig, &preview, PreviewState::Playing);
    is_there(&preview);
}

#[test]
fn an_preview_ends_with_an_error_or_when_the_queue_is_used() {
    let rig = playing();
    let refusals = refusals(ErrorKind::Denied, 1);
    rig.backend.change(|shop| shop.refuse.insert(2, refusals));
    let preview = rig.player.preview(track(2), chorus(None));
    rig.until("the failure", |core| {
        matches!(
            core.preview_state(preview.number),
            Some(PreviewState::Failed(error)) if error.kind == ErrorKind::Denied
        )
    });
    assert_eq!(rig.player.snapshot().state, PlayState::Playing);

    // The connection breaks while it plays.
    let half = (SECONDS / 2.0) as u64 * SECOND;
    rig.backend.change(|shop| shop.stop_at.insert(3, half));
    let preview = rig.player.preview(track(3), chorus(Some(14)));
    until_state(&rig, &preview, PreviewState::Playing);
    let held = rig.player.position().at;
    rig.backend.change(|shop| shop.offline = true);
    rig.desk.allow(Duration::from_secs(3));
    rig.until("the failure", |core| {
        // The transfer is retried a few times.
        rig.clock.pass(Duration::from_millis(500));
        matches!(
            core.preview_state(preview.number),
            Some(PreviewState::Failed(error)) if error.kind == ErrorKind::Offline
        )
    });
    until_continued(&rig, held);
    rig.backend.change(|shop| shop.offline = false);

    // A paused queue stays paused until the user resumes it.
    rig.player.pause();
    rig.until("the pause", Core::engine_is_paused);
    let preview = rig.player.preview(track(4), PreviewStart::Beginning);
    until_state(&rig, &preview, PreviewState::Playing);
    preview.set_paused(true);
    assert_eq!(preview.state(), PreviewState::Paused);
    preview.set_paused(false);
    until_state(&rig, &preview, PreviewState::Playing);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    rig.player.resume();
    assert_eq!(preview.state(), PreviewState::Replaced);
    rig.until_playing();
}

#[test]
fn a_prepared_song_is_not_requested_again() {
    let rig = playing();
    rig.player.prepare_preview(track(2));
    rig.until("the address", |_| rig.backend.0.get().media().contains(&2));
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    let media = rig.backend.0.get().media();
    assert_eq!(media.iter().filter(|song| **song == 2).count(), 1);
}

#[test]
fn a_preview_does_not_start_after_it_was_replaced() {
    let rig = playing();
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    let sound = rig.player.shared.core().preview_sound();
    rig.player.pause();
    // The task had already found the source when it was dropped, and has been
    // waiting for the lock.
    let sound = sound.expect("the preview is playing");
    rig.player.shared.update(|core| {
        core.deliver_preview(sound);
        assert!(core.preview_sound().is_none());
    });
    assert_eq!(preview.state(), PreviewState::Replaced);
}

/// Hears the end of the fades, and returns the level relative to that of a song.
fn level_of(rig: &Rig, song: u64) -> f32 {
    rig.pass(Duration::from_secs(1));
    rig.hear(1.2);
    rig.desk.heard().last().unwrap() / level(song)
}

#[track_caller]
fn check_level(level: f32, expected: f32) {
    assert!((level - expected).abs() < 0.005, "{level} != {expected}");
}

/// Sells songs 2 and 3 in the quality of previews.
fn sell_previews(rig: &Rig) {
    for song in 2..=3 {
        let file = wav(level(song), RATE, SECONDS);
        rig.backend.sell(song, Quality::Standard, file);
    }
}

#[test]
fn the_queue_pauses_and_resumes_for_another_program_behind_a_preview() {
    let rig = Rig::beside_others(OtherSound::Pause);
    sell_previews(&rig);
    rig.pause_for("video");
    let held = rig.player.position().at;
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    check_level(level_of(&rig, 2), 1.0);
    assert_eq!(rig.makes_way_for().as_deref(), Some("video"));

    rig.others(None);
    rig.settle();
    assert_eq!(rig.makes_way_for(), None);
    assert_eq!(preview.state(), PreviewState::Playing);
    check_level(level_of(&rig, 2), 1.0);
    drop(preview);
    until_continued(&rig, held);
    check_level(level_of(&rig, 1), 1.0);

    // The other way round.
    let preview = rig.player.preview(track(3), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    rig.others(Some("video"));
    rig.settle();
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    check_level(level_of(&rig, 3), 1.0);
    drop(preview);
    rig.until("the pause", Core::engine_is_paused);
    rig.desk.allow(Duration::from_secs(1));
    rig.desk.until_silent();
}

#[test]
fn a_preview_is_as_quiet_as_the_queue_unless_that_is_paused() {
    let rig = Rig::beside_others(OtherSound::Lower);
    sell_previews(&rig);
    rig.player.set_volume(0.5);
    rig.player.stop_in(Duration::from_secs(60));
    rig.others(Some("video"));
    let preview = rig.player.preview(track(2), chorus(Some(2)));
    until_state(&rig, &preview, PreviewState::Playing);
    check_level(level_of(&rig, 2), 0.5 * 0.2);
    // The timer has 15 of the 30 seconds left in which the volume decreases.
    rig.pass(Duration::from_secs(43));
    check_level(level_of(&rig, 2), 0.5 * 0.2 * 0.25);
    rig.pass(Duration::from_secs(15));
    assert_eq!(preview.state(), PreviewState::Replaced);
    assert_eq!(rig.player.snapshot().state, PlayState::Paused);
    rig.until("the pause", Core::engine_is_paused);

    // The user starts this one when nothing else plays.
    let preview = rig.player.preview(track(3), chorus(Some(2)));
    until_state(&rig, &preview, PreviewState::Playing);
    check_level(level_of(&rig, 3), 0.5);
}

#[test]
fn a_preview_has_the_volume_of_the_device() {
    let on_device = |_: &Device| {
        Some(OutputSettings {
            volume: 0.5,
            equalizer: Equalizer::default(),
        })
    };
    let rig = Setup {
        on_device: Some(Box::new(on_device)),
        ..Setup::default()
    }
    .start();
    sell_previews(&rig);
    let preview = rig.player.preview(track(2), chorus(Some(12)));
    until_state(&rig, &preview, PreviewState::Playing);
    check_level(level_of(&rig, 2), 0.5);
}
