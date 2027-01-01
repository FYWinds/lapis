//! Adding songs to the user's playlists and removing them. A toast shows the
//! result and can undo it.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gpui::{App, AsyncApp, SharedString, Subscription, WeakEntity, Window};
use lapis_model::{Error, PlaylistId, PlaylistKind, PlaylistSummary, Result, SongId, UserId};
use lapis_ui::{IconName, ShownToast, Toast, ToastTone, show_toast, toast};

use self::transfer::{Change, Outcome, Put, Transfer, Turn, ask};
use crate::data::library::{LibraryEvent, Series};
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::song_list::{Gone, SongList};
use crate::text::{collecting as text, common, dialogs, playlist as playlist_text};
use crate::things::song_actions;
use crate::words;

mod transfer;

/// The title of a playlist, or what the liked songs are called everywhere else.
pub fn name(playlist: &PlaylistSummary) -> SharedString {
    match playlist.kind {
        PlaylistKind::Liked => Route::Liked.place().1.into(),
        _ => playlist.title.clone().into(),
    }
}

/// With more requests than this, a toast shows how many have been made.
const MANY: usize = 5;

/// Shows the progress of a series of requests, with a button that stops it.
struct Progress {
    said: fn(usize, usize) -> String,
    shown: Cell<Option<ShownToast>>,
    is_stopped: Cell<bool>,
}

impl Progress {
    fn new(said: fn(usize, usize) -> String) -> Rc<Self> {
        Rc::new(Self {
            said,
            shown: Cell::new(None),
            is_stopped: Cell::new(false),
        })
    }

    /// Returns whether the next request may be sent.
    fn goes_on(self: &Rc<Self>, done: usize, all: usize, cx: &mut App) -> bool {
        if self.is_stopped.get() {
            return false;
        }
        if all > MANY {
            let this = self.clone();
            let said = Toast::new((self.said)(done, all))
                .action(common::cancel(), move |_, _| this.is_stopped.set(true));
            // It may have timed out during a slow request.
            let is_there = (self.shown.get()).is_some_and(|it| it.replace(said.clone(), cx));
            if !is_there {
                self.shown.set(Some(show_toast(cx, said)));
            }
        }
        true
    }

    fn end(&self, cx: &mut App) {
        if let Some(shown) = self.shown.take() {
            shown.withdraw(cx);
        }
    }
}

/// Likes or unlikes songs and shows the progress.
async fn set_liked(
    id: PlaylistId,
    songs: Vec<SongId>,
    liked: bool,
    user: Option<UserId>,
    cx: &mut AsyncApp,
) -> Result<Series> {
    let progress = Progress::new(match liked {
        true => text::adding,
        false => text::undoing,
    });
    let shown = progress.clone();
    let goes_on = move |done, all, cx: &mut App| shown.goes_on(done, all, cx);
    let series = ask(
        user,
        |it, cx| it.set_all_liked(id, songs, liked, goes_on, cx),
        cx,
    );
    let series = series.await;
    cx.update(|cx| {
        progress.end(cx);
        tell(id, cx);
    });
    series
}

/// Runs a transfer once those with the same songs have ended, and passes what it
/// has done to `then`.
fn start(
    transfer: Transfer,
    then: impl FnOnce(&Transfer, Outcome, &mut App) + 'static,
    cx: &mut App,
) {
    let turn = Turn::take(&transfer, cx);
    cx.spawn(async move |cx| {
        turn.comes().await;
        let out = transfer.run(cx).await;
        cx.update(|cx| then(&transfer, out, cx));
    })
    .detach();
}

/// Adds songs to one playlist or to the liked songs.
pub fn add(to: &PlaylistSummary, songs: Vec<SongId>, cx: &mut App) {
    let (id, is_liked, count) = (to.id, to.kind == PlaylistKind::Liked, songs.len());
    let transfer = Transfer::new(vec![Put::Add(id, songs)], Vec::new(), cx);
    let then = move |transfer: &Transfer, out: Outcome, cx: &mut App| {
        let name = transfer.name(id);
        let done: usize = out.made.iter().map(|change| change.songs().len()).sum();
        let said = match out.failed.first() {
            None if done == 0 => {
                let said = Toast::new(common::saved_already(name));
                see(said.icon(IconName::Check), id)
            }
            None => {
                let said = match is_liked {
                    true => {
                        let said = song_actions::liked_words(true);
                        Toast::new(said).icon(IconName::HeartFilled)
                    }
                    false => Toast::new(common::saved_to(name)).icon(IconName::Check),
                };
                let said = match count - done {
                    0 => said,
                    there => said.description(text::some_there(there)),
                };
                see(said, id)
            }
            Some((_, error)) => {
                let title = if done > 0 || error.is_none() {
                    text::added_some(done, out.missing).into()
                } else if out.unsure.is_empty() {
                    SharedString::from(dialogs::add_failed())
                } else {
                    text::not_sure(name).into()
                };
                not_done(title, error.as_ref(), None)
            }
        };
        let undoing = transfer.undoing(out.changes());
        show(said, undoing.map(|it| (it, None)), cx);
    };
    start(transfer, then, cx);
}

