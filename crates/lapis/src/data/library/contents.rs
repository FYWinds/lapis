//! The songs of the user's own playlists, to show which of them already contain
//! a song. A playlist is read from the cache, or requested if it is not there or
//! has changed since. Each is requested once per change.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use gpui::{Context, Task};
use lapis_model::{
    ErrorKind, Load, Phase, Playlist, PlaylistId, PlaylistKind, PlaylistSummary, Result, SongId,
};
use lapis_store::CacheKey;

use super::changes::Edit;
use super::{Library, LibraryEvent, unchanged};
use crate::services::services;

/// The number of parallel requests, and the pause after each of them. An account
/// can have hundreds of playlists.
const LANES: usize = 2;
const PAUSE: Duration = Duration::from_millis(500);
/// How long to wait before asking for the playlists again if one was changed
/// here in the meantime.
const SETTLED: Duration = Duration::from_secs(2);
/// The playlists are asked for again if the last answer is older than this, for
/// the dialog that shows which of them contain a song, and for menus, which are
/// opened often.
const FRESH: Duration = Duration::from_secs(30);
const FRESH_FOR_MENU: Duration = Duration::from_secs(5 * 60);
/// How many of the playlists that were added to last come before the others.
const RECENT: usize = 3;

#[derive(Default)]
pub(super) struct Contents {
    /// See [`Services::era`](crate::services::Services::era).
    era: usize,
    known: HashMap<PlaylistId, Known>,
    /// The playlists that are being read, with the number of the attempt. An
    /// answer is discarded if its attempt is no longer here.
    reading: HashMap<PlaylistId, usize>,
    attempts: usize,
    /// The number of changes to a playlist that the service has not answered yet.
    /// Until then, it is unknown whether an answer includes them.
    changing: HashMap<PlaylistId, usize>,
    /// Playlists changed here since the service last answered with the playlists.
    /// Their `songs_changed_at` is outdated, and so is the cache.
    altered: HashSet<PlaylistId>,
    /// Playlists that could not be read, skipped until they are wanted again.
    missed: HashSet<PlaylistId>,
    /// Whether to request playlists that are not in the cache.
    is_wanted: bool,
    /// Read before the others.
    first: Vec<PlaylistId>,
    lanes: Vec<Task<()>>,
}

struct Known {
    /// In the order of the playlist.
    songs: Vec<SongId>,
    /// The [`songs_changed_at`](PlaylistSummary::songs_changed_at) these songs
    /// belong to.
    changed: Option<i64>,
}

impl Contents {
    /// Forgets everything if a new era has begun. A change to the name or the
    /// picture of the account does not begin one.
    pub fn follow(&mut self, era: usize) {
        if self.era != era {
            *self = Self {
                era,
                ..Self::default()
            };
        }
    }

    fn begin(&mut self, id: PlaylistId) -> usize {
        self.attempts += 1;
        self.reading.insert(id, self.attempts);
        self.attempts
    }

    /// Whether the answer of this attempt can be used.
    fn end(&mut self, id: PlaylistId, attempt: usize) -> bool {
        let is_current = self.reading.get(&id) == Some(&attempt);
        if is_current {
            self.reading.remove(&id);
        }
        is_current
    }

    /// Adds a playlist that was just created.
    pub fn add_empty(&mut self, playlist: &PlaylistSummary) {
        let known = Known {
            songs: Vec::new(),
            changed: playlist.songs_changed_at,
        };
        self.known.insert(playlist.id, known);
    }

    pub fn begin_change(&mut self, id: PlaylistId) {
        self.reading.remove(&id);
        *self.changing.entry(id).or_default() += 1;
        self.altered.insert(id);
    }

    /// Changes the songs that are known here.
    pub fn apply(&mut self, id: PlaylistId, edit: &Edit) {
        if let Some(known) = self.known.get_mut(&id) {
            edit.apply(&mut known.songs);
        }
    }

    /// Uses the songs that a change has found in a playlist.
    pub fn set(&mut self, id: PlaylistId, songs: Vec<SongId>, changed: Option<i64>) {
        // They do not include the changes that are still being made.
        if self.changing.contains_key(&id) {
            self.known.remove(&id);
        } else {
            self.known.insert(id, Known { songs, changed });
        }
    }

    /// Forgets the songs of the playlist, which are then read again, unless the
    /// result of the change `is_known`.
    pub fn end_change(&mut self, id: PlaylistId, is_known: bool) {
        if let Some(open) = self.changing.get_mut(&id) {
            *open -= 1;
            if *open == 0 {
                self.changing.remove(&id);
            }
        }
        if !is_known {
            self.known.remove(&id);
        }
    }
}

