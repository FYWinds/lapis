use super::*;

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
        .until("the transfer stops", |shop| shop.given(1) == there);
    let buffered = rig.player.position().buffered;
    assert!(buffered.end.abs_diff(Duration::from_secs(3)) < Duration::from_millis(10));

    // Within what is there, no question is needed.
    rig.player.seek(Duration::from_secs(1));
    rig.hear(0.5);
    assert_eq!(rig.backend.0.get().audio(1).len(), 1);

    // From further on there is another transfer. Once that is at the end, the
    // part that was left out follows.
    let far = Duration::from_secs(15);
    rig.player.seek(far);
    rig.until("the engine goes there", |core| core.position().at >= far);
    rig.hear(0.5);
    let at = rig.player.position().at;
    assert!(at.abs_diff(Duration::from_millis(15_500)) < Duration::from_millis(50));
    rig.backend.change(|shop| shop.stop_at.clear());
    rig.until("all of the file", |core| core.is_complete());
    let shop = rig.backend.0.get();
    let end = 20 * SECOND + 44;
    let from = shop.audio(1)[1].start;
    assert!(from.abs_diff(15 * SECOND) < SECOND / 10, "{from}");
    assert_eq!(shop.audio(1), [0..end, from..end, there..from]);
    assert_eq!(shop.given(1), end);
}

#[test]
fn a_broken_transfer_goes_on_where_it_broke() {
    let rig = Rig::with_songs([1]);
    rig.player.set_mode(PlayMode::Sequence);
    let breaks = [SECOND / 2, SECOND];
    rig.backend
        .change(|shop| shop.break_at.insert(1, breaks.into()));
    rig.play([1]);
    rig.clock.sleep_over(RETRY);
    rig.clock.sleep_over(RETRY);
    rig.desk.allow(Duration::from_secs(10));
    rig.until_state(PlayState::Paused);
    assert!(rig.desk.heard().len().abs_diff(2 * RATE as usize) <= 2);
    let end = 2 * SECOND + 44;
    let ranges = [0..end, breaks[0]..end, breaks[1]..end];
    assert_eq!(rig.backend.0.get().audio(1), ranges);
}

#[test]
fn a_transfer_that_breaks_again_and_again_is_given_up() {
    let rig = Rig::with_songs([1, 2]);
    let breaks = [SECOND / 4].repeat(10);
    rig.backend
        .change(|shop| shop.break_at.insert(1, breaks.into()));
    rig.play([1, 2]);
    for _ in 0..3 {
        rig.until("something is needed", Core::is_starving);
        rig.clock.sleep_over(RETRY);
    }
    rig.desk.allow(Duration::from_secs(10));
    rig.until_failed(ErrorKind::Server);
    assert_eq!(rig.song(), 1);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    assert_eq!(rig.backend.0.get().audio(1).len(), 4);
}

#[test]
fn an_expired_address_is_replaced() {
    let rig = Rig::with_songs([1]);
    rig.backend.change(|shop| shop.expired = 1);
    rig.play([1]);
    rig.hear(1.0);
    let end = 2 * SECOND + 44;
    let audio = Call::Audio {
        song: 1,
        range: 0..end,
        purpose: Purpose::Play,
    };
    let expected = [
        Call::Media(1, Quality::ExHigh, Scene::Liked),
        audio.clone(),
        Call::Media(1, Quality::ExHigh, Scene::Elsewhere),
        audio,
    ];
    assert_eq!(rig.calls(), expected);
}

#[test]
fn an_address_that_expires_in_the_middle_keeps_what_is_there() {
    let rig = Rig::with_songs([1]);
    rig.backend.change(|shop| {
        shop.break_at.insert(1, [SECOND].into());
        shop.expired = 0;
    });
    rig.play([1]);
    rig.backend
        .0
        .until("it breaks", |shop| shop.given(1) == SECOND);
    rig.backend.change(|shop| shop.expired = 1);
    rig.clock.sleep_over(RETRY);
    rig.hear(1.9);
    let end = 2 * SECOND + 44;
    let shop = rig.backend.0.get();
    assert_eq!(shop.audio(1), [0..end, SECOND..end, SECOND..end]);
    assert_eq!(shop.given(1), end);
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
        .until("it breaks", |shop| shop.given(1) == half);
    rig.backend.change(|shop| {
        shop.expired = 1;
        shop.replaced.insert(1);
    });
    rig.until("something is needed", Core::is_starving);
    rig.clock.sleep_over(RETRY);
    // What was there before is heard.
    rig.desk.allow(Duration::from_secs(10));
    rig.until_failed(ErrorKind::Expired);
    assert_eq!(songs(&rig.desk.heard()), [1]);
    assert_eq!(rig.backend.0.get().given(1), half);
}

