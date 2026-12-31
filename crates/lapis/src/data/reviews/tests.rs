use std::rc::Rc;
use std::time::Duration;

use futures_lite::future::block_on;
use gpui::{Subscription, TestAppContext};
use lapis_fixtures::Scene;
use lapis_model::{Catalog as _, Library as _};

use super::*;
use crate::data::library::PAUSE;
use crate::made_up::{self, World};

/// Playlists of the made-up account.
const LIKED: PlaylistId = PlaylistId(1);
const REVIEWED: PlaylistId = PlaylistId(2);
const TARGET: PlaylistId = PlaylistId(3);

type Act = Rc<dyn Fn(&mut Review, &mut Context<Review>)>;

fn open(id: PlaylistId, cx: &mut TestAppContext) -> Entity<Review> {
    let review = cx.update(|cx| review(id, cx));
    until(&review, "the playlist", cx, |review, cx| {
        let is_ready = *review.asked.read(cx).load().phase() == Phase::Ready;
        let library = services(cx).library.read(cx);
        let knows_hearts = library.liked().next().is_some();
        is_ready && knows_hearts && review.playlist().is_some()
    });
    review
}

#[track_caller]
fn until(
    review: &Entity<Review>,
    what: &str,
    cx: &mut TestAppContext,
    is: impl Fn(&Review, &App) -> bool,
) {
    made_up::until(cx, what, |cx| is(review.read(cx), cx));
}

fn songs_of(world: &World, id: PlaylistId) -> Vec<SongId> {
    let playlist = block_on(world.backend.playlist(id));
    let entries = playlist.expect("the playlist exists").entries;
    entries.iter().map(|entry| entry.song).collect()
}

fn hearts(world: &World) -> HashSet<SongId> {
    let songs = block_on(world.backend.liked_songs());
    songs.expect("the songs are known").into_iter().collect()
}

fn set(review: &Entity<Review>, songs: &[SongId], verdict: Verdict, cx: &mut TestAppContext) {
    review.update(cx, |review, cx| review.set(songs, verdict, cx));
}

fn changes(review: &Entity<Review>, cx: &TestAppContext) -> Vec<(SongId, Verdict)> {
    review.read_with(cx, |review, _| review.changes())
}

fn apply(review: &Entity<Review>, cx: &mut TestAppContext) {
    review.update(cx, Review::apply);
    made_up::until_in_time(cx, "the last answer", PAUSE, |cx| {
        review.read(cx).applying.is_none()
    });
}

/// Does something right after the first change was applied, before the next request.
fn after_the_first(review: &Entity<Review>, act: Act, cx: &mut TestAppContext) -> Subscription {
    let is_done = Rc::new(std::cell::Cell::new(false));
    cx.update(|cx| {
        cx.observe(review, move |review, cx| {
            if review.read(cx).applied == 1 && !is_done.replace(true) {
                review.update(cx, |review, cx| act(review, cx));
            }
        })
    })
}

#[gpui::test]
fn nothing_is_sent_after_a_stop(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    // At once, before anything has been changed.
    let songs = songs_of(&world, REVIEWED);
    let review = open(REVIEWED, cx);
    set(&review, &songs[..3], Verdict::Remove, cx);
    review.update(cx, |review, cx| {
        review.apply(cx);
        review.stop(cx);
    });
    until(&review, "the stop", cx, |review, _| {
        review.applying.is_none()
    });
    assert_eq!(songs_of(&world, REVIEWED), songs);
    assert_eq!(changes(&review, cx).len(), 3);

    // After the first of several requests.
    let songs = songs_of(&world, LIKED);
    let before = hearts(&world);
    let review = open(LIKED, cx);
    set(&review, &songs[..4], Verdict::Remove, cx);
    let _stops = after_the_first(&review, Rc::new(Review::stop), cx);
    apply(&review, cx);
    assert_eq!(hearts(&world).len(), before.len() - 1);
    assert_eq!(changes(&review, cx).len(), 3);
}