impl Library {
    /// The user's own playlists in the order to offer them: those that songs were
    /// added to last, then the others in their usual order.
    pub fn choices(&self) -> Vec<PlaylistId> {
        let is_own = |id: &&PlaylistId| {
            let playlist = self.playlist(**id);
            playlist.is_some_and(|it| it.kind == PlaylistKind::Own)
        };
        let recent = self.recent.iter().filter(is_own).take(RECENT);
        let mut all: Vec<_> = recent.copied().collect();
        let recent = all.len();
        for playlist in self.own_playlists() {
            if !all[..recent].contains(&playlist.id) {
                all.push(playlist.id);
            }
        }
        all
    }

    /// The songs of an own playlist in their order, if they are known.
    pub fn songs_in(&self, id: PlaylistId) -> Option<&[SongId]> {
        self.contents.known.get(&id).map(|known| &*known.songs)
    }

    /// Whether the songs of a playlist could not be read.
    pub fn has_missed(&self, id: PlaylistId) -> bool {
        self.contents.missed.contains(&id)
    }

    /// The user's playlists that contain a song, starting with the liked songs.
    /// Playlists that have not been read yet are missing.
    pub fn playlists_with(&self, song: SongId) -> impl Iterator<Item = &PlaylistSummary> {
        let playlists = self.playlists.value().into_iter().flatten();
        playlists.filter(move |playlist| match playlist.kind {
            PlaylistKind::Liked => self.is_liked(song),
            PlaylistKind::Own => {
                let songs = self.songs_in(playlist.id);
                songs.is_some_and(|songs| songs.contains(&song))
            }
            PlaylistKind::Subscribed | PlaylistKind::Other => false,
        })
    }

    /// Makes sure that the songs of all own playlists get known, and checks
    /// whether playlists have been changed on another device.
    pub fn want_contents(&mut self, cx: &mut Context<Self>) {
        self.contents.is_wanted = true;
        self.contents.missed.clear();
        self.read_contents(cx);
        self.check(FRESH, cx);
    }

    /// Like [`Self::want_contents`], but does not retry what has failed.
    pub fn look_over_contents(&mut self, cx: &mut Context<Self>) {
        if !self.contents.is_wanted {
            return self.want_contents(cx);
        }
        self.read_contents(cx);
        self.check(FRESH_FOR_MENU, cx);
    }

    /// Reads these playlists before the others.
    pub fn read_first(&mut self, playlists: Vec<PlaylistId>) {
        self.contents.first = playlists;
    }

    fn check(&mut self, age: Duration, cx: &mut Context<Self>) {
        let is_due = self.checked_at.is_some_and(|at| at.elapsed() >= age);
        if !is_due || *self.playlists.phase() != Phase::Ready || !self.checking.is_ready() {
            return;
        }
        self.checking = cx.spawn(async move |this, cx| {
            loop {
                let asked = this.update(cx, |this, cx| {
                    let answer = services(cx).ask(|it| it.my_playlists());
                    (answer, this.changes, services(cx).engine.profile())
                });
                let Ok((answer, changes, profile)) = asked else {
                    return;
                };
                let answer = answer.await;
                let is_done = this.update(cx, |this, cx| match answer {
                    // The answer may be older than the change.
                    Ok(_) if this.changes != changes || this.open_changes > 0 => false,
                    Ok(playlists) => {
                        this.confirmed();
                        if this.playlists.value() != Some(&playlists) {
                            drop(profile.cache(CacheKey::my_playlists(), playlists.clone()));
                            this.playlists = Load::ready(playlists);
                            cx.notify();
                        }
                        this.read_contents(cx);
                        true
                    }
                    Err(error) => {
                        log::info!("failed to check the playlists for changes: {error}");
                        true
                    }
                });
                if is_done.unwrap_or(true) {
                    return;
                }
                cx.background_executor().timer(SETTLED).await;
            }
        });
    }

    /// The next playlist whose songs are unknown or outdated.
    fn next_unread(&self) -> Option<&PlaylistSummary> {
        let contents = &self.contents;
        let first = contents.first.iter().chain(&self.recent);
        let first = first.filter_map(|&id| self.playlist(id));
        first.chain(self.own_playlists()).find(|playlist| {
            let known = contents.known.get(&playlist.id);
            playlist.kind == PlaylistKind::Own
                && known.is_none_or(|known| known.changed != playlist.songs_changed_at)
                && !contents.reading.contains_key(&playlist.id)
                && !contents.changing.contains_key(&playlist.id)
                && !contents.missed.contains(&playlist.id)
        })
    }

    /// Call when the service has answered with the playlists.
    pub(super) fn confirmed(&mut self) {
        self.checked_at = Some(Instant::now());
        self.contents.altered.clear();
    }

