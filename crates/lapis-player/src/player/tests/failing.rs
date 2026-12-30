use lapis_model::{Membership, UserId};

use super::*;

const SHOWN: Duration = Duration::from_secs(1);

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
    rig.pass(10 * SHOWN);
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
    rig.pass(10 * SHOWN);
    rig.hear(0.1);
    assert_eq!(rig.song(), 2);
}

/// Trying every song of the queue would make the situation worse.
#[test]
fn the_queue_stays_where_it_is_while_nobody_is_signed_in_or_verified() {
    for kind in [ErrorKind::SignedOut, ErrorKind::Verification] {
        let rig = Rig::with_songs(1..=3);
        rig.backend
            .change(|shop| shop.refuse.insert(1, refusals(kind, 1)));
        rig.play(1..=3);
        rig.until_failed(kind);
        rig.pass(100 * SHOWN);
        rig.until_failed(kind);
        rig.player.reconnected();
        rig.until_failed(kind);
        assert_eq!(rig.backend.0.get().media(), [1]);

        rig.player.resume();
        rig.until_playing();
        assert_eq!(rig.song(), 1);
    }
}

/// Plays the first two seconds of song 1, then the network is gone.
fn cut_off() -> Rig {
    let rig = Setup::default().start();
    rig.sell(1..=2, 10.0);
    rig.backend
        .change(|shop| shop.stop_at.insert(1, 2 * SECOND));
    rig.play(1..=2);
    rig.hear(0.5);
    rig.backend.change(|shop| shop.offline = true);
    // The buffered part is played first.
    rig.desk.allow(Duration::from_secs(60));
    rig.clock.sleep_over(Duration::from_millis(500));
    rig.until_failed(ErrorKind::Offline);
    rig
}

fn go_online(rig: &Rig) {
    rig.backend.change(|shop| {
        shop.offline = false;
        shop.stop_at.clear();
    });
}

#[test]
fn a_song_cut_off_by_the_network_goes_on_there() {
    let rig = cut_off();
    rig.pass(100 * SHOWN);
    assert_eq!(rig.song(), 1);
    let heard = rig.desk.heard().len();
    assert!(heard > RATE as usize, "{heard}");

    go_online(&rig);
    let at = rig.player.position().at;
    assert!(at > Duration::from_millis(1900), "{at:?}");
    rig.desk.forbid();
    rig.player.reconnected();
    rig.until_playing();
    assert!(rig.player.position().at >= at);
    assert_eq!(rig.song(), 1);

    // Only the missing part is loaded, using the same address.
    let end = 10 * SECOND + 44;
    rig.until("the complete song", Core::is_complete);
    let shop = rig.backend.0.get();
    assert_eq!(shop.given(1), end);
    let ranges = shop.audio(1);
    assert_eq!(ranges[0], 0..end);
    assert!(ranges[1..].iter().all(|range| range.start == 2 * SECOND));
    assert_eq!(shop.media().iter().filter(|song| **song == 1).count(), 1);
}

#[test]
fn a_song_cut_off_by_the_network_stays_silent_if_the_user_wants_that() {
    let deeds: [fn(&Player); 3] = [
        |player| player.pause(),
        |player| drop(player.clear(Section::List)),
        // The queue stays, because it was played without an account.
        |player| {
            player.set_listener(Some(Listener {
                user: UserId(1),
                membership: Membership::None,
            }));
        },
    ];
    for deed in deeds {
        let rig = cut_off();
        deed(&rig.player);
        go_online(&rig);
        rig.player.reconnected();
        rig.until_failed(ErrorKind::Offline);
        rig.desk.forbid();
        rig.player.resume();
        rig.until_playing();
        assert_eq!(rig.song(), 1);
    }
}

#[test]
fn a_song_cut_off_by_the_network_stays_silent_after_the_timer() {
    let rig = cut_off();
    rig.player.set_timer_finishes(true);
    rig.player.stop_in(SHOWN);
    rig.pass(SHOWN);
    assert_eq!(rig.player.snapshot().timer, None);
    let tries = rig.calls().len();
    go_online(&rig);
    rig.player.reconnected();
    rig.settle();
    rig.until_failed(ErrorKind::Offline);
    assert_eq!(rig.calls().len(), tries);
}

#[test]
fn a_song_cut_off_long_ago_stays_silent() {
    const MINUTE: Duration = Duration::from_secs(60);
    let rig = Rig::with_songs(1..=1);
    rig.backend.change(|shop| shop.offline = true);
    let tries = || rig.backend.0.get().media().len();
    rig.play(1..=1);
    rig.until_failed(ErrorKind::Offline);
    rig.pass(9 * MINUTE);
    rig.player.reconnected();
    rig.until("another failure", |core| {
        tries() == 2 && matches!(core.snapshot().state, PlayState::Failed(_))
    });

    // A failed attempt does not extend the time.
    rig.pass(2 * MINUTE);
    go_online(&rig);
    rig.player.reconnected();
    rig.until_failed(ErrorKind::Offline);
    assert_eq!(tries(), 2);
    rig.player.resume();
    rig.until_playing();
}
