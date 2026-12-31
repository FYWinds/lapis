//! Changes to the playlists of the account. Song changes, subscriptions and
//! deletions are shown at once and reverted if the service rejects them; the
//! others are shown once it has accepted them. The caller reports errors.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_lock::Mutex;
use gpui::{App, Context, Task};
use lapis_model::{
    Answer, Artwork, Backend, Error, ErrorKind, LastRank, NewPlaylist, Playlist, PlaylistEdit,
    PlaylistId, PlaylistKind, PlaylistSummary, Result, SongId, TrackEntry, UserId,
};

use super::place::{Added, PAUSE, Place, Removed, Series, check_account, is_unclear, stops};
use super::{Library, LibraryEvent};
use crate::services::services;

/// A change to the songs of a playlist.
#[derive(Debug, Clone)]
pub enum SongsChange {
    /// Adds songs at the top.
    Add(Vec<SongId>),
    Remove(Vec<SongId>),
    /// Removes songs from the liked ones, one request for each.
    Unlike(Vec<SongId>),
    /// Puts all songs in a new order.
    Order(Vec<SongId>),
}

impl SongsChange {
    /// By how much the number of songs changes.
    fn more(&self) -> i64 {
        match self {
            Self::Add(songs) => songs.len() as i64,
            Self::Remove(songs) | Self::Unlike(songs) => -(songs.len() as i64),
            Self::Order(_) => 0,
        }
    }

    /// The songs that this removes.
    fn leaving(&self) -> Option<&[SongId]> {
        match self {
            Self::Remove(songs) | Self::Unlike(songs) => Some(songs),
            Self::Add(_) | Self::Order(_) => None,
        }
    }

    async fn make(self, id: PlaylistId, backend: &dyn Backend) -> Result<()> {
        match self {
            Self::Add(songs) => backend.add_to_playlist(id, songs).await,
            Self::Remove(songs) => backend.remove_from_playlist(id, songs).await,
            Self::Unlike(songs) => {
                for song in songs {
                    backend.set_liked(song, false).await?;
                }
                Ok(())
            }
            Self::Order(order) => backend.order_playlist(id, order).await,
        }
    }
}

/// How the songs of a playlist have changed. The same is done with the songs that
/// are known here, and with those in the cache.
pub enum Edit {
    Change(SongsChange),
    Replace {
        old: SongId,
        new: SongId,
    },
    /// These are all of the songs now.
    Found(Vec<SongId>),
}

/// A song in a playlist, with or without details.
pub trait Listed: Copy {
    fn new(song: SongId) -> Self;
    fn song(&self) -> SongId;
    fn set_song(&mut self, song: SongId);
}

impl Listed for SongId {
    fn new(song: SongId) -> Self {
        song
    }

    fn song(&self) -> SongId {
        *self
    }

    fn set_song(&mut self, song: SongId) {
        *self = song;
    }
}

impl Listed for TrackEntry {
    fn new(song: SongId) -> Self {
        Self {
            song,
            added_at: None,
            last_rank: LastRank::default(),
        }
    }

    fn song(&self) -> SongId {
        self.song
    }

    fn set_song(&mut self, song: SongId) {
        self.song = song;
    }
}

impl Edit {
    pub fn apply<T: Listed>(&self, all: &mut Vec<T>) {
        match self {
            Self::Change(SongsChange::Add(songs)) => {
                let there: HashSet<SongId> = all.iter().map(T::song).collect();
                let new = songs.iter().filter(|song| !there.contains(song));
                all.splice(0..0, new.map(|&song| T::new(song)));
            }
            Self::Change(SongsChange::Remove(songs) | SongsChange::Unlike(songs)) => {
                let gone: HashSet<SongId> = songs.iter().copied().collect();
                all.retain(|it| !gone.contains(&it.song()));
            }
            Self::Change(SongsChange::Order(order)) => {
                let places: HashMap<SongId, usize> = order.iter().copied().zip(0..).collect();
                all.sort_by_key(|it| places.get(&it.song()).copied());
            }
            Self::Replace { old, new } => {
                all.retain(|it| it.song() != *new);
                if let Some(it) = all.iter_mut().find(|it| it.song() == *old) {
                    it.set_song(*new);
                }
            }
            Self::Found(songs) => {
                let there: HashMap<SongId, T> = all.iter().map(|it| (it.song(), *it)).collect();
                let now = songs.iter();
                let now = now.map(|song| there.get(song).copied().unwrap_or(T::new(*song)));
                *all = now.collect();
            }
        }
    }
}