/// Moves songs to another playlist or to the liked songs. Their rows have been
/// removed from `list` already.
pub fn move_to(
    from: PlaylistId,
    to: &PlaylistSummary,
    list: WeakEntity<SongList>,
    gone: Rc<Gone>,
    cx: &mut App,
) {
    let to = to.id;
    let puts = vec![Put::Add(to, gone.songs.clone())];
    let transfer = Transfer::new(puts, vec![(from, gone.songs.clone())], cx);
    let then = move |transfer: &Transfer, out: Outcome, cx: &mut App| {
        let is_moved = out.failed.is_empty();
        if !is_moved {
            let _ = list.update(cx, |list, cx| list.put_back(&gone, cx));
        }
        let is_unsure = |change: &Change| matches!(change, Change::Removed { .. });
        let is_unsure = out.unsure.iter().any(is_unsure);
        // The list may have been loaded before the songs were removed.
        if is_unsure || !gone.fits(&list, cx) {
            tell(from, cx);
        }
        let undoing = transfer.undoing(out.changes());
        let (said, rows) = match out.failed.first() {
            None => {
                let said = Toast::new(text::moved_to(transfer.name(to)));
                (see(said.icon(IconName::Check), to), Some((list, gone)))
            }
            Some((_, error)) => {
                let title = match () {
                    () if is_unsure => text::move_not_sure(),
                    () if out.is_held => text::not_moved(),
                    () => playlist_text::not_removed(),
                };
                let added = out.made.iter().map(|change| change.songs().len()).sum();
                let more = match added {
                    0 => None,
                    _ if is_unsure => Some(text::added(added)),
                    _ => Some(text::added_and_kept(added)),
                };
                (not_done(title, error.as_ref(), more), None)
            }
        };
        show(said, undoing.map(|it| (it, rows)), cx);
    };
    start(transfer, then, cx);
}

/// Adds songs to some playlists, and removes them from others.
pub fn change(changes: Vec<(PlaylistId, bool)>, songs: Vec<SongId>, cx: &mut App) {
    let (puts, takes): (Vec<_>, Vec<_>) = changes.into_iter().partition(|(_, adds)| *adds);
    let puts = puts.into_iter().map(|(id, _)| Put::Add(id, songs.clone()));
    let takes = takes.into_iter().map(|(id, _)| (id, songs.clone()));
    let transfer = Transfer::new(puts.collect(), takes.collect(), cx);
    start(transfer, changed, cx);
}

fn changed(transfer: &Transfer, out: Outcome, cx: &mut App) {
    for change in out.changes() {
        if let Change::Removed { from, .. } = change {
            tell(*from, cx);
        }
    }
    let mut undoing = transfer.undoing(out.changes()).map(|it| (it, None));
    let mut done = out.made.iter().filter(|it| !it.songs().is_empty());
    let said = match (done.next(), done.count()) {
        // The same may have been done on another device already.
        (None, _) if out.failed.is_empty() => {
            let said = match out.made[..] {
                [Change::Added(id, _)] => {
                    see(Toast::new(common::saved_already(transfer.name(id))), id)
                }
                _ => Toast::new(text::unchanged()),
            };
            Some(said.icon(IconName::Check))
        }
        (None, _) => None,
        (Some(Change::Added(id, _)), 0) => {
            let said = Toast::new(common::saved_to(transfer.name(*id)));
            Some(see(said.icon(IconName::Check), *id))
        }
        (Some(Change::Removed { from, .. }), 0) => {
            let said = Toast::new(text::removed_from(transfer.name(*from)));
            Some(said.icon(IconName::Trash))
        }
        (_, others) => Some(Toast::new(text::changed(others + 1)).icon(IconName::Check)),
    };
    if let Some(said) = said {
        show(said, undoing.take(), cx);
    }
    if let Some((id, error)) = out.failed.first() {
        let title = match out.failed.len() {
            1 if out.unsure.is_empty() => text::not_changed(transfer.name(*id)),
            1 => text::not_sure(transfer.name(*id)),
            several => text::not_changed_several(several),
        };
        let said = not_done(title, error.as_ref(), kept(transfer, &out));
        show(said, undoing, cx);
    }
}

/// Says that nothing was removed because something else has failed.
fn kept(transfer: &Transfer, out: &Outcome) -> Option<String> {
    if !out.is_held {
        return None;
    }
    Some(match out.left[..] {
        [(id, _)] => text::kept_in(transfer.name(id)),
        _ => text::kept_in_several(out.left.len()),
    })
}

