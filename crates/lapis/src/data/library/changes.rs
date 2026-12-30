//! Changes to the playlists of the account. Song changes, subscriptions and
//! deletions are shown at once and reverted if the service rejects them; the
//! others are shown once it has accepted them. The caller reports errors.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_lock::Mutex;
use gpui::{Context, Task};
use lapis_model::{
    Artwork, Backend, Error, ErrorKind, LastRank, NewPlaylist, Playlist, PlaylistEdit, PlaylistId,
    PlaylistKind, PlaylistSummary, Result, SongId, TrackEntry, UserId,
};

use super::{Library, LibraryEvent};
use crate::services::services;
use crate::text::data as text;

/// A change to the songs of a playlist.
#[derive(Debug, Clone)]
pub enum SongsChange {
    /// Adds songs at the top.
    Add(Vec<SongId>),
    Remove(Vec<SongId>),
    /// Removes songs from the liked ones, one request for each.
    Unlike(Vec<SongId>),
    /// Adds removed songs again and restores the previous order of all songs.
    Restore {
        songs: Vec<SongId>,
        order: Vec<SongId>,
    },
    /// Puts all songs in a new order.
    Order(Vec<SongId>),
}

impl SongsChange {
    /// By how much the number of songs changes.
    fn more(&self) -> i64 {
        match self {
            Self::Add(songs) | Self::Restore { songs, .. } => songs.len() as i64,
            Self::Remove(songs) | Self::Unlike(songs) => -(songs.len() as i64),
            Self::Order(_) => 0,
        }
    }

    fn apply(&self, entries: &mut Vec<TrackEntry>) {
        if let Self::Add(songs) | Self::Restore { songs, .. } = self {
            let there: HashSet<SongId> = entries.iter().map(|entry| entry.song).collect();
            let new = songs.iter().filter(|song| !there.contains(song));
            let new = new.map(|&song| TrackEntry {
                song,
                added_at: None,
                last_rank: LastRank::default(),
            });
            entries.splice(0..0, new);
        }
        match self {
            Self::Add(_) => {}
            Self::Remove(songs) | Self::Unlike(songs) => {
                let gone: HashSet<&SongId> = songs.iter().collect();
                entries.retain(|entry| !gone.contains(&entry.song));
            }
            Self::Order(order) | Self::Restore { order, .. } => {
                let places: HashMap<&SongId, usize> = order.iter().zip(0..).collect();
                entries.sort_by_key(|entry| places.get(&entry.song));
            }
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
            Self::Restore { songs, order } => {
                backend.add_to_playlist(id, songs).await?;
                backend.order_playlist(id, order).await
            }
        }
    }
}

/// A song in a playlist of the account that makes room for another one.
#[derive(Debug, Clone, Copy)]
pub struct Swap {
    /// Nothing is changed any more once another account is signed in.
    pub user: UserId,
    pub playlist: PlaylistId,
    pub kind: PlaylistKind,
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

/// Fails unless this account is signed in.
pub async fn check_account(user: UserId, backend: &dyn Backend) -> Result<()> {
    let account = backend.account().await?;
    if account.is_some_and(|account| account.user.id == user) {
        return Ok(());
    }
    let detail = "another account is signed in, or none";
    Err(Error::new(ErrorKind::SignedOut, detail).with_notice(text::account_changed()))
}

/// Whether a change may have been made although it failed.
pub fn is_unclear(error: &Error) -> bool {
    use ErrorKind::*;
    matches!(error.kind, Offline | Server | Protocol | Closed)
}

impl Swap {
    /// The old song stays until the new one is in its place, so that a failure
    /// cannot lose both. After an unclear failure, the playlist is read again.
    async fn make(self, backend: &dyn Backend) -> Result<Swapped> {
        let Self { old, new, .. } = self;
        let mut there = self.songs(backend).await?;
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
            if let Err(error) = self.add(backend).await {
                if !is_unclear(&error) {
                    return Err(error);
                }
                match self.songs(backend).await {
                    Ok(now) if now.contains(&new) => {}
                    Ok(_) => return Err(error),
                    Err(_) => return Ok(Swapped::Halfway(error)),
                }
            }
            there.insert(0, new);
        }
        if self.kind != PlaylistKind::Liked {
            let mut order = there.clone();
            order.retain(|song| *song != new);
            let at = order.iter().position(|song| *song == old);
            order.insert(at.unwrap_or(0), new);
            if order != there
                && let Err(error) = self.order(&order, backend).await
            {
                let now = match is_unclear(&error) {
                    true => self.songs(backend).await.ok(),
                    false => None,
                };
                if now != Some(order) {
                    return self.take_back(error, backend).await;
                }
            }
        }
        match self.remove(old, backend).await {
            Ok(()) => Ok(Swapped::Yes),
            Err(error) => Ok(Swapped::Halfway(error)),
        }
    }

