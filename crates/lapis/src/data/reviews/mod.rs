//! Reviews of playlists: what the user has decided about their songs, and the
//! changes that follow from it. The decisions are saved at once, but only applied
//! after the user has seen all of them. Belongs to the account, not to a page, so
//! that changes are applied to the end when the user leaves the page.

mod apply;
#[cfg(all(test, feature = "devtools"))]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{App, AppContext as _, Context, Entity, SharedString, WeakEntity};
use lapis_model::{Phase, Playlist, PlaylistId, PlaylistKind, SongId, TrackEntry, UserId};
use lapis_store::{Profile, Verdict};

use self::apply::Applying;
pub use self::apply::Progress;
use super::asked::Asked;
use crate::services::services;

/// The reviews of the current account that are in use.
#[derive(Default)]
pub struct Reviews {
    all: HashMap<PlaylistId, WeakEntity<Review>>,
    /// Those with changes that are being applied, or that have failed. The others
    /// exist as long as there is a page for them.
    kept: HashMap<PlaylistId, Entity<Review>>,
}

impl Reviews {
    /// Must be called when another account is signed in.
    pub fn clear(&mut self) {
        self.all.clear();
        self.kept.clear();
    }
}

/// The review of a playlist, which is loaded if necessary.
pub fn review(id: PlaylistId, cx: &mut App) -> Entity<Review> {
    let reviews = services(cx).reviews.clone();
    let known = reviews.read(cx).all.get(&id).and_then(WeakEntity::upgrade);
    if let Some(review) = known {
        let asked = review.read(cx).asked.clone();
        asked.update(cx, |asked, cx| asked.again(cx));
        return review;
    }
    let review = cx.new(|cx| Review::new(id, cx));
    let weak = review.downgrade();
    reviews.update(cx, |reviews, _| reviews.all.insert(id, weak));
    review
}

pub struct Review {
    id: PlaylistId,
    /// The account whose playlist it is.
    user: Option<UserId>,
    profile: Profile,
    asked: Entity<Asked<Arc<Playlist>>>,
    playlist: Option<Arc<Playlist>>,
    entries: Arc<[TrackEntry]>,
    /// `None` until they are loaded.
    verdicts: Option<HashMap<SongId, Verdict>>,
    /// Number of songs without a verdict.
    left: usize,
    applying: Option<Applying>,
    /// Why changes could not be applied.
    failed: HashMap<SongId, SharedString>,
    /// Number of changes applied by the last run.
    applied: usize,
    /// Whether the changes are on screen. Otherwise a toast shows the result of
    /// applying them.
    pub is_shown: bool,
}

impl Review {
    fn new(id: PlaylistId, cx: &mut Context<Self>) -> Self {
        let library = services(cx).library.clone();
        cx.observe(&library, |this, _, cx| {
            if this.is_liked() {
                this.take_entries(cx);
                cx.notify();
            }
        })
        .detach();
        let asked = cx.new(|cx| Asked::playlist(id, cx));
        cx.observe(&asked, |this, _, cx| this.look(cx)).detach();
        let profile = services(cx).engine.profile();
        let verdicts = profile.verdicts(id);
        cx.spawn(async move |this, cx| {
            let verdicts = verdicts.await.unwrap_or_else(|error| {
                log::error!("failed to load the review of a playlist: {error}");
                HashMap::new()
            });
            let _ = this.update(cx, |this, cx| {
                this.verdicts = Some(verdicts);
                this.look(cx);
            });
        })
        .detach();
        Self {
            id,
            user: profile.user(),
            profile,
            asked,
            playlist: None,
            entries: Arc::new([]),
            verdicts: None,
            left: 0,
            applying: None,
            failed: HashMap::new(),
            applied: 0,
            is_shown: false,
        }
    }

