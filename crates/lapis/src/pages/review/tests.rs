use gpui::{Keystroke, TestAppContext, VisualTestContext};
use lapis_model::{Catalog as _, Origin};
use lapis_player::queue::{Candidate, Source};

use super::*;
use crate::made_up::{self, World};

/// Playlists of the made-up account.
const LIKED: PlaylistId = PlaylistId(1);
const REVIEWED: PlaylistId = PlaylistId(2);
const TARGET: PlaylistId = PlaylistId(3);

type Page = Entity<ReviewPage>;

fn open(cx: &mut TestAppContext) -> (Page, &mut VisualTestContext) {
    open_page(REVIEWED, cx)
}

/// Opens the page as if it was on screen, and waits for its first view.
fn open_page(id: PlaylistId, cx: &mut TestAppContext) -> (Page, &mut VisualTestContext) {
    let (page, cx) = cx.add_window_view(|_, cx| ReviewPage::new(id, cx));
    page.update(cx, |page, cx| page.set_here(true, cx));
    until(&page, cx, "the first view", |page| page.has_begun);
    (page, cx)
}

#[track_caller]
fn until(page: &Page, cx: &mut VisualTestContext, what: &str, is: impl Fn(&ReviewPage) -> bool) {
    made_up::until(cx, what, |cx| is(page.read(cx)));
}

/// Waits until the current song is heard.
#[track_caller]
fn until_heard(page: &Page, cx: &mut VisualTestContext, what: &str) {
    // The details of songs are requested after a short delay.
    let step = Duration::from_millis(100);
    made_up::until_in_time(cx, what, step, |cx| page.read(cx).is_playing());
}

fn songs_of(world: &World, id: PlaylistId) -> Vec<SongId> {
    let playlist = futures_lite::future::block_on(world.backend.playlist(id));
    let entries = playlist.expect("the playlist exists").entries;
    entries.iter().map(|entry| entry.song).collect()
}

fn key(name: &'static str) -> Keystroke {
    Keystroke::parse(name).expect("valid keystroke")
}

/// Presses a key, or repeats it if it is held down already.
fn press(page: &Page, name: &'static str, cx: &mut VisualTestContext) {
    let is_ours = page.update_in(cx, |page, window, cx| page.key(&key(name), window, cx));
    assert!(is_ours);
    cx.run_until_parked();
}

fn release(name: &'static str, cx: &mut VisualTestContext) {
    cx.simulate_event(KeyUpEvent {
        keystroke: key(name),
    });
}

#[gpui::test]
fn a_review_goes_on_where_it_was_left(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, REVIEWED);
    let (page, cx) = open(cx);
    page.update(cx, |page, cx| {
        assert_eq!(page.current, Some(songs[0]));
        page.decide(Verdict::Keep, cx);
        page.decide(Verdict::Remove, cx);
        page.decide(Verdict::Add(TARGET), cx);
        page.go_on(cx);
        assert_eq!(page.current, Some(songs[4]));
        // Changes the verdict about the third song.
        page.go_back(cx);
        page.go_back(cx);
        assert_eq!(page.current, Some(songs[2]));
        page.decide(Verdict::Remove, cx);
        assert_eq!(page.current, Some(songs[3]));
    });
    let review = page.read_with(cx, |page, _| page.review.downgrade());
    cx.update(|window, _| window.remove_window());
    drop(page);
    // Requests that are still running can keep it for a moment. After that, it is
    // read from the disk again.
    made_up::until(cx, "the end of the review", |_| review.upgrade().is_none());

    let (page, cx) = open(cx);
    page.read_with(cx, |page, cx| {
        assert_eq!(page.current, Some(songs[3]));
        let review = page.review.read(cx);
        assert_eq!(review.left(), songs.len() - 3);
        let decided = [(songs[1], Verdict::Remove), (songs[2], Verdict::Remove)];
        assert_eq!(review.changes(), decided);
    });
    assert_eq!(songs_of(&world, REVIEWED), songs, "nothing is applied yet");
}

#[gpui::test]
fn a_key_that_is_held_down_decides_about_one_song(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, REVIEWED);
    let (page, cx) = open(cx);
    let current = |cx: &VisualTestContext| page.read_with(cx, |page, _| page.current);
    press(&page, "right", cx);
    press(&page, "right", cx);
    assert_eq!(current(cx), Some(songs[1]));
    // The release of the first key does not concern the second one.
    press(&page, "delete", cx);
    release("right", cx);
    press(&page, "delete", cx);
    assert_eq!(current(cx), Some(songs[2]));
    release("delete", cx);
    press(&page, "delete", cx);
    assert_eq!(current(cx), Some(songs[3]));
}

#[gpui::test]
fn the_last_song_can_be_decided_again_and_its_key_does_nothing_else(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, REVIEWED);
    let (page, cx) = open(cx);
    let (last, others) = songs.split_last().expect("there are songs");
    page.update(cx, |page, cx| {
        let review = page.review.clone();
        review.update(cx, |review, cx| review.set(others, Verdict::Keep, cx));
        page.show(*last, cx);
    });
    press(&page, "right", cx);
    let shown = |cx: &VisualTestContext| page.read_with(cx, |page, _| (page.view, page.current));
    assert_eq!(shown(cx).0, View::Changes);
    // The app would seek in the queue otherwise.
    press(&page, "right", cx);
    page.update(cx, ReviewPage::go_back);
    assert_eq!(shown(cx), (View::Songs, Some(*last)));
}