    pub(super) fn retry_contents(&mut self, cx: &mut Context<Self>) {
        self.contents.missed.clear();
        self.read_contents(cx);
    }

    pub(super) fn read_contents(&mut self, cx: &mut Context<Self>) {
        self.contents.lanes.retain(|lane| !lane.is_ready());
        if self.next_unread().is_none() {
            return;
        }
        while self.contents.lanes.len() < LANES {
            let lane = cx.spawn(async move |this, cx| {
                while let Ok(Some(reading)) = this.update(cx, Self::read_next) {
                    let was_asked = reading.await;
                    if was_asked {
                        cx.background_executor().timer(PAUSE).await;
                    }
                }
            });
            self.contents.lanes.push(lane);
        }
    }

    /// Returns whether the service was asked.
    fn read_next(&mut self, cx: &mut Context<Self>) -> Option<Task<bool>> {
        let playlist = self.next_unread()?;
        let (id, changed) = (playlist.id, playlist.songs_changed_at);
        let attempt = self.contents.begin(id);
        let is_altered = self.contents.altered.contains(&id);
        let profile = services(cx).engine.profile();
        Some(cx.spawn(async move |this, cx| {
            let kept = match changed {
                Some(changed) if !is_altered => unchanged(&profile, id, changed).await,
                _ => None,
            };
            let asking = this.update(cx, |this, cx| {
                if let Some(songs) = kept {
                    this.know(id, attempt, songs, changed, cx);
                } else if this.contents.is_wanted {
                    return Some(this.ask_contents(id, cx));
                } else if this.contents.end(id, attempt) {
                    this.contents.missed.insert(id);
                }
                None
            });
            let Ok(Some(asking)) = asking else {
                return false;
            };
            // The dialog shows which playlists could not be read.
            let _ = asking.await;
            true
        }))
    }

    /// Uses a playlist that was requested for something else.
    pub fn note_contents(&mut self, playlist: &Playlist, cx: &mut Context<Self>) {
        let id = playlist.summary.id;
        let known = self.playlist(id).filter(|it| it.kind == PlaylistKind::Own);
        let Some(changed) = known.map(|it| it.songs_changed_at) else {
            return;
        };
        let attempt = self.contents.begin(id);
        let songs = playlist.entries.iter().map(|entry| entry.song);
        self.know(id, attempt, songs.collect(), changed, cx);
    }

