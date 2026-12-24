use super::*;
use crate::testing::Shop;

const RETRY: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_secs(2);

#[test]
fn seeking_loads_from_there_and_nothing_twice() {
    let rig = Setup::default().start();
    rig.sell([1], 20.0);
    rig.player.set_mode(PlayMode::Sequence);
    let there = 3 * SECOND;
    rig.backend.change(|shop| shop.stop_at.insert(1, there));
    rig.play([1]);
    rig.hear(0.5);
    rig.backend
        .0
        .until("the transfer to stop", |shop| shop.given(1) == there);
    let buffered = rig.player.position().buffered;
    assert!(buffered.end.abs_diff(Duration::from_secs(3)) < Duration::from_millis(10));

    // Seeking within the buffered part needs no request.
    rig.player.seek(Duration::from_secs(1));
    rig.hear(0.5);
    assert_eq!(rig.backend.0.get().audio(1).len(), 1);

    // Seeking further ahead starts another transfer. When it reaches the end, the
    // skipped part is loaded.
    let far = Duration::from_secs(15);
    rig.player.seek(far);
    // Some audio from before the seek may still be played.
    rig.until("playback at the new position", |core| {
        if rig.desk.is_done() {
            rig.desk.allow(Duration::from_millis(10));
        }
        core.position().at > far
    });
    let from = rig.player.position().at;
    rig.hear(0.4);
    let moved = rig.player.position().at - from;
    assert!(moved.abs_diff(Duration::from_millis(400)) < Duration::from_millis(50));
    rig.backend.change(|shop| shop.stop_at.clear());
    rig.until("the complete file", |core| core.is_complete());
    let shop = rig.backend.0.get();
    let end = 20 * SECOND + 44;
    let from = shop.audio(1)[1].start;
    assert!(from.abs_diff(15 * SECOND) < SECOND / 10, "{from}");
    assert_eq!(shop.audio(1), [0..end, from..end, there..from]);
    assert_eq!(shop.given(1), end);
}

#[test]
fn a_transfer_that_breaks_again_and_again_is_given_up() {
    let rig = Rig::with_songs([1, 2]);
    let breaks = [SECOND / 4].repeat(10);
    rig.backend
        .change(|shop| shop.break_at.insert(1, breaks.into()));
    rig.play([1, 2]);
    for _ in 0..3 {
        rig.until("the engine to run out of data", Core::is_starving);
        rig.clock.sleep_over(RETRY);
    }
    rig.desk.allow(Duration::from_secs(10));
    rig.until_failed(ErrorKind::Server);
    assert_eq!(rig.song(), 1);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    assert_eq!(rig.backend.0.get().audio(1).len(), 4);
}

#[test]
fn a_new_address_for_another_file_is_of_no_use() {
    let rig = Rig::with_songs([1, 2]);
    let half = SECOND / 2;
    rig.backend
        .change(|shop| shop.break_at.insert(1, [half].into()));
    rig.play([1, 2]);
    rig.backend
        .0
        .until("the transfer to fail", |shop| shop.given(1) == half);
    rig.backend.change(|shop| {
        shop.expired = 1;
        shop.replaced.insert(1);
    });
    rig.until("the engine to run out of data", Core::is_starving);
    rig.clock.sleep_over(RETRY);
    // The part loaded before is played.
    rig.desk.allow(Duration::from_secs(10));
    rig.until_failed(ErrorKind::Expired);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    assert_eq!(rig.backend.0.get().given(1), half);
}

#[test]
fn there_can_be_three_new_addresses_in_three_minutes() {
    for wait in [false, true] {
        let rig = Setup::default().start();
        rig.sell([1, 2], 6.0);
        let parts: Vec<u64> = (1..=4).map(|part| part * SECOND).collect();
        rig.backend
            .change(|shop| shop.break_at.insert(1, parts.clone().into()));
        rig.play([1, 2]);
        rig.desk.allow(Duration::from_secs(5));
        for (number, part) in parts.into_iter().enumerate() {
            rig.backend
                .0
                .until("the transfer to fail", |shop| shop.given(1) == part);
            rig.until("the engine to run out of data", Core::is_starving);
            rig.backend.change(|shop| shop.expired = number as u64 + 1);
            rig.clock.until_asleep(RETRY);
            let long = wait && number == 3;
            rig.pass(Duration::from_secs(if long { 181 } else { 1 }));
        }
        if wait {
            rig.backend
                .0
                .until("the rest", |shop| shop.given(1) == 6 * SECOND + 44);
        } else {
            rig.until_failed(ErrorKind::Expired);
        }
        let media = rig.backend.0.get().media();
        let asked = media.iter().filter(|song| **song == 1).count();
        assert_eq!(asked, if wait { 5 } else { 4 });
    }
}

#[test]
fn the_next_song_does_not_take_the_network_from_the_current_one() {
    const RATE: u32 = 8000;
    let second = u64::from(RATE) * 8;
    let rig = Setup::default().start();
    for song in 1..=2 {
        let file = wav(level(song), RATE, 60.0);
        rig.backend.sell(song, Quality::ExHigh, file);
    }
    let stop_at = |seconds| move |shop: &mut Shop| shop.stop_at.insert(1, seconds * second);
    rig.backend.change(stop_at(8));
    rig.play(1..=2);
    let look = || {
        rig.until_playing();
        rig.clock.sleep_over(TICK);
        rig.clock.until_asleep(TICK);
    };
    rig.hear(4.0);
    look();
    assert_eq!(rig.backend.0.get().media(), [1]);
    rig.backend.change(stop_at(40));
    rig.backend
        .0
        .until("more data", |shop| shop.given(1) == 40 * second);
    look();
    rig.until_next_is(2);
    // Only the beginning is preloaded for now.
    let shop = rig.backend.0.get();
    assert!(shop.audio(2).iter().all(|range| range.end < 30 * second));
}