/// A toast about something that was not done, or only a part of it. There is no
/// error if the user stopped it.
fn not_done(title: impl Into<SharedString>, error: Option<&Error>, more: Option<String>) -> Toast {
    let said = Toast::new(title);
    let said = match error {
        Some(_) => said.tone(ToastTone::Error),
        None => said,
    };
    match (error.map(words::trouble), more) {
        (Some(why), Some(more)) => said.description(format!("{why} · {more}")),
        (Some(why), None) => said.description(why),
        (None, Some(more)) => said.description(more),
        (None, None) => said,
    }
}

/// Tells the page of a playlist that its songs have changed.
fn tell(id: PlaylistId, cx: &mut App) {
    let library = services(cx).library.clone();
    library.update(cx, |library, cx| library.tell_songs(id, cx));
}

/// Adds the button that opens the playlist.
fn see(said: Toast, id: PlaylistId) -> Toast {
    said.action(common::see(), move |_: &mut Window, cx: &mut App| {
        navigator::go(Route::Playlist(id), cx);
    })
}

/// The list that songs were dragged out of, and their rows.
type Rows = Option<(WeakEntity<SongList>, Rc<Gone>)>;

/// Shows a toast with a button that undoes the changes.
fn show(said: Toast, undoing: Option<(Transfer, Rows)>, cx: &mut App) {
    match undoing {
        Some((transfer, rows)) => Undo::offer(said, common::undo(), transfer, rows, cx),
        None => toast(cx, said),
    }
}

/// What a button of a toast can undo.
struct Undo {
    transfer: Transfer,
    rows: Rows,
    /// Set when songs that this takes out of a playlist have left another one. They
    /// might not be anywhere else any more.
    is_over: Cell<bool>,
    shown: Cell<Option<ShownToast>>,
    _watch: Subscription,
}

impl Undo {
    /// Shows the toast with this button, until the changes can no longer be undone.
    fn offer(said: Toast, label: &'static str, transfer: Transfer, rows: Rows, cx: &mut App) {
        if !transfer.is_ours(cx) {
            return toast(cx, said);
        }
        let library = services(cx).library.clone();
        let undo = Rc::new_cyclic(|this: &Weak<Self>| {
            let this = this.clone();
            let watch = cx.subscribe(&library, move |_, event: &LibraryEvent, cx| {
                let Some(this) = this.upgrade() else {
                    return;
                };
                let transfer = &this.transfer;
                let is_over = match event {
                    LibraryEvent::Leaving(songs) => transfer.takes_any(songs),
                    // Undoing the earlier changes only leads back to how it was
                    // before the undone ones.
                    LibraryEvent::TakenBack(songs, number) => {
                        transfer.is_later(*number) && transfer.takes_any(songs)
                    }
                    _ => false,
                };
                if is_over {
                    this.is_over.set(true);
                    if let Some(shown) = this.shown.take() {
                        shown.withdraw(cx);
                    }
                }
            });
            Self {
                transfer,
                rows,
                is_over: Cell::new(false),
                shown: Cell::new(None),
                _watch: watch,
            }
        });
        let this = undo.clone();
        let said = said.action(label, move |_, cx| this.clone().run(cx));
        undo.shown.set(Some(show_toast(cx, said)));
    }

    fn run(self: Rc<Self>, cx: &mut App) {
        let turn = Turn::take(&self.transfer, cx);
        cx.spawn(async move |cx| {
            turn.comes().await;
            // A transfer that ran before may have relied on these changes.
            if self.is_over.get() {
                let said = Toast::new(common::not_undone()).tone(ToastTone::Error);
                return cx.update(|cx| toast(cx, said));
            }
            if let Some((list, gone)) = &self.rows {
                let _ = list.update(cx, |list, cx| list.put_back(gone, cx));
            }
            let out = self.transfer.run(cx).await;
            cx.update(|cx| self.ended(out, cx));
        })
        .detach();
    }