#[gpui::test]
fn a_change_that_is_undone_in_the_meantime_is_not_made(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, LIKED);
    let review = open(LIKED, cx);
    set(&review, &songs[..4], Verdict::Remove, cx);
    let (undone, again) = (songs[0], songs[1]);
    let act: Act = Rc::new(move |review, cx| {
        review.decide(&[undone, again], Verdict::Keep, cx);
        // Deciding the same once more is not a confirmation.
        review.decide(&[again], Verdict::Remove, cx);
    });
    let _undoes = after_the_first(&review, act, cx);
    apply(&review, cx);
    let hearts = hearts(&world);
    let is_liked = [0, 1, 2, 3].map(|at| hearts.contains(&songs[at]));
    assert_eq!(is_liked, [true, true, false, false]);
    assert_eq!(changes(&review, cx), [(again, Verdict::Remove)]);
}

#[gpui::test]
fn all_pages_share_a_review_and_changes_are_applied_without_one(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, LIKED);
    let review = open(LIKED, cx);
    let other = cx.update(|cx| self::review(LIKED, cx));
    assert_eq!(review.entity_id(), other.entity_id());
    drop(other);

    let reviews = cx.read(|cx| services(cx).reviews.clone());
    let texts = [
        (Scene::Usual, crate::text::review::applied(5)),
        (Scene::Denied, crate::text::review::failed(2)),
    ];
    let mut review = Some(review);
    for (at, (scene, said)) in texts.into_iter().enumerate() {
        let review = review.take().unwrap_or_else(|| open(LIKED, cx));
        let decided = if at == 0 { &songs[..5] } else { &songs[5..7] };
        set(&review, decided, Verdict::Remove, cx);
        world.backend.set_scene(scene);
        review.update(cx, Review::apply);
        // The page is closed, and nothing else refers to the review.
        drop(review);
        let count = |cx: &App| {
            let toasts = lapis_ui::toast_titles(cx).into_iter();
            toasts.filter(|toast| **toast == *said).count()
        };
        made_up::until_in_time(cx, "the result", PAUSE, |cx| count(cx) > 0);
        assert_eq!(cx.read(count), 1);
    }
    world.backend.set_scene(Scene::Usual);
    let hearts = hearts(&world);
    assert!(songs[..5].iter().all(|song| !hearts.contains(song)));
    // The failures are still there when the page is opened again.
    assert!(reviews.read_with(cx, |reviews, _| reviews.kept.contains_key(&LIKED)));
    let review = cx.update(|cx| self::review(LIKED, cx));
    assert_eq!(review.read_with(cx, |review, _| review.failures()), 2);
}

#[gpui::test]
fn a_song_is_still_added_after_it_was_removed_elsewhere(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let target = songs_of(&world, TARGET);
    // From a playlist, and from the liked songs with the heart.
    for id in [REVIEWED, LIKED] {
        let songs = songs_of(&world, id);
        let new = |song: &&SongId| !target.contains(song);
        let added = *songs.iter().find(new).expect("the playlists differ");
        let review = open(id, cx);
        set(&review, &[added], Verdict::Add(TARGET), cx);
        if id == LIKED {
            let library = cx.read(|cx| services(cx).library.clone());
            library.update(cx, |library, cx| library.set_liked(added, false, cx));
            made_up::until(cx, "the answer", |cx| !library.read(cx).is_telling(added));
        } else {
            block_on(world.backend.remove_from_playlist(id, vec![added])).expect("it is removed");
        }
        // Like opening the page again.
        let asked = review.read_with(cx, |review, _| review.asked.clone());
        asked.update(cx, |asked, cx| asked.again(cx));
        until(&review, "the new list", cx, |review, _| {
            review.entries.iter().all(|entry| entry.song != added)
        });
        assert_eq!(changes(&review, cx), [(added, Verdict::Add(TARGET))]);
        apply(&review, cx);
        assert_eq!(changes(&review, cx), []);
        assert!(songs_of(&world, TARGET).contains(&added));
    }
}