    /// Requests the songs of a playlist.
    pub(super) fn ask_contents(
        &mut self,
        id: PlaylistId,
        cx: &mut Context<Self>,
    ) -> Task<Result<()>> {
        let attempt = self.contents.begin(id);
        // Not the time in the answer. If it is later, the next check of the
        // playlists finds a change, and the songs are requested again.
        let changed = self.playlist(id).and_then(|it| it.songs_changed_at);
        let profile = services(cx).engine.profile();
        let answer = services(cx).ask(|it| it.playlist(id));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| match &answer {
                Ok(playlist) => {
                    let songs = playlist.entries.iter().map(|entry| entry.song);
                    this.know(id, attempt, songs.collect(), changed, cx);
                }
                Err(error) => {
                    if this.contents.end(id, attempt) {
                        this.contents.missed.insert(id);
                    }
                    if error.kind == ErrorKind::Offline {
                        // The others would fail as well.
                        let own: Vec<_> = this.own_playlists().map(|it| it.id).collect();
                        this.contents.missed.extend(own);
                    }
                    cx.emit(LibraryEvent::Contents);
                }
            });
            if profile.cache_playlist(answer?).await.is_ok() {
                let _ = this.update(cx, |_, cx| cx.emit(LibraryEvent::Kept));
            }
            Ok(())
        })
    }

    fn know(
        &mut self,
        id: PlaylistId,
        attempt: usize,
        songs: Vec<SongId>,
        changed: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        if self.contents.end(id, attempt) && !self.contents.changing.contains_key(&id) {
            self.contents.known.insert(id, Known { songs, changed });
            cx.emit(LibraryEvent::Contents);
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use futures_lite::future::block_on;
    use gpui::{Entity, TestAppContext};
    use lapis_model::{Catalog as _, Library as _};

    use super::*;
    use crate::made_up::{self, until, until_in_time};

    const LIST: PlaylistId = PlaylistId(2);

    /// Waits until the songs of all playlists are known.
    fn start(cx: &mut TestAppContext) -> Entity<Library> {
        let library = cx.read(|cx| services(cx).library.clone());
        until(cx, "the playlists", |cx| {
            *library.read(cx).playlists().phase() == Phase::Ready
        });
        library.update(cx, Library::want_contents);
        settle(&library, cx);
        library
    }

    /// Runs until nothing is being read, checked or waiting for the clock.
    fn settle(library: &Entity<Library>, cx: &mut TestAppContext) {
        until_in_time(cx, "the songs", SETTLED, |cx| {
            let library = library.read(cx);
            let contents = &library.contents;
            contents.reading.is_empty()
                && library.next_unread().is_none()
                && library.checking.is_ready()
                && contents.lanes.iter().all(Task::is_ready)
        });
    }

    fn there(world: &made_up::World) -> Vec<SongId> {
        let playlist = block_on(world.backend.playlist(LIST)).expect("the playlist exists");
        playlist.entries.iter().map(|entry| entry.song).collect()
    }

    /// Waits until the cache has the same songs in the same order.
    #[track_caller]
    fn until_kept(songs: &[SongId], cx: &mut TestAppContext) {
        until(cx, "the cached songs", |cx| {
            let kept = block_on(services(cx).engine.profile().cached_entries(LIST));
            let kept = kept.expect("the cache can be read").expect("it was read");
            kept.entries.iter().map(|entry| &entry.song).eq(songs)
        });
    }

    #[gpui::test]
    fn changes_made_here_and_elsewhere_are_known(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let library = start(cx);
        let [here, elsewhere] = [SongId(105_000), SongId(105_001)];
        let has = |song, cx: &mut TestAppContext| {
            library.read_with(cx, |library, _| {
                library.playlists_with(song).any(|it| it.id == LIST)
            })
        };

        // The answers to requests that began before the change do not have it.
        let adding = library.update(cx, |library, cx| {
            library.contents.known.remove(&LIST);
            library.read_contents(cx);
            library.check(Duration::ZERO, cx);
            library.add_songs(LIST, vec![here], cx)
        });
        until(cx, "the song to be added", |_| adding.is_ready());
        settle(&library, cx);
        assert!(has(here, cx));

        block_on(world.backend.add_to_playlist(LIST, vec![elsewhere])).expect("it is new");
        assert!(!has(elsewhere, cx));
        library.update(cx, |library, cx| library.check(Duration::ZERO, cx));
        until(cx, "the other song", |cx| {
            let library = library.read(cx);
            library.playlists_with(elsewhere).next().is_some()
        });
        assert!(has(here, cx));
    }

    #[gpui::test]
    fn only_new_songs_are_added(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let library = start(cx);
        let before = there(&world);
        let [new, elsewhere] = [SongId(105_000), SongId(105_001)];
        block_on(world.backend.add_to_playlist(LIST, vec![elsewhere])).expect("it is new");
        // Known to be there, not known to be there, and new. The second time, the
        // first one has not been answered yet.
        let last = SongId(105_002);
        let adding = library.update(cx, |library, cx| {
            [new, last].map(|new| library.add_songs(LIST, vec![before[3], elsewhere, new], cx))
        });
        until(cx, "the songs to be added", |_| {
            adding.iter().all(Task::is_ready)
        });
        let added = adding.map(|it| block_on(it).expect("the service accepts them").songs);
        assert_eq!(added, [[new], [last]]);
        assert_eq!(there(&world)[..3], [last, new, elsewhere]);
        let known = library.read_with(cx, |it, _| it.songs_in(LIST).map(<[_]>::to_vec));
        assert_eq!(known, Some(there(&world)));
        until_kept(&there(&world), cx);

        // Only the name or the picture of the account has changed.
        library.update(cx, |library, cx| {
            library.set_account(library.account.clone(), cx)
        });
        library.read_with(cx, |it, _| assert!(it.songs_in(LIST).is_some()));
    }

    #[gpui::test]
    fn removed_songs_go_back_to_their_places(cx: &mut TestAppContext) {
        let world = made_up::start(cx);
        let library = start(cx);
        let before = there(&world);
        let gone = vec![before[5], before[1]];
        let new = SongId(105_000);
        let removing = library.update(cx, |library, cx| {
            library.remove_songs(LIST, gone.clone(), cx)
        });
        until(cx, "the removal", |_| removing.is_ready());
        assert_eq!(block_on(removing).unwrap().before, before);
        // Not known here.
        block_on(world.backend.add_to_playlist(LIST, vec![new])).expect("it is new");
        let restoring = library.update(cx, |library, cx| {
            library.restore_songs(LIST, gone, before.clone(), cx)
        });
        until(cx, "the songs to be back", |_| restoring.is_ready());
        let expected: Vec<_> = std::iter::once(new).chain(before).collect();
        assert_eq!(there(&world), expected);
        library.read_with(cx, |it, _| assert_eq!(it.songs_in(LIST), Some(&*expected)));
        until_kept(&expected, cx);
    }
}