    fn ended(&self, out: Outcome, cx: &mut App) {
        let fits = (self.rows.as_ref()).is_some_and(|(list, gone)| gone.fits(list, cx));
        for (at, id) in self.transfer.places().enumerate() {
            // The rows are back already. Something may have changed even if it
            // failed.
            let is_shown = at == 0 && fits && out.failed.iter().all(|(other, _)| *other != id);
            if !is_shown {
                tell(id, cx);
            }
        }
        let Some((id, error)) = out.failed.first() else {
            return;
        };
        let title: SharedString = match out.failed.len() {
            _ if self.transfer.places().count() == 1 => common::not_undone().into(),
            1 => text::not_undone(self.transfer.name(*id)).into(),
            several => text::not_undone_several(several).into(),
        };
        let said = not_done(title, error.as_ref(), kept(&self.transfer, &out));
        let again = self.transfer.again(out.left);
        Self::offer(said, common::retry(), again, None, cx);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::sync::{Arc, Mutex};

    use futures_lite::future::block_on;
    use gpui::{Empty, TestAppContext, VisualContext as _, VisualTestContext};
    use lapis_fixtures::Scene;
    use lapis_model::{Backend, Library as _};
    use lapis_ui::{last_toast, toast_titles, toasts};

    use super::*;
    use crate::app::session;
    use crate::data::library::{PAUSE, SongsChange};
    use crate::engine::Change as AccountChange;
    use crate::made_up::{self, World, until, until_in_time};

    const ONE: PlaylistId = PlaylistId(2);
    const TWO: PlaylistId = PlaylistId(3);
    const NEW: SongId = SongId(105_000);

    fn start(cx: &mut TestAppContext) -> (World, &mut VisualTestContext) {
        let world = made_up::start(cx);
        until(cx, "the playlists", |cx| {
            let library = services(cx).library.read(cx);
            library.playlists().value().is_some()
        });
        let (_, cx) = cx.add_window_view(|_, _| Empty);
        (world, cx)
    }

    fn songs_in(backend: &dyn Backend, id: PlaylistId) -> Vec<SongId> {
        let playlist = block_on(backend.playlist(id)).expect("the playlist exists");
        playlist.entries.iter().map(|entry| entry.song).collect()
    }

    fn title(id: PlaylistId, cx: &mut VisualTestContext) -> SharedString {
        let library = cx.read(|cx| services(cx).library.clone());
        library.read_with(cx, |it, _| name(it.playlist(id).expect("it is there")))
    }

    /// Waits for a toast with this title and returns it.
    #[track_caller]
    fn said(title: impl Into<SharedString>, cx: &mut VisualTestContext) -> Toast {
        let title = title.into();
        until_in_time(cx, &title, PAUSE, |cx| {
            toast_titles(cx).last() == Some(&title)
        });
        cx.read(last_toast).expect("it was just there")
    }

    #[gpui::test]
    fn a_playlist_that_cannot_be_changed_back_does_not_stop_the_others(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = songs_in(&*world.backend, TWO);
        let gone = songs_in(&*world.backend, ONE)[0];
        block_on(world.backend.add_to_playlist(TWO, vec![gone])).expect("it is new");
        cx.update(|_, cx| change(vec![(ONE, false), (TWO, false)], vec![gone], cx));
        let done = said(text::changed(2), cx);
        assert_eq!(songs_in(&*world.backend, TWO), before);

        block_on(world.backend.delete_playlist(ONE)).expect("it exists");
        cx.update(|window, cx| done.press(common::undo(), window, cx));
        let title = title(ONE, cx);
        said(text::not_undone(title), cx);
        assert_eq!(songs_in(&*world.backend, TWO)[0], gone);
    }

    const LIKED: PlaylistId = PlaylistId(1);

    fn liked(cx: &mut VisualTestContext) -> PlaylistSummary {
        let playlist = cx.read(|cx| services(cx).library.read(cx).playlist(LIKED).cloned());
        playlist.expect("there are liked songs")
    }

    /// Adds songs to the liked ones and does something after the first of them.
    fn like_until(
        songs: &[SongId],
        act: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut VisualTestContext,
    ) {
        let (to, songs) = (liked(cx), songs.to_vec());
        // Each song is added at the top, so the last one comes first.
        let first = *songs.last().expect("there are songs");
        let act = Rc::new(act);
        let window = cx.window_handle();
        cx.update(|_, cx| {
            let library = services(cx).library.clone();
            let has_acted = Cell::new(false);
            cx.observe(&library, move |library, cx| {
                if library.read(cx).is_liked(first) && !has_acted.replace(true) {
                    let act = act.clone();
                    cx.defer(move |cx| {
                        let _ = window.update(cx, |_, window, cx| act(window, cx));
                    });
                }
            })
            .detach();
            add(&to, songs, cx);
        });
    }

    #[gpui::test]
    fn undoing_keeps_songs_that_were_liked_elsewhere(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let other = SongId(105_001);
        block_on(world.backend.set_liked(other, true)).expect("the service answers");
        let to = liked(cx);
        cx.update(|_, cx| add(&to, vec![NEW, other], cx));
        let done = said(song_actions::liked_words(true), cx);
        cx.update(|window, cx| done.press(common::undo(), window, cx));
        until(cx, "the undoing", |cx| {
            !services(cx).library.read(cx).is_liked(NEW)
        });
        let hearts = block_on(world.backend.liked_songs()).expect("the service answers");
        assert!(hearts.contains(&other) && !hearts.contains(&NEW));
    }

    #[gpui::test]
    fn likes_before_a_failure_can_be_undone(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let hearts = |world: &World| block_on(world.backend.liked_songs()).unwrap().len();
        let before = hearts(&world);
        let songs = [105_000, 105_001, 105_002].map(SongId);
        let backend = world.backend.clone();
        like_until(&songs, move |_, _| backend.set_scene(Scene::Denied), cx);
        let some = said(text::added_some(1, 2), cx);
        world.backend.set_scene(Scene::Usual);
        assert_eq!(hearts(&world), before + 1);
        cx.update(|window, cx| some.press(common::undo(), window, cx));
        until(cx, "the undoing", |cx| {
            !services(cx).library.read(cx).is_liked(songs[2])
        });
        assert_eq!(hearts(&world), before);
    }

    #[gpui::test]
    fn a_long_series_of_likes_can_be_stopped(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = block_on(world.backend.liked_songs()).unwrap().len();
        let songs: Vec<_> = (0..=MANY as u64).map(|at| SongId(105_000 + at)).collect();
        let cancel = |window: &mut Window, cx: &mut App| {
            let shown = last_toast(cx).expect("the progress is shown");
            shown.press(common::cancel(), window, cx);
        };
        like_until(&songs, cancel, cx);
        said(text::added_some(1, MANY), cx);
        let after = block_on(world.backend.liked_songs()).unwrap().len();
        assert_eq!(after, before + 1);
    }

    /// As if the user had dragged them with Shift.
    fn move_songs(from: PlaylistId, to: PlaylistId, songs: &[SongId], cx: &mut App) {
        let library = services(cx).library.read(cx);
        let to = library.playlist(to).cloned().expect("it is there");
        let gone = Gone::elsewhere(songs.to_vec(), Vec::new());
        move_to(from, &to, WeakEntity::new_invalid(), Rc::new(gone), cx);
    }

    /// Waits until nothing is being changed any more.
    #[track_caller]
    fn settle(cx: &mut VisualTestContext) {
        until(cx, "the changes", transfer::is_idle);
    }

    fn press(toast: &Toast, label: &str, cx: &mut VisualTestContext) {
        cx.update(|window, cx| toast.press(label, window, cx));
        settle(cx);
    }

    #[gpui::test]
    fn songs_stay_if_they_cannot_be_added_elsewhere(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = world.backend.songs_in(ONE);
        block_on(world.backend.delete_playlist(TWO)).expect("it exists");
        cx.update(|_, cx| change(vec![(ONE, false), (TWO, true)], before[..1].to_vec(), cx));
        said(text::not_changed(title(TWO, cx)), cx);
        assert_eq!(world.backend.songs_in(ONE), before);
    }

    #[gpui::test]
    fn a_move_without_an_answer_can_be_undone(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = [ONE, TWO].map(|id| world.backend.songs_in(id));
        let song = before[0][0];
        world
            .backend
            .set_fate(Some(Box::new(move |backend, is_change| {
                let is_there = |id| backend.songs_in(id).contains(&song);
                match is_there(TWO) {
                    // The song is removed, but nobody says so.
                    true if is_change => Scene::LostAnswers,
                    true if !is_there(ONE) => Scene::Offline,
                    _ => Scene::Usual,
                }
            })));
        cx.update(|_, cx| move_songs(ONE, TWO, &[song], cx));
        let unsure = said(text::move_not_sure(), cx);
        settle(cx);
        world.backend.set_fate(None);
        assert!(!world.backend.songs_in(ONE).contains(&song));
        press(&unsure, common::undo(), cx);
        let after = [ONE, TWO].map(|id| world.backend.songs_in(id));
        assert_eq!(after, before);
    }

    #[gpui::test]
    fn added_songs_stay_until_the_removed_ones_are_back(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = [ONE, TWO].map(|id| world.backend.songs_in(id));
        let song = before[0][0];
        cx.update(|_, cx| change(vec![(ONE, false), (TWO, true)], vec![song], cx));
        let done = said(text::changed(2), cx);
        settle(cx);
        // Only the first change fails.
        let mut has_failed = false;
        world.backend.set_fate(Some(Box::new(move |_, is_change| {
            match is_change && !std::mem::replace(&mut has_failed, true) {
                true => Scene::Denied,
                false => Scene::Usual,
            }
        })));
        press(&done, common::undo(), cx);
        world.backend.set_fate(None);
        let failed = said(text::not_undone(title(ONE, cx)), cx);
        assert!(world.backend.songs_in(TWO).contains(&song));
        press(&failed, common::retry(), cx);
        let after = [ONE, TWO].map(|id| world.backend.songs_in(id));
        assert_eq!(after, before);
    }

    #[gpui::test]
    fn an_addition_that_a_move_relies_on_is_not_undone(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let song = world.backend.songs_in(ONE)[0];
        cx.update(|_, cx| change(vec![(TWO, true)], vec![song], cx));
        let added = common::saved_to(title(TWO, cx));
        let first = said(added.clone(), cx);
        cx.update(|_, cx| move_songs(ONE, TWO, &[song], cx));
        said(text::moved_to(title(TWO, cx)), cx);
        settle(cx);
        assert!(!cx.read(toast_titles).contains(&added.into()));
        press(&first, common::undo(), cx);
        assert!(world.backend.songs_in(TWO).contains(&song));
    }

    #[gpui::test]
    fn a_heart_that_the_user_adds_meanwhile_is_not_undone(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let songs = [105_000, 105_001].map(SongId);
        // The first one is sent last.
        let act = move |_: &mut Window, cx: &mut App| {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| library.set_liked(songs[0], true, cx));
        };
        like_until(&songs, act, cx);
        let done = said(song_actions::liked_words(true), cx);
        press(&done, common::undo(), cx);
        let hearts = world.backend.songs_in(LIKED);
        assert!(hearts.contains(&songs[0]) && !hearts.contains(&songs[1]));
    }

