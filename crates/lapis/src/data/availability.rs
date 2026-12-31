//! Changes in which songs of the account's own playlists can be played. Every
//! answer about songs is compared with earlier ones, see
//! [`Profile::check_songs`].

use std::rc::Rc;
use std::sync::Arc;

use gpui::{App, Context, Task};
use lapis_model::{Membership, Song, SongId, TrackEntry};
use lapis_store::{Asker, Profile, SongChange};

use crate::services::services;

pub struct SongChanges {
    /// Those the user has not dismissed, latest first.
    all: Rc<[SongChange]>,
    reading: Task<()>,
}

impl SongChanges {
    pub fn new() -> Self {
        Self {
            all: Rc::new([]),
            reading: Task::ready(()),
        }
    }

    pub fn all(&self) -> &Rc<[SongChange]> {
        &self.all
    }

    /// Reads the changes of the current account.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let changes = services(cx).engine.profile().song_changes();
        self.reading = cx.spawn(async move |this, cx| match changes.await {
            Ok(changes) => {
                let _ = this.update(cx, |this, cx| {
                    this.all = changes.into();
                    cx.notify();
                });
            }
            Err(error) => log::warn!("cannot read which songs have changed: {error}"),
        });
    }

    /// Clears the changes of the previous account and reads those of the new.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        self.all = Rc::new([]);
        cx.notify();
        self.follow(cx);
    }

    pub fn dismiss(&mut self, songs: Vec<SongId>, cx: &mut Context<Self>) {
        let stays = |change: &&SongChange| !songs.contains(&change.song);
        self.all = self.all.iter().filter(stays).cloned().collect();
        cx.notify();
        // The write completes even if the reply is dropped.
        drop(services(cx).engine.profile().dismiss_song_changes(songs));
        // A list that is still being read contains the dismissed ones.
        self.follow(cx);
    }
}

/// Starts to track the songs of one of the account's own playlists.
pub fn watch(entries: &[TrackEntry], profile: &Profile) {
    let songs = entries.iter().map(|entry| entry.song).collect();
    // The write completes even if the reply is dropped.
    drop(profile.watch_songs(songs));
}

/// Compares an answer of the service. `asked` are the requested songs, `profile`
/// belongs to the account that asked.
pub fn compare(asked: Vec<SongId>, songs: Vec<Arc<Song>>, profile: &Profile, cx: &mut App) {
    if profile.user().is_none() {
        return;
    }
    let services = services(cx);
    let by = Asker {
        is_member: (services.engine.account())
            .is_some_and(|account| account.membership != Membership::None),
        mainland: services.settings.read(cx).service.from_mainland,
    };
    let changes = services.song_changes.clone();
    let is_new = profile.check_songs(asked, songs, by);
    cx.spawn(async move |cx| match is_new.await {
        Ok(true) => changes.update(cx, SongChanges::follow),
        Ok(false) => {}
        Err(error) => log::warn!("cannot compare which songs can be played: {error}"),
    })
    .detach();
}
