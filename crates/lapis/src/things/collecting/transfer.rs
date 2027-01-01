//! Changes to several playlists at once that cannot lose a song. Everything is
//! put in its place first. Only when the service has confirmed that it is there,
//! the songs are taken out of the other playlists.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_channel::{Receiver, Sender};
use gpui::{App, AsyncApp, Context, Global, SharedString, Task};
use lapis_model::{Error, PlaylistId, PlaylistKind, Result, SongId, UserId};

use super::{name, set_liked};
use crate::data::library::{Added, Library, LibraryEvent, Removed, Series, account_changed};
use crate::services::services;

/// Something that was changed in a playlist.
#[derive(Clone)]
pub enum Change {
    Added(PlaylistId, Vec<SongId>),
    Removed {
        from: PlaylistId,
        songs: Vec<SongId>,
        /// All songs of the playlist before.
        before: Vec<SongId>,
    },
}

impl Change {
    pub fn songs(&self) -> &[SongId] {
        match self {
            Self::Added(_, songs) | Self::Removed { songs, .. } => songs,
        }
    }
}

/// Songs that should be in a playlist.
pub enum Put {
    /// Those that are not there yet are added.
    Add(PlaylistId, Vec<SongId>),
    /// Removed songs go back to the places they had `before`.
    Restore {
        to: PlaylistId,
        songs: Vec<SongId>,
        before: Vec<SongId>,
    },
}

/// Songs of one playlist.
type Part = (PlaylistId, Vec<SongId>);

pub struct Transfer {
    /// Nothing is changed any more once another account is signed in.
    user: Option<UserId>,
    puts: Rc<[Put]>,
    takes: Vec<Part>,
    /// Set if this only reverts earlier changes. Later changes have a higher
    /// number.
    undoes: Option<u64>,
    /// What the playlists are called. They are no longer known once another
    /// account is signed in.
    names: Rc<[(PlaylistId, SharedString)]>,
}

/// What a transfer has done.
#[derive(Default)]
pub struct Outcome {
    pub made: Vec<Change>,
    /// These may have been made. The service has not answered.
    pub unsure: Vec<Change>,
    /// The playlists that could not be changed, and why. There is no error if the
    /// user stopped it.
    pub failed: Vec<(PlaylistId, Option<Error>)>,
    /// How many songs of a long series were not added.
    pub missing: usize,
    /// What was not taken out.
    pub left: Vec<Part>,
    /// Nothing was taken out, because not all songs are in their places.
    pub is_held: bool,
}

impl Outcome {
    /// All that may have to be undone.
    pub fn changes(&self) -> impl Iterator<Item = &Change> {
        self.made.iter().chain(&self.unsure)
    }

    fn fail(&mut self, id: PlaylistId, error: Error) {
        self.failed.push((id, Some(error)));
    }
}

impl Put {
    fn part(&self) -> (PlaylistId, &[SongId]) {
        match self {
            Self::Add(id, songs) | Self::Restore { to: id, songs, .. } => (*id, songs),
        }
    }

    async fn run(&self, user: Option<UserId>, out: &mut Outcome, cx: &mut AsyncApp) {
        match self {
            Self::Add(id, songs) if is_liked_list(*id, cx) => {
                match set_liked(*id, songs.clone(), true, user, cx).await {
                    Ok(series) => out.add_liked(*id, series),
                    Err(error) => out.fail(*id, error),
                }
            }
            Self::Add(id, songs) => {
                let songs = songs.clone();
                let add = |it: &mut Library, cx: &mut Context<_>| it.add_songs(*id, songs, cx);
                match ask(user, add, cx).await {
                    Ok(Added { songs, doubt, .. }) => {
                        out.note(*id, Change::Added(*id, songs), doubt);
                    }
                    Err(error) => out.fail(*id, error),
                }
            }
            Self::Restore { to, songs, before } => {
                let (songs, before) = (songs.clone(), before.clone());
                let restore = |it: &mut Library, cx: &mut Context<_>| {
                    it.restore_songs(*to, songs, before, cx)
                };
                if let Err(error) = ask(user, restore, cx).await {
                    out.fail(*to, error);
                }
            }
        }
    }
}