/// A song in a playlist of the account that makes room for another one.
#[derive(Debug, Clone, Copy)]
pub struct Swap {
    pub place: Place,
    pub old: SongId,
    pub new: SongId,
    /// Whether this continues an attempt that ended [`Halfway`](Swapped::Halfway).
    pub resumes: bool,
}

/// The result of [`Library::swap_song`], unless the playlist is unchanged.
#[derive(Debug)]
pub enum Swapped {
    Yes,
    /// The old song is still there, and the new one may be there as well.
    Halfway(Error),
}

impl Swap {
    /// The old song stays until the new one is in its place, so that a failure
    /// cannot lose both. After an unclear failure, the playlist is read again.
    async fn make(self, backend: &dyn Backend) -> Result<Swapped> {
        let Self {
            place, old, new, ..
        } = self;
        let mut there = place.songs(backend).await?;
        let is_added = there.contains(&new);
        if is_added && !self.resumes {
            let detail = "the playlist already contains the song";
            return Err(Error::new(ErrorKind::Duplicate, detail));
        }
        if !there.contains(&old) {
            if is_added {
                return Ok(Swapped::Yes);
            }
            let detail = "the song to replace is no longer in the playlist";
            return Err(Error::new(ErrorKind::Outdated, detail));
        }
        if !is_added {
            match place.add(new, backend).await {
                Ok(()) => {}
                Err(it) if it.is_unclear => return Ok(Swapped::Halfway(it.error)),
                Err(it) => return Err(it.error),
            }
            there.insert(0, new);
        }
        if place.kind != PlaylistKind::Liked {
            let mut order = there.clone();
            order.retain(|song| *song != new);
            let at = order.iter().position(|song| *song == old);
            order.insert(at.unwrap_or(0), new);
            if order != there
                && let Err(it) = place.order(&order, backend).await
            {
                return self.take_back(it.error, backend).await;
            }
        }
        match place.remove(old, backend).await {
            Ok(()) => Ok(Swapped::Yes),
            Err(it) => Ok(Swapped::Halfway(it.error)),
        }
    }

    /// Removes the new song after it could not be put in its place.
    async fn take_back(self, error: Error, backend: &dyn Backend) -> Result<Swapped> {
        match self.place.remove(self.new, backend).await {
            Ok(()) => Err(error),
            Err(_) => Ok(Swapped::Halfway(error)),
        }
    }
}

impl Library {
    pub fn playlist(&self, id: PlaylistId) -> Option<&PlaylistSummary> {
        let playlists = self.playlists.value()?;
        playlists.iter().find(|playlist| playlist.id == id)
    }

    /// The playlists the user can add songs to, without the liked songs.
    pub fn own_playlists(&self) -> impl Iterator<Item = &PlaylistSummary> {
        let playlists = self.playlists.value().into_iter().flatten();
        playlists.filter(|playlist| playlist.kind == PlaylistKind::Own)
    }

    /// Changes a playlist in the list, if it is there.
    pub fn alter(
        &mut self,
        id: PlaylistId,
        change: impl FnOnce(&mut PlaylistSummary),
        cx: &mut Context<Self>,
    ) {
        let playlists = self.playlists.value_mut().into_iter().flatten();
        if let Some(playlist) = playlists.into_iter().find(|playlist| playlist.id == id) {
            change(playlist);
            cx.notify();
        }
    }