    /// Called when the playlist or the verdicts have been loaded.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let asked = self.asked.read(cx);
        let is_new = *asked.load().phase() == Phase::Ready;
        let Some(playlist) = asked.value().cloned() else {
            return;
        };
        if is_new && let Some(verdicts) = &mut self.verdicts {
            // Songs may have been removed elsewhere. They can still be added to
            // another playlist.
            let here: HashSet<_> = playlist.entries.iter().map(|entry| entry.song).collect();
            let is_over = |song: &SongId, verdict: &mut Verdict| {
                !here.contains(song) && !matches!(verdict, Verdict::Add(_))
            };
            let gone = verdicts.extract_if(is_over).map(|(song, _)| (song, None));
            let gone: Vec<_> = gone.collect();
            if !gone.is_empty() {
                drop(self.profile.save_verdicts(self.id, gone));
            }
        }
        let is_same = (self.playlist.as_ref()).is_some_and(|old| Arc::ptr_eq(old, &playlist));
        if !is_same {
            let songs = services(cx).songs.clone();
            songs.update(cx, |songs, cx| songs.add(playlist.songs.clone(), cx));
            self.playlist = Some(playlist);
        }
        self.take_entries(cx);
    }

    /// Takes the songs from the playlist, without those that are not liked any
    /// more. Their playlist is not reloaded when that changes.
    fn take_entries(&mut self, cx: &App) {
        let Some(playlist) = &self.playlist else {
            return;
        };
        let library = services(cx).library.read(cx);
        // Empty until it is loaded.
        let knows_hearts = self.is_liked() && library.liked().next().is_some();
        let removed = self.applying.as_ref().map(|applying| &applying.removed);
        let is_here = |entry: &TrackEntry| {
            (!knows_hearts || library.is_liked(entry.song))
                && !removed.is_some_and(|removed| removed.contains(&entry.song))
        };
        let entries = &playlist.entries;
        self.entries = if entries.iter().all(is_here) {
            entries.clone()
        } else {
            entries.iter().copied().filter(is_here).collect()
        };
        self.count();
    }

    fn count(&mut self) {
        let left = self.entries.iter();
        self.left = left.filter(|it| self.verdict(it.song).is_none()).count();
    }

    // What the page shows.

    pub fn asked(&self) -> &Entity<Asked<Arc<Playlist>>> {
        &self.asked
    }

    /// `None` until everything is loaded.
    pub fn playlist(&self) -> Option<&Arc<Playlist>> {
        self.playlist.as_ref().filter(|_| self.verdicts.is_some())
    }

    pub fn is_liked(&self) -> bool {
        let kind = self.playlist.as_ref().map(|playlist| playlist.summary.kind);
        kind == Some(PlaylistKind::Liked)
    }

    pub fn entries(&self) -> &[TrackEntry] {
        &self.entries
    }

    /// Number of songs without a verdict.
    pub fn left(&self) -> usize {
        self.left
    }

    pub fn verdict(&self, song: SongId) -> Option<Verdict> {
        self.verdicts.as_ref()?.get(&song).copied()
    }

    /// The verdicts that have not been applied yet: first the songs that are
    /// removed, then those that are added to each playlist.
    pub fn changes(&self) -> Vec<(SongId, Verdict)> {
        let is_change = |verdict: &Verdict| *verdict != Verdict::Keep;
        let songs = self.entries.iter().map(|entry| entry.song);
        let decided = songs.filter_map(|song| Some((song, self.verdict(song)?)));
        let mut changes: Vec<_> = decided.filter(|(_, verdict)| is_change(verdict)).collect();
        let verdicts = self.verdicts.iter().flatten();
        let adds = verdicts.filter(|(_, verdict)| matches!(verdict, Verdict::Add(_)));
        if adds.clone().count() > 0 {
            // Some of these songs may not be in this playlist any more.
            let here: HashSet<_> = changes.iter().map(|(song, _)| *song).collect();
            let mut others: Vec<_> = adds
                .filter(|(song, _)| !here.contains(song))
                .map(|(song, verdict)| (*song, *verdict))
                .collect();
            others.sort_by_key(|(song, _)| song.0);
            changes.append(&mut others);
        }
        changes.sort_by_key(|(_, verdict)| match verdict {
            Verdict::Add(target) => target.0,
            _ => 0,
        });
        changes
    }

    /// Why the change of a song could not be applied.
    pub fn failure(&self, song: SongId) -> Option<&SharedString> {
        self.failed.get(&song)
    }

    pub fn failures(&self) -> usize {
        self.failed.len()
    }

    /// Number of changes applied by the last run.
    pub fn applied(&self) -> usize {
        self.applied
    }

    pub fn forget_result(&mut self) {
        if self.applying.is_none() {
            self.applied = 0;
        }
    }

    // Decisions.

    /// Changes the verdict about songs, unless a change is just being sent.
    pub fn decide(&mut self, songs: &[SongId], verdict: Verdict, cx: &mut Context<Self>) {
        let mut open = songs.to_vec();
        if let Some(applying) = &mut self.applying {
            open.retain(|song| !applying.sending.contains(song));
            for song in &open {
                applying.confirmed.remove(song);
            }
        }
        for song in &open {
            self.failed.remove(song);
        }
        self.save(&open, Some(verdict));
        self.release(cx);
        cx.notify();
    }

    /// Forgets all verdicts, once there are no changes left.
    pub fn restart(&mut self, cx: &mut Context<Self>) {
        drop(self.profile.clear_verdicts(self.id));
        self.verdicts = Some(HashMap::new());
        self.count();
        cx.notify();
    }

    /// Saves the same verdict for songs. `None` removes it.
    fn save(&mut self, songs: &[SongId], verdict: Option<Verdict>) {
        let Some(verdicts) = &mut self.verdicts else {
            return;
        };
        for song in songs {
            match verdict {
                Some(verdict) => verdicts.insert(*song, verdict),
                None => verdicts.remove(song),
            };
        }
        let changes = songs.iter().map(|song| (*song, verdict)).collect();
        // The write completes even if the reply is dropped.
        drop(self.profile.save_verdicts(self.id, changes));
        self.count();
    }

    /// Keeps the review even if there is no page for it, while that is necessary.
    fn release(&self, cx: &mut Context<Self>) {
        let (id, this) = (self.id, cx.entity());
        let is_needed = self.applying.is_some() || !self.failed.is_empty();
        let reviews = services(cx).reviews.clone();
        reviews.update(cx, |reviews, _| {
            if is_needed {
                reviews.kept.insert(id, this);
            } else {
                reviews.kept.remove(&id);
            }
        });
    }
}

#[cfg(all(test, feature = "devtools"))]
impl Review {
    /// Saves verdicts without any of the checks.
    pub fn set(&mut self, songs: &[SongId], verdict: Verdict, cx: &mut Context<Self>) {
        self.save(songs, Some(verdict));
        cx.notify();
    }
}