#[test]
fn addresses_that_keep_expiring_are_given_up() {
    let rig = Rig::with_songs([1, 2]);
    rig.backend.change(|shop| shop.expired = u64::MAX);
    rig.play([1, 2]);
    rig.until_failed(ErrorKind::Expired);
    assert_eq!(rig.backend.0.get().media(), [1; 4]);
}

#[test]
fn a_new_address_that_does_not_come_is_not_waited_for() {
    let rig = Rig::with_songs([1, 2]);
    rig.backend.change(|shop| {
        shop.expired = 1;
        shop.held.insert(1);
    });
    rig.play([1, 2]);
    // The first answer comes, the second does not.
    rig.backend
        .0
        .until("a question", |shop| shop.media() == [1]);
    rig.backend.change(|shop| shop.answer_once.push(1));
    rig.until("something is needed", Core::is_starving);
    rig.clock.sleep_over(Duration::from_secs(3));
    rig.until_failed(ErrorKind::Expired);
}

#[test]
fn a_song_that_was_loaded_ahead_is_not_asked_for_again() {
    let rig = Rig::with_songs(1..=3);
    rig.play(1..=3);
    rig.until_next_is(2);
    rig.hear(0.1);
    rig.backend
        .0
        .until("all of it", |shop| shop.given(2) == 2 * SECOND + 44);
    rig.player.next();
    rig.until_open();
    rig.hear(0.5);
    let calls = rig.calls().into_iter();
    let about_two =
        calls.filter(|call| matches!(call, Call::Media(2, ..) | Call::Audio { song: 2, .. }));
    assert_eq!(about_two.count(), 2);
    assert_eq!(songs(&rig.desk.heard()), [1, 2]);
}

#[test]
fn the_latest_answers_are_used_again_while_they_are_good() {
    let rig = Rig::with_songs(1..=2);
    rig.play(1..=2);
    rig.until_next_is(2);
    rig.player.next();
    rig.until_next_is(1);
    rig.player.previous();
    rig.until_next_is(2);
    assert_eq!(rig.backend.0.get().media(), [1, 2]);
    // Twenty minutes later the addresses are old.
    rig.clock.pass(Duration::from_secs(1200));
    rig.player.clear(Section::List);
    rig.play([2]);
    rig.backend
        .0
        .until("a new question", |shop| shop.media() == [1, 2, 2]);
}

#[test]
fn the_next_song_waits_until_the_current_one_is_well_under_way() {
    const RATE: u32 = 8000;
    let second = u64::from(RATE) * 8;
    let rig = Setup::default().start();
    for song in 1..=2 {
        rig.backend
            .sell(song, Quality::ExHigh, wav(level(song), RATE, 60.0));
    }
    rig.backend
        .change(|shop| shop.stop_at.insert(1, 8 * second));
    rig.play(1..=2);
    let look = || {
        rig.until_playing();
        rig.clock.sleep_over(TICK);
        // The next one is only waited for once this one is over.
        rig.clock.until_asleep(TICK);
    };
    rig.hear(1.0);
    look();
    // Far enough, but there is not enough of the current song.
    rig.hear(3.0);
    look();
    assert_eq!(rig.backend.0.get().media(), [1]);
    let moved = |shop: &mut crate::testing::Shop| shop.stop_at.insert(1, 40 * second);
    rig.backend.change(moved);
    rig.backend
        .0
        .until("more of it", |shop| shop.given(1) == 40 * second);
    look();
    rig.until_next_is(2);
    // Only the beginning for now.
    let ahead = |shop: &crate::testing::Shop, seconds: u64| {
        let end = shop.audio(2).last().map_or(0, |range| range.end);
        end.abs_diff(seconds * second) < second / 10
    };
    rig.backend.0.until("ten seconds", |shop| ahead(shop, 10));
    rig.hear(17.0);
    look();
    rig.backend
        .0
        .until("twenty seconds", |shop| ahead(shop, 20));
    let purposes = rig.calls().into_iter().filter_map(|call| match call {
        Call::Audio {
            song: 2, purpose, ..
        } => Some(purpose),
        _ => None,
    });
    assert!(
        purposes
            .into_iter()
            .all(|purpose| purpose == Purpose::Preload)
    );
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
                .until("it breaks", |shop| shop.given(1) == part);
            rig.until("something is needed", Core::is_starving);
            rig.backend.change(|shop| shop.expired = number as u64 + 1);
            rig.clock.until_asleep(RETRY);
            let long = wait && number == 3;
            rig.clock
                .pass(Duration::from_secs(if long { 181 } else { 1 }));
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
