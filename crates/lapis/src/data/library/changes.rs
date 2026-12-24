//! Changes to the playlists of the account. Song changes, subscriptions and
//! deletions are shown at once and reverted if the service rejects them; the
//! others are shown once it has accepted them. The caller reports errors.

use std::sync::Arc;

use gpui::{Context, Task};
use lapis_model::{
    Artwork, Backend, NewPlaylist, Playlist, PlaylistEdit, PlaylistId, PlaylistKind,
    PlaylistSummary, Result, SongId,
};

use super::{Library, LibraryEvent};
use crate::services::services;

/// A change to the songs of a playlist.
#[derive(Debug, Clone)]
pub enum SongsChange {
    /// Adds songs at the top.
    Add(Vec<SongId>),
    Remove(Vec<SongId>),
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
            Self::Remove(songs) => -(songs.len() as i64),
            Self::Order(_) => 0,
        }
    }

    async fn make(self, id: PlaylistId, backend: &dyn Backend) -> Result<()> {
        match self {
            Self::Add(songs) => backend.add_to_playlist(id, songs).await,
            Self::Remove(songs) => backend.remove_from_playlist(id, songs).await,
            Self::Order(order) => backend.order_playlist(id, order).await,
            Self::Restore { songs, order } => {
                backend.add_to_playlist(id, songs).await?;
                backend.order_playlist(id, order).await
            }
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

    fn count(&mut self, id: PlaylistId, more: i64, cx: &mut Context<Self>) {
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
        let turn = self.turns.entry(id).or_default().clone();
        let answer = services(cx).ask(|it| {
            let backend = it.clone();
            Box::pin(async move {
                let _turn = turn.lock().await;
                change.make(id, &*backend).await
            })
        });
        let then = move |this: &mut Self, answer: &Result<()>, cx: &mut Context<Self>| {
            if answer.is_err() {
                this.count(id, -more, cx);
            }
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