#[gpui::test]
fn failed_changes_can_be_retried(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let (songs, before) = (songs_of(&world, REVIEWED), songs_of(&world, TARGET));
    let review = open(REVIEWED, cx);
    set(&review, &songs[..2], Verdict::Remove, cx);
    set(&review, &songs[2..5], Verdict::Add(TARGET), cx);
    let all = changes(&review, cx);
    world.backend.set_scene(Scene::Offline);
    apply(&review, cx);
    assert_eq!(changes(&review, cx), all);
    assert!(review.read_with(cx, |review, _| review.failures() > 0));

    world.backend.set_scene(Scene::Usual);
    apply(&review, cx);
    assert_eq!(changes(&review, cx), []);
    assert_eq!(songs_of(&world, REVIEWED), songs[2..]);
    let new = songs[2..5].iter().filter(|song| !before.contains(song));
    let filled: Vec<_> = new.chain(&before).copied().collect();
    assert_eq!(songs_of(&world, TARGET), filled);
}

#[gpui::test]
fn changes_whose_answers_are_lost_are_not_made_twice(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let (songs, before) = (songs_of(&world, REVIEWED), songs_of(&world, TARGET));
    let new = songs.iter().filter(|song| !before.contains(song));
    let new: Vec<_> = new.copied().collect();
    let review = open(REVIEWED, cx);
    set(&review, &new[..1], Verdict::Remove, cx);
    set(&review, &new[1..3], Verdict::Add(TARGET), cx);
    world.backend.set_scene(Scene::LostAnswers);
    apply(&review, cx);
    assert_eq!(changes(&review, cx), []);
    assert_eq!(review.read_with(cx, |review, _| review.failures()), 0);
    assert!(!songs_of(&world, REVIEWED).contains(&new[0]));
    assert_eq!(songs_of(&world, TARGET).len(), before.len() + 2);
}

/// The service can know about the other account before the application does.
#[gpui::test]
fn nothing_is_changed_for_another_account(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, LIKED);
    let review = open(LIKED, cx);
    set(&review, &songs[..4], Verdict::Remove, cx);
    let backend = world.backend.clone();
    let act: Act = Rc::new(move |_, _| backend.set_scene(Scene::SomebodyElse));
    let _switches = after_the_first(&review, act, cx);
    apply(&review, cx);
    world.backend.set_scene(Scene::Usual);
    let hearts = hearts(&world);
    let liked = songs[..4].iter().filter(|song| hearts.contains(song));
    assert_eq!(liked.count(), 3);
    assert_eq!(changes(&review, cx).len(), 3);
}

#[gpui::test]
fn a_heart_that_is_taken_away_elsewhere_is_no_change_any_more(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, LIKED);
    let review = open(LIKED, cx);
    set(&review, &songs[..2], Verdict::Remove, cx);
    let library = cx.read(|cx| services(cx).library.clone());
    library.update(cx, |library, cx| library.set_liked(songs[1], false, cx));
    made_up::until(cx, "the answer", |cx| {
        !library.read(cx).is_telling(songs[1])
    });
    assert_eq!(changes(&review, cx), [(songs[0], Verdict::Remove)]);
    apply(&review, cx);
    assert_eq!(changes(&review, cx), []);
    library.read_with(cx, |library, _| {
        let liked = [0, 1, 2].map(|at| library.is_liked(songs[at]));
        assert_eq!(liked, [false, false, true]);
    });
}

#[gpui::test]
fn a_change_that_waits_for_others_can_be_stopped(cx: &mut TestAppContext) {
    let world = made_up::start(cx);
    let songs = songs_of(&world, REVIEWED);
    let review = open(REVIEWED, cx);
    // Something else is changing the playlist.
    let library = cx.read(|cx| services(cx).library.clone());
    let turn = library.update(cx, |library, _| library.turn(REVIEWED));
    for is_stopped in [true, false] {
        let others = block_on(turn.lock());
        set(&review, &songs[..2], Verdict::Remove, cx);
        review.update(cx, Review::apply);
        let step = Duration::from_millis(100);
        made_up::until_in_time(cx, "the change", step, |_| Arc::strong_count(&turn) > 2);
        if is_stopped {
            review.update(cx, Review::stop);
        } else {
            set(&review, &songs[..1], Verdict::Keep, cx);
        }
        drop(others);
        made_up::until_in_time(cx, "the last answer", PAUSE, |cx| {
            review.read(cx).applying.is_none()
        });
        let mut expected = songs.clone();
        if !is_stopped {
            expected.remove(1);
        }
        assert_eq!(songs_of(&world, REVIEWED), expected);
    }
}
