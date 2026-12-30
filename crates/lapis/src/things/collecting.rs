//! Adding songs to the user's playlists and removing them. A toast shows the
//! result and can undo it.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use gpui::{App, SharedString, Subscription, Window};
use lapis_model::{Error, PlaylistId, PlaylistKind, PlaylistSummary, SongId};
use lapis_ui::{IconName, ShownToast, Toast, ToastTone, show_toast, toast};

use self::transfer::{Change, Outcome, Put, Transfer, Turn};
use crate::data::library::LibraryEvent;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{collecting as text, common, dialogs};
use crate::words;

mod transfer;

/// The title of a playlist, or what the liked songs are called everywhere else.
pub fn name(playlist: &PlaylistSummary) -> SharedString {
    match playlist.kind {
        PlaylistKind::Liked => Route::Liked.place().1.into(),
        _ => playlist.title.clone().into(),
    }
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

/// Adds songs to one playlist.
pub fn add(to: &PlaylistSummary, songs: Vec<SongId>, cx: &mut App) {
    let (id, count) = (to.id, songs.len());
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
                let said = Toast::new(common::saved_to(name)).icon(IconName::Check);
                let said = match count - done {
                    0 => said,
                    there => said.description(text::some_there(there)),
                };
                see(said, id)
            }
            Some((_, error)) => {
                let title = if out.unsure.is_empty() {
                    SharedString::from(dialogs::add_failed())
                } else {
                    text::not_sure(name).into()
                };
                not_done(title, error.as_ref(), None)
            }
        };
        let undoing = transfer.undoing(out.changes());
        show(said, undoing, cx);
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
    let mut undoing = transfer.undoing(out.changes());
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

/// Shows a toast with a button that undoes the changes.
fn show(said: Toast, undoing: Option<Transfer>, cx: &mut App) {
    match undoing {
        Some(transfer) => Undo::offer(said, common::undo(), transfer, cx),
        None => toast(cx, said),
    }
}

/// What a button of a toast can undo.
struct Undo {
    transfer: Transfer,
    /// Set when songs that this takes out of a playlist have left another one. They
    /// might not be anywhere else any more.
    is_over: Cell<bool>,
    shown: Cell<Option<ShownToast>>,
    _watch: Subscription,
}

impl Undo {
    /// Shows the toast with this button, until the changes can no longer be undone.
    fn offer(said: Toast, label: &'static str, transfer: Transfer, cx: &mut App) {
        if !transfer.is_ours(cx) {
            return toast(cx, said);
        }
        let library = services(cx).library.clone();
        let undo = Rc::new_cyclic(|this: &Weak<Self>| {
            let this = this.clone();
            let watch = cx.subscribe(&library, move |_, event: &LibraryEvent, cx| {
                if let LibraryEvent::Leaving(songs) = event
                    && let Some(this) = this.upgrade()
                    && this.transfer.takes_any(songs)
                {
                    this.is_over.set(true);
                    if let Some(shown) = this.shown.take() {
                        shown.withdraw(cx);
                    }
                }
            });
            Self {
                transfer,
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
            let out = self.transfer.run(cx).await;
            cx.update(|cx| self.ended(out, cx));
        })
        .detach();
    }

    fn ended(&self, out: Outcome, cx: &mut App) {
        for id in self.transfer.places() {
            // Something may have changed even if it failed.
            tell(id, cx);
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
        Self::offer(said, common::retry(), again, cx);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use futures_lite::future::block_on;
    use gpui::{Empty, TestAppContext, VisualTestContext};
    use lapis_fixtures::Scene;
    use lapis_model::{Backend, Library as _};
    use lapis_ui::{last_toast, toast_titles};

    use super::*;
    use crate::made_up::{self, World, until};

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
        until(cx, &title, |cx| toast_titles(cx).last() == Some(&title));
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