fn state(cx: &VisualTestContext) -> (Option<Track>, PlayState) {
    cx.read(|cx| {
        let snapshot = services(cx).engine.player().snapshot();
        let track = snapshot.queue.current().map(|entry| entry.track);
        (track, snapshot.state)
    })
}

fn until_queue_plays(cx: &mut VisualTestContext) {
    made_up::until(cx, "the queue to play", |cx| {
        let player = services(cx).engine.player();
        let is_playing = services(cx).playback.read(cx).is_playing();
        is_playing && player.snapshot().state == PlayState::Playing
    });
}

/// Opens the page while something else plays.
fn open_beside<'a>(world: &World, cx: &'a mut TestAppContext) -> (Page, &'a mut VisualTestContext) {
    let queued = songs_of(world, TARGET);
    let source = Source {
        origin: Origin::Playlist(TARGET),
        name: "some".into(),
        scene: lapis_model::Scene::Elsewhere,
    };
    let queued = queued.iter().map(|song| Candidate::from(*song));
    cx.read(|cx| {
        let player = services(cx).engine.player();
        let played = player.play(queued.collect::<Vec<_>>(), None, source);
        played.expect("the songs are playable");
    });
    made_up::until(cx, "the queue to play", |cx| {
        services(cx).playback.read(cx).is_playing()
    });
    let (page, cx) = open(cx);
    // The first song cannot be played.
    page.update(cx, |page, cx| page.decide(Verdict::Keep, cx));
    until_heard(&page, cx, "the first song");
    (page, cx)
}

#[gpui::test]
fn what_was_playing_continues_after_the_review(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let (page, cx) = open_beside(&world, cx);
    let (track, now) = state(cx);
    assert_eq!(now, PlayState::Paused);
    page.update(cx, |page, cx| page.decide(Verdict::Keep, cx));
    until_heard(&page, cx, "the second song");
    page.update(cx, |page, cx| page.set_here(false, cx));
    until_queue_plays(cx);
    assert_eq!(state(cx).0, track);
}

#[gpui::test]
fn what_the_user_has_paused_stays_paused_after_the_review(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let (page, cx) = open_beside(&world, cx);
    // As if the song had ended.
    page.update(cx, |page, _| page.sound = None);
    cx.read(|cx| services(cx).engine.player().resume());
    until_queue_plays(cx);
    cx.read(|cx| services(cx).engine.player().pause());
    page.update(cx, |page, cx| page.set_here(false, cx));
    assert_eq!(state(cx).1, PlayState::Paused);
}

#[gpui::test]
fn the_reviewed_playlist_stays_a_target_for_the_others(cx: &mut TestAppContext) {
    let _world = made_up::start(cx);
    let (page, cx) = open(cx);
    let arrangement = cx.read(|cx| services(cx).arrangement.clone());
    let targets = |cx: &VisualTestContext| {
        arrangement.read_with(cx, |arrangement, _| arrangement.layout().targets.clone())
    };
    let (first, second) = page.read_with(cx, |page, cx| {
        let shown = page.targets(cx);
        (shown[0].id, shown[1].id)
    });
    made_up::until(cx, "the layout", |cx| arrangement.read(cx).has_read());
    // While all playlists are still offered, and with a choice of the user.
    page.update(cx, |page, cx| page.switch_target(first, cx));
    let chosen = targets(cx).expect("the user has chosen");
    assert!(chosen.contains(&REVIEWED) && !chosen.contains(&first));
    page.update(cx, |page, cx| page.switch_target(second, cx));
    let chosen = targets(cx).expect("the user has chosen");
    assert!(chosen.contains(&REVIEWED) && !chosen.contains(&second));
}

#[gpui::test]
fn the_rows_are_those_of_the_changes(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, LIKED);
    let (page, cx) = open_page(LIKED, cx);
    let library = cx.read(|cx| services(cx).library.clone());
    made_up::until(cx, "the hearts", |cx| library.read(cx).is_liked(songs[2]));
    page.update(cx, |page, cx| {
        let review = page.review.clone();
        review.update(cx, |review, cx| {
            review.set(&songs[..3], Verdict::Remove, cx);
        });
        page.list_changes(cx);
    });
    let rows = |cx: &VisualTestContext| {
        page.read_with(cx, |page, cx| {
            let list = page.listing.songs().map(|songs| songs.read(cx).ids());
            (list.unwrap_or_default(), page.listed.len())
        })
    };
    assert_eq!(rows(cx), (songs[..3].to_vec(), 3));
    library.update(cx, |library, cx| library.set_liked(songs[1], false, cx));
    cx.run_until_parked();
    // The rows fade out first.
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(rows(cx), (vec![songs[0], songs[2]], 2));
}

#[test]
fn the_time_of_an_excerpt_is_that_of_the_file() {
    let position = lapis_player::Position {
        at: Duration::from_secs(10),
        length: Some(Duration::from_secs(30)),
        buffered: Duration::ZERO..Duration::ZERO,
    };
    let song = Duration::from_secs(200);
    let progress = card::progress(Some(position), Some(song), true);
    assert_eq!(progress.length, Duration::from_secs(30));
    assert_eq!(card::progress(None, Some(song), false).length, song);
}