    /// Everything is reloaded when the account gets other rights, for example.
    #[gpui::test]
    fn a_move_goes_on_when_everything_is_reloaded(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = [ONE, TWO].map(|id| world.backend.songs_in(id));
        cx.update(|_, cx| {
            move_songs(ONE, TWO, &before[0][..2], cx);
            crate::services::reload(cx);
        });
        let moved = said(text::moved_to(title(TWO, cx)), cx);
        press(&moved, common::undo(), cx);
        assert_eq!([ONE, TWO].map(|id| world.backend.songs_in(id)), before);
    }

    #[gpui::test]
    fn nothing_is_moved_for_another_account(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let before = [ONE, TWO].map(|id| world.backend.songs_in(id));
        let songs = before[0][..2].to_vec();
        let puts = vec![Put::Add(TWO, songs.clone())];
        // Makes the move wait.
        let turn = cx.update(|_, cx| Turn::take(&Transfer::new(puts, Vec::new(), cx), cx));
        cx.update(|_, cx| move_songs(ONE, TWO, &songs, cx));
        world.backend.set_scene(Scene::SomebodyElse);
        let friend = world.backend.me().expect("somebody is signed in");
        let era = cx.read(|cx| services(cx).era());
        cx.update(|_, cx| session::change(AccountChange::SignedIn(friend), cx));
        until(cx, "the other account", |cx| services(cx).era() != era);
        drop(turn);
        let told = said(text::not_moved(), cx);
        assert!(!told.offers(common::undo()));
        assert_eq!([ONE, TWO].map(|id| world.backend.songs_in(id)), before);
    }