    /// Changes the number of songs shown for a playlist.
    pub fn count(&mut self, id: PlaylistId, more: i64, cx: &mut Context<Self>) {
        let add = |playlist: &mut PlaylistSummary| {
            let count = playlist.song_count.map(i64::from);
            playlist.song_count = count.map(|count| (count + more).max(0) as u32);
        };
        self.alter(id, add, cx);
    }

    /// Waits for the answer to a change and passes it to `then`, unless the
    /// account has changed in the meantime.
    fn ask<T: 'static>(
        &mut self,
        answer: impl Future<Output = Result<T>> + 'static,
        then: impl FnOnce(&mut Self, &Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T>> {
        let era = services(cx).era();
        self.changes += 1;
        self.open_changes += 1;
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.changes += 1;
                this.open_changes -= 1;
                if services(cx).era() == era {
                    then(this, &answer, cx);
                }
            });
            answer
        })
    }

    /// Whoever holds the lock may change the playlist.
    pub fn turn(&mut self, id: PlaylistId) -> Arc<Mutex<()>> {
        self.turns.entry(id).or_default().clone()
    }

    /// Changes to the same playlist reach the service in the order they were
    /// made.
    fn in_turn<T, F>(
        &mut self,
        id: PlaylistId,
        work: impl FnOnce(Arc<dyn Backend>) -> F + Send + 'static,
        cx: &Context<Self>,
    ) -> Answer<T>
    where
        T: 'static,
        F: Future<Output = Result<T>> + Send,
    {
        let turn = self.turn(id);
        services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                let _turn = turn.lock().await;
                work(backend).await
            })
        })
    }

    /// Changes the songs of a playlist whose page shows what it contains. The task
    /// has to be kept.
    pub fn change_songs(
        &mut self,
        id: PlaylistId,
        change: SongsChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let more = change.more();
        let is_addition = matches!(change, SongsChange::Add(_));
        if let Some(songs) = change.leaving() {
            cx.emit(LibraryEvent::Leaving(songs.to_vec()));
        }
        self.count(id, more, cx);
        self.contents.begin_change(id);
        let made = Edit::Change(change.clone());
        self.contents.apply(id, &made);
        let answer = self.in_turn(id, move |it| async move { change.make(id, &*it).await }, cx);
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            this.contents.end_change(id, answer.is_ok());
            if answer.is_err() {
                this.count(id, -more, cx);
            } else {
                this.change_kept(id, made, cx);
                if is_addition {
                    this.note_addition(id, cx);
                }
            }
            this.read_contents(cx);
        };
        self.ask(answer, then, cx)
    }

    /// Changes a playlist if this account is still signed in by then. Nothing is
    /// shown until the caller does so, who has to hold the [`turn`](Self::turn).
    pub fn change_songs_of(
        &mut self,
        user: UserId,
        id: PlaylistId,
        change: SongsChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        self.contents.begin_change(id);
        if let Some(songs) = change.leaving() {
            cx.emit(LibraryEvent::Leaving(songs.to_vec()));
        }
        let made = change.clone();
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                check_account(user, &*backend).await?;
                change.make(id, &*backend).await
            })
        });
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            this.contents.end_change(id, answer.is_ok());
            if answer.is_ok() {
                if matches!(made, SongsChange::Add(_)) {
                    this.note_addition(id, cx);
                }
                this.made(id, Edit::Change(made), cx);
            }
            this.read_contents(cx);
        };
        self.ask(answer, then, cx)
    }

    /// Makes a change of the service here as well.
    fn made(&mut self, id: PlaylistId, edit: Edit, cx: &mut Context<Self>) {
        self.contents.apply(id, &edit);
        self.change_kept(id, edit, cx);
    }

    /// Changes the cached playlist as well, so that the songs can be found before
    /// the playlist is requested again.
    fn change_kept(&self, id: PlaylistId, edit: Edit, cx: &mut Context<Self>) {
        let profile = services(cx).engine.profile();
        cx.spawn(async move |this, cx| {
            let Ok(Some(mut playlist)) = profile.cached_entries(id).await else {
                return;
            };
            let mut entries = playlist.entries.to_vec();
            edit.apply(&mut entries);
            playlist.entries = entries.into();
            if profile.cache_playlist(playlist).await.is_ok() {
                let _ = this.update(cx, |_, cx| cx.emit(LibraryEvent::Kept));
            }
        })
        .detach();
    }

    /// Replaces a song in a playlist of the account. The new one takes the same
    /// position, except among the liked songs: the service always puts new ones at
    /// the top. The page of the playlist is told about it.
    pub fn swap_song(&mut self, swap: Swap, cx: &mut Context<Self>) -> Task<Result<Swapped>> {
        let Swap {
            place, old, new, ..
        } = swap;
        let (id, is_liked) = (place.id, place.kind == PlaylistKind::Liked);
        if is_liked && self.user_id() == Some(place.user) {
            // A like that is still being sent is not in the answer of the service.
            if !swap.resumes && (self.is_liked(new) || self.is_telling(new)) {
                let detail = "the song is already liked";
                return Task::ready(Err(Error::new(ErrorKind::Duplicate, detail)));
            }
            self.liked.insert(new);
            cx.notify();
        }
        self.contents.begin_change(id);
        cx.emit(LibraryEvent::Leaving(vec![old]));
        let answer = self.in_turn(id, move |it| async move { swap.make(&*it).await }, cx);
        let then = move |this: &mut Self, answer: &Result<Swapped>, cx: &mut Context<Self>| {
            let is_done = matches!(answer, Ok(Swapped::Yes));
            if is_liked {
                let (stays, goes) = if is_done { (new, old) } else { (old, new) };
                this.liked.insert(stays);
                this.liked.remove(&goes);
                // Replaces a request from before the change, whose answer would be
                // out of date, and finds out what an unclear failure has done.
                this.asking[1] = this.ask_for_liked(cx);
                cx.notify();
            }
            match answer {
                Ok(Swapped::Yes) if swap.resumes => this.count(id, -1, cx),
                Ok(Swapped::Halfway(_)) if !swap.resumes => this.count(id, 1, cx),
                _ => {}
            }
            this.contents.end_change(id, is_done);
            if is_done {
                this.made(id, Edit::Replace { old, new }, cx);
            }
            this.read_contents(cx);
            // Even a failure can mean that the playlist was changed elsewhere.
            cx.emit(LibraryEvent::Songs(id));
        };
        self.ask(answer, then, cx)
    }

    /// Likes or unlikes those of the songs for which that is a change, one request
    /// after the other. `goes_on` is told before each how many are done, and how
    /// many there are. The hearts change with the answers.
    pub fn set_all_liked(
        &mut self,
        id: PlaylistId,
        songs: Vec<SongId>,
        liked: bool,
        goes_on: impl Fn(usize, usize, &mut App) -> bool + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<Series>> {
        let place = match self.place(id) {
            Ok(place) => place,
            Err(error) => return Task::ready(Err(error)),
        };
        let turn = self.turn(id);
        // Single hearts do not wait for their turn.
        let sent = self.likes_sent(songs.clone(), cx);
        cx.spawn(async move |this, cx| {
            sent.await;
            let _turn = turn.lock().await;
            let there = cx.update(|cx| {
                services(cx).ask(|it| {
                    let backend = it.clone();
                    Box::pin(async move { place.songs(&*backend).await })
                })
            });
            let there = there.await?;
            let known: HashSet<_> = there.iter().copied().collect();
            let is_change = |song: &SongId| known.contains(song) != liked;
            let open: Vec<_> = songs.into_iter().filter(is_change).collect();
            let _ = this.update(cx, |this, cx| this.take_liked(there, cx));

            let (mut done, mut unclear, mut trouble) = (Vec::new(), Vec::new(), None);
            // Those that the user has liked or unliked in the meantime.
            let mut others = 0;
            // Each song is added at the top, so the first one comes last.
            for (at, &song) in open.iter().rev().enumerate() {
                if at > 0 {
                    cx.background_executor().timer(PAUSE).await;
                }
                let sent = this.update(cx, |this, cx| this.likes_sent(vec![song], cx));
                if let Ok(sent) = sent {
                    sent.await;
                }
                if !cx.update(|cx| goes_on(at, open.len(), cx)) {
                    break;
                }
                let is_so = this.read_with(cx, |this, _| {
                    this.user_id() == Some(place.user) && this.is_liked(song) == liked
                });
                if is_so.unwrap_or(false) {
                    others += 1;
                    continue;
                }
                let made = cx.update(|cx| {
                    services(cx).ask(|it| {
                        let backend = it.clone();
                        Box::pin(async move {
                            match liked {
                                true => place.add(song, &*backend).await?,
                                false => place.remove(song, &*backend).await?,
                            }
                            Ok(())
                        })
                    })
                });
                if let Err(error) = made.await {
                    let is_over = stops(&error);
                    if is_unclear(&error) {
                        unclear.push(song);
                    }
                    trouble.get_or_insert(error);
                    if is_over {
                        break;
                    }
                    continue;
                }
                done.push(song);
                let _ = this.update(cx, |this, cx| {
                    if this.user_id() == Some(place.user) {
                        this.take_heart(song, liked, cx);
                        this.count(id, if liked { 1 } else { -1 }, cx);
                    }
                });
            }
            Ok(Series {
                left: open.len() - done.len() - others,
                songs: done,
                unclear,
                error: trouble,
            })
        })
    }

    /// Shows an answer of the service, unless the user has changed it since.
    fn take_heart(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        if self.telling.contains(song) {
            return;
        }
        if liked {
            self.liked.insert(song);
        } else {
            self.liked.remove(&song);
        }
        cx.notify();
    }

    /// Removes the hearts of songs that turned out not to be liked any more.
    pub fn forget_liked(&mut self, songs: &[SongId], cx: &mut Context<Self>) {
        for song in songs {
            self.take_heart(*song, false, cx);
        }
    }

    /// The playlist, if the user can change its songs.
    fn place(&self, id: PlaylistId) -> Result<Place> {
        let is_mine =
            |it: &&PlaylistSummary| matches!(it.kind, PlaylistKind::Own | PlaylistKind::Liked);
        let playlist = self.playlist(id).filter(is_mine);
        let place = playlist.zip(self.user_id()).map(|(it, user)| Place {
            user,
            id,
            kind: it.kind,
        });
        place.ok_or_else(|| Error::new(ErrorKind::NotFound, "not a playlist of the user"))
    }

    /// Call this once the service has answered what is in a playlist `now`.
    fn found(&mut self, id: PlaylistId, now: Vec<SongId>, cx: &mut Context<Self>) {
        let count = now.len() as u32;
        self.alter(id, |playlist| playlist.song_count = Some(count), cx);
        let changed = self.playlist(id).and_then(|it| it.songs_changed_at);
        self.contents.set(id, now.clone(), changed);
        self.change_kept(id, Edit::Found(now), cx);
    }

    /// Adds the songs that are not in the playlist yet. For changes from outside
    /// the page of the playlist, which is told about it.
    pub fn add_songs(
        &mut self,
        id: PlaylistId,
        songs: Vec<SongId>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Added>> {
        let place = match self.place(id) {
            Ok(place) => place,
            Err(error) => return Task::ready(Err(error)),
        };
        let there = self.songs_in(id).unwrap_or_default();
        let is_there = songs.iter().all(|song| there.contains(song));
        self.contents.begin_change(id);
        let work = move |it: Arc<dyn Backend>| async move { place.add_new(songs, &*it).await };
        let answer = self.in_turn(id, work, cx);
        let then = move |this: &mut Self, answer: &Result<Added>, cx: &mut Context<Self>| {
            let added = answer.as_ref().ok().filter(|added| added.doubt.is_none());
            let is_new = added.is_some_and(|added| !added.songs.is_empty());
            let now = added.and_then(|added| added.now.clone());
            // Unless a song was there already and this is not known here.
            let is_known = is_new || now.is_some() || added.is_some() && is_there;
            this.contents.end_change(id, is_known);
            match (now, added) {
                (Some(now), _) => this.found(id, now, cx),
                (None, Some(added)) => {
                    let change = SongsChange::Add(added.songs.clone());
                    this.count(id, change.more(), cx);
                    this.made(id, Edit::Change(change), cx);
                }
                (None, None) => {}
            }
            if is_new {
                this.note_addition(id, cx);
                this.tell_songs(id, cx);
            }
            this.read_contents(cx);
        };
        self.ask(answer, then, cx)
    }

    /// Fails unless the service has all of the songs in the playlist.
    pub fn confirm(
        &self,
        id: PlaylistId,
        songs: Vec<SongId>,
        cx: &Context<Self>,
    ) -> Task<Result<()>> {
        let place = match self.place(id) {
            Ok(place) => place,
            Err(error) => return Task::ready(Err(error)),
        };
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move { place.confirm(songs, &*backend).await })
        });
        cx.foreground_executor().spawn(answer)
    }

    fn note_addition(&mut self, id: PlaylistId, cx: &Context<Self>) {
        self.recent.retain(|&other| other != id);
        self.recent.insert(0, id);
        drop(services(cx).engine.profile().note_addition(id));
    }

    /// Removes those of the songs that are in the playlist.
    pub fn remove_songs(
        &mut self,
        id: PlaylistId,
        songs: Vec<SongId>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Removed>> {
        let place = match self.place(id) {
            Ok(place) => place,
            Err(error) => return Task::ready(Err(error)),
        };
        self.contents.begin_change(id);
        let work = move |it: Arc<dyn Backend>| async move { place.remove_known(songs, &*it).await };
        let answer = self.in_turn(id, work, cx);
        let then = move |this: &mut Self, answer: &Result<Removed>, cx: &mut Context<Self>| {
            let removed = answer.as_ref().ok().filter(|it| it.doubt.is_none());
            this.contents.end_change(id, removed.is_some());
            if let Some(Removed { songs, before, .. }) = removed {
                let gone: HashSet<_> = songs.iter().collect();
                let now = before.iter().filter(|song| !gone.contains(song));
                this.found(id, now.copied().collect(), cx);
            }
            this.read_contents(cx);
        };
        self.ask(answer, then, cx)
    }

    /// Adds removed songs again, at the places they had in `before`. Can be
    /// repeated if it fails.
    pub fn restore_songs(
        &mut self,
        id: PlaylistId,
        songs: Vec<SongId>,
        before: Vec<SongId>,
        cx: &mut Context<Self>,
    ) -> Task<Result<Vec<SongId>>> {
        let place = match self.place(id) {
            Ok(place) => place,
            Err(error) => return Task::ready(Err(error)),
        };
        self.contents.begin_change(id);
        let work =
            move |it: Arc<dyn Backend>| async move { place.restore(songs, before, &*it).await };
        let answer = self.in_turn(id, work, cx);
        let then = move |this: &mut Self, answer: &Result<Vec<SongId>>, cx: &mut Context<Self>| {
            this.contents.end_change(id, answer.is_ok());
            if let Ok(now) = answer {
                this.found(id, now.clone(), cx);
            }
            this.read_contents(cx);
        };
        self.ask(answer, then, cx)
    }

    /// Tells the page of a playlist about its new details.
    pub fn tell_edited(&self, playlist: Playlist, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::Edited(Box::new(playlist)));
    }

    /// Tells the page of a playlist, if it is open, that its songs changed.
    pub fn tell_songs(&self, id: PlaylistId, cx: &mut Context<Self>) {
        cx.emit(LibraryEvent::Songs(id));
    }

    pub fn create_playlist(
        &mut self,
        title: Arc<str>,
        private: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<PlaylistSummary>> {
        let answer = services(cx).ask(|it| it.create_playlist(NewPlaylist { title, private }));
        let then = |this: &mut Self, answer: &Result<PlaylistSummary>, cx: &mut Context<Self>| {
            let (Ok(made), Some(playlists)) = (answer, this.playlists.value_mut()) else {
                return;
            };
            // New ones go to the top of the user's own playlists.
            let at = (playlists.iter()).position(|it| it.kind != PlaylistKind::Liked);
            playlists.insert(at.unwrap_or(playlists.len()), made.clone());
            this.contents.add_empty(made);
            cx.notify();
        };
        self.ask(answer, then, cx)
    }

    pub fn delete_playlist(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let answer = services(cx).ask(|it| it.delete_playlist(id));
        let gone = self.take(id, cx);
        self.put_back_unless(answer, gone, cx)
    }

    /// Subscribes to a playlist or unsubscribes from it.
    pub fn set_subscribed(
        &mut self,
        playlist: &PlaylistSummary,
        subscribed: bool,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let id = playlist.id;
        let answer = services(cx).ask(|it| it.set_playlist_subscribed(id, subscribed));
        if !subscribed {
            let gone = self.take(id, cx);
            return self.put_back_unless(answer, gone, cx);
        }
        if let Some(playlists) = self.playlists.value_mut() {
            let is_other = |it: &PlaylistSummary| it.kind == PlaylistKind::Subscribed;
            let at = playlists.iter().position(is_other);
            let new = PlaylistSummary {
                kind: PlaylistKind::Subscribed,
                ..playlist.clone()
            };
            playlists.insert(at.unwrap_or(playlists.len()), new);
            cx.notify();
        }
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if answer.is_err() {
                this.take(id, cx);
            }
        };
        self.ask(answer, then, cx)
    }

    fn take(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Option<(usize, PlaylistSummary)> {
        let playlists = self.playlists.value_mut()?;
        let at = playlists.iter().position(|playlist| playlist.id == id)?;
        cx.notify();
        Some((at, playlists.remove(at)))
    }

    fn put_back_unless(
        &mut self,
        answer: lapis_model::Answer<()>,
        gone: Option<(usize, PlaylistSummary)>,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let then = |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if let (Err(_), Some((at, playlist)), Some(playlists)) =
                (answer, gone, this.playlists.value_mut())
            {
                playlists.insert(at.min(playlists.len()), playlist);
                cx.notify();
            }
        };
        self.ask(answer, then, cx)
    }

    pub fn edit_playlist(
        &mut self,
        id: PlaylistId,
        edit: PlaylistEdit,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let title = edit.title.clone();
        let answer = services(cx).ask(|it| it.edit_playlist(id, edit));
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if let (Ok(()), Some(title)) = (answer, title) {
                this.alter(id, |playlist| playlist.title = title, cx);
            }
        };
        self.ask(answer, then, cx)
    }

    pub fn set_cover(
        &mut self,
        id: PlaylistId,
        picture: bytes::Bytes,
        cx: &mut Context<Self>,
    ) -> Task<Result<Artwork>> {
        let answer = services(cx).ask(|it| it.set_playlist_cover(id, picture));
        let then = move |this: &mut Self, answer: &Result<Artwork>, cx: &mut Context<Self>| {
            if let Ok(artwork) = answer {
                this.alter(id, |playlist| playlist.artwork = artwork.clone(), cx);
            }
        };
        self.ask(answer, then, cx)
    }

    pub fn publish(&mut self, id: PlaylistId, cx: &mut Context<Self>) -> Task<Result<()>> {
        let answer = services(cx).ask(|it| it.publish_playlist(id));
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if answer.is_ok() {
                this.alter(id, |playlist| playlist.private = false, cx);
            }
        };
        self.ask(answer, then, cx)
    }
}