    /// Removes the new song after it could not be put in its place.
    async fn take_back(self, error: Error, backend: &dyn Backend) -> Result<Swapped> {
        match self.remove(self.new, backend).await {
            Ok(()) => Err(error),
            Err(_) => Ok(Swapped::Halfway(error)),
        }
    }

    async fn check_account(&self, backend: &dyn Backend) -> Result<()> {
        check_account(self.user, backend).await
    }

    async fn songs(&self, backend: &dyn Backend) -> Result<Vec<SongId>> {
        self.check_account(backend).await?;
        let entries = backend.playlist(self.playlist).await?.entries;
        Ok(entries.iter().map(|entry| entry.song).collect())
    }

    async fn add(&self, backend: &dyn Backend) -> Result<()> {
        self.check_account(backend).await?;
        match self.kind {
            PlaylistKind::Liked => backend.set_liked(self.new, true).await,
            _ => backend.add_to_playlist(self.playlist, vec![self.new]).await,
        }
    }

    async fn order(&self, order: &[SongId], backend: &dyn Backend) -> Result<()> {
        self.check_account(backend).await?;
        backend.order_playlist(self.playlist, order.to_vec()).await
    }

    async fn remove(&self, song: SongId, backend: &dyn Backend) -> Result<()> {
        self.check_account(backend).await?;
        let removed = match self.kind {
            PlaylistKind::Liked => backend.set_liked(song, false).await,
            _ => {
                let songs = vec![song];
                backend.remove_from_playlist(self.playlist, songs).await
            }
        };
        match removed {
            Err(error) if is_unclear(&error) => match self.songs(backend).await {
                Ok(now) if !now.contains(&song) => Ok(()),
                _ => Err(error),
            },
            removed => removed,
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

    /// Waits for the answer and passes it to `then`, unless the account has
    /// changed in the meantime.
    fn ask<T: 'static>(
        &self,
        answer: impl Future<Output = Result<T>> + 'static,
        then: impl FnOnce(&mut Self, &Result<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Task<Result<T>> {
        let era = services(cx).era();
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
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
    /// made. The task has to be kept.
    pub fn change_songs(
        &mut self,
        id: PlaylistId,
        change: SongsChange,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let more = change.more();
        self.count(id, more, cx);
        let turn = self.turn(id);
        let made = change.clone();
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                let _turn = turn.lock().await;
                change.make(id, &*backend).await
            })
        });
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if answer.is_err() {
                return this.count(id, -more, cx);
            }
            this.change_kept(id, move |entries| made.apply(entries), cx);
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
        let made = change.clone();
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                check_account(user, &*backend).await?;
                change.make(id, &*backend).await
            })
        });
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if answer.is_ok() {
                this.change_kept(id, move |entries| made.apply(entries), cx);
            }
        };
        self.ask(answer, then, cx)
    }

    /// Makes a change to the cached playlist as well, so that the songs can be
    /// found before the playlist is requested again.
    fn change_kept(
        &self,
        id: PlaylistId,
        change: impl FnOnce(&mut Vec<TrackEntry>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let profile = services(cx).engine.profile();
        cx.spawn(async move |this, cx| {
            let Ok(Some(kept)) = profile.cached_playlist(id).await else {
                return;
            };
            let mut playlist = kept.value;
            let mut entries = playlist.entries.to_vec();
            change(&mut entries);
            playlist.entries = entries.into();
            // These are in the cache already.
            playlist.songs.clear();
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
        let Swap { old, new, .. } = swap;
        let (id, is_liked) = (swap.playlist, swap.kind == PlaylistKind::Liked);
        if is_liked && self.user_id() == Some(swap.user) {
            // A like that is still being sent is not in the answer of the service.
            if !swap.resumes && (self.is_liked(new) || self.is_telling(new)) {
                let detail = "the song is already liked";
                return Task::ready(Err(Error::new(ErrorKind::Duplicate, detail)));
            }
            self.liked.insert(new);
            cx.notify();
        }
        let turn = self.turn(id);
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                let _turn = turn.lock().await;
                swap.make(&*backend).await
            })
        });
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
            if is_done {
                let replace = move |entries: &mut Vec<TrackEntry>| {
                    entries.retain(|entry| entry.song != new);
                    let old = entries.iter_mut().find(|entry| entry.song == old);
                    old.into_iter().for_each(|entry| entry.song = new);
                };
                this.change_kept(id, replace, cx);
            }
            // Even a failure can mean that the playlist was changed elsewhere.
            cx.emit(LibraryEvent::Songs(id));
        };
        self.ask(answer, then, cx)
    }

    /// Removes the hearts of songs that turned out not to be liked any more.
    pub fn forget_liked(&mut self, songs: &[SongId], cx: &mut Context<Self>) {
        for song in songs {
            if !self.telling.contains(*song) {
                self.liked.remove(song);
            }
        }
        cx.notify();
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
        &self,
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