    const THREE: PlaylistId = PlaylistId(4);
    const PLACES: [PlaylistId; 4] = [LIKED, ONE, TWO, THREE];

    /// Watches some songs while the service answers at random.
    struct Trouble {
        songs: Vec<SongId>,
        rng: fastrand::Rng,
        /// The service is reliable without this.
        is_on: bool,
        /// How many requests fail because the connection was lost.
        cut_off: usize,
        /// Another account is signed in until the next change of the user.
        is_away: bool,
        /// What has happened, for the message when the test fails.
        log: Vec<String>,
        lost: Option<String>,
    }

    impl Trouble {
        /// Called before each request, which may be the last one if the app is
        /// closed.
        fn next(&mut self, backend: &lapis_fixtures::FakeBackend, is_change: bool) -> Scene {
            self.look(backend);
            let scene = match self.rng.u8(..100) {
                _ if !self.is_on => Scene::Usual,
                _ if self.is_away => Scene::SomebodyElse,
                _ if self.cut_off > 0 => {
                    self.cut_off -= 1;
                    Scene::Offline
                }
                0..12 => Scene::Denied,
                12..24 => Scene::Offline,
                24..36 if is_change => {
                    // Often, it cannot be found out either.
                    self.cut_off = self.rng.usize(..3);
                    Scene::LostAnswers
                }
                36..39 => {
                    self.is_away = true;
                    Scene::SomebodyElse
                }
                _ => Scene::Usual,
            };
            self.log.push(format!("  {is_change} {scene:?}"));
            scene
        }

        fn look(&mut self, backend: &lapis_fixtures::FakeBackend) {
            let there: Vec<_> = PLACES.iter().flat_map(|&id| backend.songs_in(id)).collect();
            let lost = self.songs.iter().find(|song| !there.contains(song));
            if let (Some(song), None) = (lost, &self.lost) {
                self.lost = Some(format!("{song:?} after {}", self.log.join("\n")));
            }
        }
    }