impl Outcome {
    fn note(&mut self, id: PlaylistId, change: Change, doubt: Option<Error>) {
        match doubt {
            None => self.made.push(change),
            Some(error) => {
                self.unsure.push(change);
                self.fail(id, error);
            }
        }
    }

    fn add_liked(&mut self, id: PlaylistId, series: Series) {
        self.made.push(Change::Added(id, series.songs));
        if !series.unclear.is_empty() {
            self.unsure.push(Change::Added(id, series.unclear));
        }
        if series.left > 0 {
            self.missing = series.left;
            self.failed.push((id, series.error));
        }
    }
}

impl Transfer {
    pub fn new(puts: Vec<Put>, takes: Vec<Part>, cx: &App) -> Self {
        let library = services(cx).library.read(cx);
        let ids = puts.iter().map(|put| put.part().0);
        let ids = ids.chain(takes.iter().map(|(id, _)| *id));
        let names = ids.filter_map(|id| Some((id, name(library.playlist(id)?))));
        Self {
            user: library.user_id(),
            names: names.collect(),
            puts: puts.into(),
            takes,
            undoes: None,
        }
    }

    /// What undoes these changes. `None` if nothing was changed.
    pub fn undoing<'a>(&self, changes: impl Iterator<Item = &'a Change>) -> Option<Self> {
        static LAST: AtomicU64 = AtomicU64::new(0);
        let (mut puts, mut takes) = (Vec::new(), Vec::new());
        for change in changes.filter(|change| !change.songs().is_empty()) {
            match change.clone() {
                Change::Added(id, songs) => takes.push((id, songs)),
                Change::Removed {
                    from: to,
                    songs,
                    before,
                } => puts.push(Put::Restore { to, songs, before }),
            }
        }
        (!puts.is_empty() || !takes.is_empty()).then(|| Self {
            user: self.user,
            puts: puts.into(),
            takes,
            undoes: Some(LAST.fetch_add(1, Ordering::Relaxed)),
            names: self.names.clone(),
        })
    }

    /// The same once more, without what has been taken out already. The songs that
    /// were put somewhere are confirmed again.
    pub fn again(&self, left: Vec<Part>) -> Self {
        Self {
            user: self.user,
            puts: self.puts.clone(),
            takes: left,
            undoes: self.undoes,
            names: self.names.clone(),
        }
    }

    pub fn name(&self, id: PlaylistId) -> SharedString {
        let mut names = self.names.iter();
        let name = names.find(|(other, _)| *other == id);
        name.map_or_else(SharedString::default, |(_, name)| name.clone())
    }

    /// The playlists that songs are put into, and then those they are taken from.
    pub fn places(&self) -> impl Iterator<Item = PlaylistId> {
        let puts = self.puts.iter().map(|put| put.part().0);
        puts.chain(self.takes.iter().map(|(id, _)| *id))
    }

    fn songs(&self) -> HashSet<SongId> {
        let puts = self.puts.iter().flat_map(|put| put.part().1);
        let takes = self.takes.iter().flat_map(|(_, songs)| songs);
        puts.chain(takes).copied().collect()
    }

    /// Whether this takes any of the songs out of a playlist.
    pub fn takes_any(&self, songs: &[SongId]) -> bool {
        let mut takes = self.takes.iter().flat_map(|(_, songs)| songs);
        takes.any(|song| songs.contains(song))
    }

    /// Whether this undoes changes that were made after those with this number.
    pub fn is_later(&self, than: u64) -> bool {
        self.undoes.is_some_and(|undoes| undoes > than)
    }

    /// Whether the same account is still signed in.
    pub fn is_ours(&self, cx: &App) -> bool {
        services(cx).library.read(cx).user_id() == self.user
    }

    /// Wait for the [`Turn`] before this.
    pub async fn run(&self, cx: &mut AsyncApp) -> Outcome {
        let mut out = Outcome::default();
        for put in &*self.puts {
            put.run(self.user, &mut out, cx).await;
        }
        if self.takes.is_empty() {
            return out;
        }
        if out.failed.is_empty() {
            for (id, songs) in self.puts.iter().map(Put::part) {
                let songs = songs.to_vec();
                let confirm = |it: &mut Library, cx: &mut Context<_>| it.confirm(id, songs, cx);
                if let Err(error) = ask(self.user, confirm, cx).await {
                    out.fail(id, error);
                }
            }
        }
        if !out.failed.is_empty() {
            out.is_held = true;
            out.left.clone_from(&self.takes);
            return out;
        }
        let songs: HashSet<_> = self.takes.iter().flat_map(|(_, songs)| songs).collect();
        let songs = songs.into_iter().copied().collect();
        let event = match self.undoes {
            None => LibraryEvent::Leaving(songs),
            Some(number) => LibraryEvent::TakenBack(songs, number),
        };
        cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |_, cx| cx.emit(event));
        });
        for (id, songs) in &self.takes {
            take(*id, songs, self.user, &mut out, cx).await;
        }
        out
    }
}

