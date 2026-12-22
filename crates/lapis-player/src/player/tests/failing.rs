use super::*;

const SHOWN: Duration = Duration::from_secs(1);

#[test]
fn a_song_that_fails_is_skipped_after_a_second() {
    let rig = Rig::with_songs(1..=2);
    rig.backend
        .change(|shop| shop.refuse.insert(1, refusals(ErrorKind::Denied, 1)));
    rig.play(1..=2);
    rig.until_failed(ErrorKind::Denied);
    assert_eq!(rig.song(), 1);
    rig.clock.pass(SHOWN / 2);
    assert_eq!(rig.song(), 1);
    rig.clock.pass(SHOWN / 2);
    rig.hear(0.1);
    assert_eq!(rig.song(), 2);
}

#[test]
fn failures_in_a_row_come_to_an_end() {
    let rig = Setup::default().start();
    rig.play(1..=3);
    for song in 1..=2 {
        rig.until_failed(ErrorKind::NotFound);
        assert_eq!(rig.song(), song);
        rig.clock.sleep_over(SHOWN);
        rig.until("the next song", |core| now(&core.snapshot()) == song + 1);
    }
    rig.until_failed(ErrorKind::NotFound);
    rig.clock.sleep_over(SHOWN);
    rig.until("the end", |core| !core.is_skipping());
    rig.clock.pass(10 * SHOWN);
    assert_eq!(rig.song(), 3);
    rig.until_failed(ErrorKind::NotFound);
    assert_eq!(rig.backend.0.get().media(), [1, 2, 3]);
}

#[test]
fn skipping_by_hand_does_not_skip_twice() {
    let rig = Rig::with_songs(2..=3);
    rig.play(1..=3);
    rig.until_failed(ErrorKind::NotFound);
    rig.player.next();
    rig.clock.pass(10 * SHOWN);
    rig.hear(0.1);
    assert_eq!(rig.song(), 2);
}

#[test]
fn offline_the_queue_stays_where_it_is() {
    for kind in [
        ErrorKind::Offline,
        ErrorKind::SignedOut,
        ErrorKind::Verification,
    ] {
        let rig = Rig::with_songs(1..=3);
        rig.backend
            .change(|shop| shop.refuse.insert(1, refusals(kind, 1)));
        rig.play(1..=3);
        rig.until_failed(kind);
        rig.clock.pass(100 * SHOWN);
        rig.until_failed(kind);
        assert_eq!(rig.backend.0.get().media(), [1]);

        rig.player.resume();
        rig.hear(0.1);
        assert_eq!(rig.song(), 1);
        rig.until_playing();
    }
}

#[test]
fn a_song_cut_off_by_the_network_goes_on_there() {
    let rig = Setup::default().start();
    rig.sell(1..=2, 10.0);
    rig.backend
        .change(|shop| shop.stop_at.insert(1, 2 * SECOND));
    rig.play(1..=2);
    rig.hear(0.5);
    rig.backend.change(|shop| shop.offline = true);
    // What is there plays first.
    rig.desk.allow(Duration::from_secs(60));
    rig.clock.sleep_over(Duration::from_millis(500));
    rig.until_failed(ErrorKind::Offline);
    rig.clock.pass(100 * SHOWN);
    assert_eq!(rig.song(), 1);
    let heard = rig.desk.heard().len();
    assert!(heard > RATE as usize, "{heard}");

    rig.backend.change(|shop| {
        shop.offline = false;
        shop.stop_at.clear();
    });
    let at = rig.player.position().at;
    assert!(at > Duration::from_millis(1900), "{at:?}");
    rig.desk.forbid();
    rig.player.resume();
    rig.until_playing();
    assert!(rig.player.position().at >= at);
    assert_eq!(rig.song(), 1);

    // Only what was missing is loaded, from the address there was.
    let end = 10 * SECOND + 44;
    rig.until("all of the song", Core::is_complete);
    let shop = rig.backend.0.get();
    assert_eq!(shop.given(1), end);
    let ranges = shop.audio(1);
    assert_eq!(ranges[0], 0..end);
    assert!(ranges[1..].iter().all(|range| range.start == 2 * SECOND));
    assert_eq!(shop.media().iter().filter(|song| **song == 1).count(), 1);
}

#[test]
fn a_failed_song_ahead_fails_only_when_its_turn_comes() {
    let rig = Rig::with_songs([1, 3]);
    rig.play(1..=3);
    rig.hear(0.5);
    rig.backend
        .0
        .until("the next song", |shop| shop.media() == [1, 2]);
    rig.until("it failed", |core| core.is_next_broken());
    rig.until_playing();
    rig.clock.pass(10 * SHOWN);
    assert_eq!(
        (rig.song(), rig.player.snapshot().state),
        (1, PlayState::Playing)
    );
    rig.desk.allow(Duration::from_secs(5));
    rig.until_failed(ErrorKind::NotFound);
    assert_eq!(rig.song(), 2);
    rig.clock.sleep_over(SHOWN);
    rig.until("the song after it", |core| now(&core.snapshot()) == 3);
}

#[test]
fn a_file_that_is_no_audio_is_skipped() {
    let rig = Rig::with_songs(2..=2);
    rig.backend.sell(1, Quality::ExHigh, vec![7; 100_000]);
    rig.play(1..=2);
    rig.until_failed(ErrorKind::Protocol);
    rig.clock.sleep_over(SHOWN);
    rig.hear(0.1);
    assert_eq!(rig.song(), 2);
}