    struct Trial<'a> {
        world: World,
        trouble: Arc<Mutex<Trouble>>,
        /// The newest toast that was seen.
        seen: Option<u64>,
        cx: &'a mut VisualTestContext,
    }

    impl Trial<'_> {
        fn places(&self) -> [Vec<SongId>; 4] {
            PLACES.map(|id| self.world.backend.songs_in(id))
        }

        /// Leaves each song in only one playlist.
        fn scatter(&self, songs: &[SongId], rng: &mut fastrand::Rng) {
            self.trouble.lock().unwrap().songs.clear();
            let backend = &self.world.backend;
            for &song in songs {
                let home = PLACES[rng.usize(1..4)];
                let is_there = backend.songs_in(home).contains(&song);
                if !is_there {
                    block_on(backend.add_to_playlist(home, vec![song])).expect("it is new");
                }
                block_on(backend.set_liked(song, false)).expect("the service answers");
                for id in PLACES[1..].iter().filter(|id| **id != home) {
                    let gone = backend.remove_from_playlist(*id, vec![song]);
                    block_on(gone).expect("the service answers");
                }
            }
            let mut trouble = self.trouble.lock().unwrap();
            trouble.songs.extend_from_slice(songs);
            trouble.log.clear();
        }

        /// Does something, and returns the new toasts when it is over.
        #[track_caller]
        fn run(
            &mut self,
            what: String,
            is_on: bool,
            act: impl FnOnce(&mut Window, &mut App),
        ) -> Vec<Toast> {
            {
                let mut trouble = self.trouble.lock().unwrap();
                (trouble.is_on, trouble.is_away) = (is_on, false);
                trouble.log.push(what);
            }
            self.cx.update(act);
            // Likes are sent with pauses.
            until_in_time(self.cx, "the changes", PAUSE, |cx| {
                let library = services(cx).library.read(cx);
                let mut songs = self.trouble.lock().unwrap().songs.clone().into_iter();
                transfer::is_idle(cx) && !songs.any(|song| library.is_telling(song))
            });
            let mut trouble = self.trouble.lock().unwrap();
            trouble.is_on = false;
            trouble.look(&self.world.backend);
            if let Some(lost) = &trouble.lost {
                panic!("lost {lost}");
            }
            let shown = self.cx.read(toasts).into_iter();
            let seen = self.seen;
            let new: Vec<_> = shown.filter(|(id, _)| Some(*id) > seen).collect();
            self.seen = new.last().map(|(id, _)| *id).or(seen);
            new.into_iter().map(|(_, toast)| toast).collect()
        }
    }

    /// Whatever fails, and wherever it stops, a song that was in a playlist is
    /// still in one, unless the user removes it from all of them. Undoing
    /// restores everything.
    #[gpui::test]
    fn no_song_is_ever_lost(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let mut songs = world.backend.songs_in(ONE)[..1].to_vec();
        songs.extend_from_slice(&world.backend.songs_in(TWO)[..2]);
        let trouble = Arc::new(Mutex::new(Trouble {
            songs: songs.clone(),
            rng: fastrand::Rng::with_seed(7),
            is_on: false,
            cut_off: 0,
            is_away: false,
            log: Vec::new(),
            lost: None,
        }));
        let fate = trouble.clone();
        world
            .backend
            .set_fate(Some(Box::new(move |backend, is_change| {
                fate.lock().unwrap().next(backend, is_change)
            })));
        let mut trial = Trial {
            world,
            trouble,
            seen: None,
            cx,
        };
        let mut rng = fastrand::Rng::with_seed(11);
        // Toasts that can still be pressed, although others came after them.
        let mut open: Vec<Toast> = Vec::new();
        let is_undo = |toast: &Toast| toast.offers(common::undo());
        let is_retry = |toast: &Toast| toast.offers(common::retry());
        // What was just dragged without Shift, and where to.
        let mut dragged = None;
        for round in 0..600 {
            if round % 15 == 0 {
                dragged = None;
                open.clear();
                trial.scatter(&songs, &mut rng);
            }
            let before = trial.places();
            let mut some: Vec<_> = songs.clone();
            rng.shuffle(&mut some);
            some.truncate(rng.usize(1..=songs.len()).min(rng.usize(1..=songs.len())));
            let is_on = rng.u8(..4) > 0;
            let own = PLACES[rng.usize(1..4)];
            let mut to = PLACES[rng.usize(..4)];
            let mut kind = rng.u8(..14);
            if let Some(again) = dragged.take().filter(|_| rng.bool()) {
                (to, some) = again;
                kind = 4;
            }
            let has = |id: PlaylistId, song: &SongId| {
                let at = PLACES.iter().position(|it| *it == id).unwrap();
                before[at].contains(song)
            };
            let new = match kind {
                // The dialog.
                0..4 => {
                    let mut changes: Vec<_> =
                        PLACES[1..].iter().map(|id| (*id, rng.bool())).collect();
                    rng.shuffle(&mut changes);
                    changes.truncate(rng.usize(1..=3));
                    let is_gone = |song: &SongId| {
                        let stays =
                            |id: &PlaylistId| has(*id, song) && !changes.contains(&(*id, false));
                        !PLACES.iter().any(stays)
                    };
                    if !changes.iter().any(|(_, adds)| *adds) && some.iter().any(is_gone) {
                        continue;
                    }
                    let what = format!("{round}: change {changes:?} {some:?}");
                    trial.run(what, is_on, |_, cx| change(changes, some.clone(), cx))
                }
                // Dragging with Shift, sometimes back again right away.
                4..7 if own != to => {
                    some.retain(|song| has(own, song));
                    if some.is_empty() {
                        continue;
                    }
                    let is_back = to != LIKED && rng.bool();
                    let what = format!("{round}: move {own:?} {to:?} {some:?} {is_back}");
                    let new = trial.run(what, is_on, |_, cx| {
                        move_songs(own, to, &some, cx);
                        if is_back {
                            move_songs(to, own, &some, cx);
                        }
                    });
                    if is_back {
                        open.extend(new.into_iter().filter(is_undo));
                        continue;
                    }
                    new
                }
                7..9 => {
                    dragged = Some((to, some.clone()));
                    let what = format!("{round}: add {to:?} {some:?}");
                    trial.run(what, is_on, |_, cx| {
                        let to = services(cx).library.read(cx).playlist(to).cloned();
                        add(&to.expect("it is there"), some.clone(), cx);
                    })
                }
                // On the page of the playlist.
                9 => {
                    some.retain(|song| {
                        has(to, song) && PLACES.iter().any(|id| *id != to && has(*id, song))
                    });
                    // If the answer to a like was lost, the heart is off although
                    // the service has the song. Then it cannot be turned off.
                    trial.cx.read(|cx| {
                        let library = services(cx).library.read(cx);
                        some.retain(|song| to != LIKED || library.is_liked(*song));
                    });
                    let what = format!("{round}: remove {to:?} {some:?}");
                    trial.run(what, false, |_, cx| {
                        let library = services(cx).library.clone();
                        library.update(cx, |library, cx| {
                            if to == LIKED {
                                some.iter()
                                    .for_each(|song| library.set_liked(*song, false, cx));
                            } else {
                                let gone = SongsChange::Remove(some.clone());
                                library.change_songs(to, gone, cx).detach();
                            }
                        });
                    });
                    until(trial.cx, "the removal", |_| {
                        let there = trial.world.backend.songs_in(to);
                        !some.iter().any(|song| there.contains(song))
                    });
                    continue;
                }
                // Any of the older toasts.
                _ => {
                    if open.is_empty() {
                        continue;
                    }
                    let toast = open.swap_remove(rng.usize(..open.len()));
                    let label = match is_undo(&toast) {
                        true => common::undo(),
                        false => common::retry(),
                    };
                    let what = format!("{round}: old {label}");
                    let new = trial.run(what, is_on, |window, cx| toast.press(label, window, cx));
                    open.extend(new.into_iter().filter(is_retry));
                    continue;
                }
            };
            // If the only song is there after a failure, it may have been there
            // before.
            let is_exact = some.len() > 1;
            let undo = new.iter().position(is_undo);
            let Some(undo) = undo else {
                assert!(
                    !is_exact || trial.places() == before,
                    "{round}: nothing was offered"
                );
                continue;
            };
            if rng.bool() {
                open.extend(new.into_iter().filter(is_undo));
                continue;
            }
            let mut toast = new[undo].clone();
            let mut label = common::undo();
            for attempt in 0.. {
                let what = format!("{round}: {label}");
                let is_on = attempt < 2;
                let new = trial.run(what, is_on, |window, cx| toast.press(label, window, cx));
                let Some(again) = new.into_iter().find(is_retry) else {
                    break;
                };
                assert!(is_on, "{round}: the service is reliable");
                (toast, label) = (again, common::retry());
            }
            if is_exact {
                assert_eq!(trial.places(), before, "{round}");
            }
        }
        trial.world.backend.set_fate(None);
    }

    #[gpui::test]
    fn undoing_in_any_order_leaves_the_song_somewhere(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        let song = world.backend.songs_in(ONE)[0];
        let has = |id| world.backend.songs_in(id).contains(&song);
        // Moves it away and adds it again, and returns what undoes that.
        let both = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| move_songs(ONE, TWO, &[song], cx));
            // The toast from the time before may still be on screen.
            settle(cx);
            let moved = said(text::moved_to(title(TWO, cx)), cx);
            cx.update(|_, cx| change(vec![(ONE, true)], vec![song], cx));
            settle(cx);
            let added = said(common::saved_to(title(ONE, cx)), cx);
            assert!(has(ONE) && has(TWO));
            (moved, added)
        };
        let undo = |toast: &Toast, cx: &mut VisualTestContext| {
            press(toast, common::undo(), cx);
            settle(cx);
        };
        let (moved, added) = both(cx);
        undo(&added, cx);
        assert!(!has(ONE) && has(TWO));
        undo(&moved, cx);
        assert!(has(ONE) && !has(TWO));

        // The other way around, the song is no longer where it was when it was
        // added.
        let (moved, added) = both(cx);
        undo(&moved, cx);
        assert!(has(ONE) && !has(TWO));
        undo(&added, cx);
        assert!(has(ONE));
        said(common::not_undone(), cx);
    }

    #[gpui::test]
    fn changes_that_were_made_elsewhere_already_are_not_undone(cx: &mut TestAppContext) {
        let (world, cx) = start(cx);
        for id in [ONE, TWO] {
            block_on(world.backend.add_to_playlist(id, vec![NEW])).expect("it is new");
        }
        cx.update(|_, cx| change(vec![(ONE, true)], vec![NEW], cx));
        let title = title(ONE, cx);
        said(common::saved_already(title), cx);
        cx.update(|_, cx| change(vec![(ONE, true), (TWO, true)], vec![NEW], cx));
        said(text::unchanged(), cx);
    }
}