/// Takes songs out of a playlist, or unlikes them.
async fn take(
    id: PlaylistId,
    songs: &[SongId],
    user: Option<UserId>,
    out: &mut Outcome,
    cx: &mut AsyncApp,
) {
    let all = songs.to_vec();
    if is_liked_list(id, cx) {
        match set_liked(id, all, false, user, cx).await {
            Ok(series) if series.left == 0 => {}
            Ok(series) => {
                let gone: HashSet<_> = series.songs.into_iter().collect();
                let left = songs.iter().filter(|song| !gone.contains(song));
                out.left.push((id, left.copied().collect()));
                out.failed.push((id, series.error));
            }
            Err(error) => {
                out.left.push((id, songs.to_vec()));
                out.fail(id, error);
            }
        }
        return;
    }
    let remove = |it: &mut Library, cx: &mut Context<_>| it.remove_songs(id, all, cx);
    match ask(user, remove, cx).await {
        Ok(Removed {
            songs: gone,
            before,
            doubt,
        }) => {
            if doubt.is_some() {
                out.left.push((id, gone.clone()));
            }
            let change = Change::Removed {
                from: id,
                songs: gone,
                before,
            };
            out.note(id, change, doubt);
        }
        Err(error) => {
            out.left.push((id, songs.to_vec()));
            out.fail(id, error);
        }
    }
}

fn is_liked_list(id: PlaylistId, cx: &AsyncApp) -> bool {
    cx.update(|cx| {
        let playlist = services(cx).library.read(cx).playlist(id);
        playlist.is_some_and(|it| it.kind == PlaylistKind::Liked)
    })
}

/// Asks the library to change something, unless another account is signed in.
pub(super) async fn ask<T: 'static>(
    user: Option<UserId>,
    what: impl FnOnce(&mut Library, &mut Context<Library>) -> Task<Result<T>>,
    cx: &mut AsyncApp,
) -> Result<T> {
    let answer = cx.update(|cx| {
        let library = services(cx).library.clone();
        if library.read(cx).user_id() != user {
            return Task::ready(Err(account_changed()));
        }
        library.update(cx, what)
    });
    answer.await
}

/// The songs of the running transfers. Each channel closes when one has ended.
#[derive(Default)]
struct Running(Vec<(HashSet<SongId>, Receiver<()>)>);

impl Global for Running {}

/// Transfers of the same song run one after the other, in the order in which the
/// user made them. Keep this until the result can be undone.
pub struct Turn {
    before: Vec<Receiver<()>>,
    _runs: Sender<()>,
}

impl Turn {
    pub fn take(transfer: &Transfer, cx: &mut App) -> Self {
        let songs = transfer.songs();
        let running = &mut cx.default_global::<Running>().0;
        running.retain(|(_, ended)| !ended.is_closed());
        let others = running.iter().filter(|(its, _)| !its.is_disjoint(&songs));
        let before = others.map(|(_, ended)| ended.clone()).collect();
        let (runs, ended) = async_channel::bounded(1);
        running.push((songs, ended));
        Self {
            before,
            _runs: runs,
        }
    }

    pub async fn comes(&self) {
        for ended in &self.before {
            let _ = ended.recv().await;
        }
    }
}

/// Whether all transfers have ended.
#[cfg(all(test, feature = "devtools"))]
pub fn is_idle(cx: &App) -> bool {
    let running = cx.try_global::<Running>();
    running.is_none_or(|it| it.0.iter().all(|(_, ended)| ended.is_closed()))
}
