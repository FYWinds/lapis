//! Applying the decisions to the playlists, with a pause between requests so
//! that the service does not reject a long series of them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use gpui::{AsyncApp, Context, SharedString, WeakEntity};
use lapis_model::{Backend, Error, ErrorKind, PlaylistId, Result, SongId, UserId};
use lapis_store::Verdict;
use lapis_ui::{IconName, Toast, ToastTone, toast};

use super::Review;
use crate::data::library::{SongsChange, check_account, is_unclear};
use crate::services::services;
use crate::shell::{navigator, route::Route};
use crate::text::{common, review as text};
use crate::words;

/// Songs per request, for requests that take several.
const TOGETHER: usize = 100;
const PAUSE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 800 });

pub(super) struct Applying {
    /// What the user has confirmed and is still to be done. Changing the verdict
    /// about a song removes it from here.
    pub confirmed: HashMap<SongId, Verdict>,
    /// The songs in the current request.
    pub sending: Vec<SongId>,
    pub removed: HashSet<SongId>,
    done: usize,
    /// Set by the user. Nothing is sent after that.
    is_stopping: bool,
    era: usize,
    /// The playlists that songs were added to.
    filled: HashSet<PlaylistId>,
}

/// How far the changes have been applied.
pub struct Progress {
    pub done: usize,
    pub all: usize,
    pub is_stopping: bool,
}

/// The reasons why the requests after a failed one would fail as well.
fn stops(error: &Error) -> bool {
    use ErrorKind::*;
    matches!(
        error.kind,
        Offline | SignedOut | Verification | PhoneNeeded | Limit | Closed
    )
}

impl Review {
    pub fn progress(&self) -> Option<Progress> {
        let applying = self.applying.as_ref()?;
        Some(Progress {
            done: applying.done,
            all: applying.done + applying.confirmed.len(),
            is_stopping: applying.is_stopping,
        })
    }

    /// Applies all changes there are now.
    pub fn apply(&mut self, cx: &mut Context<Self>) {
        let confirmed: HashMap<_, _> = self.changes().into_iter().collect();
        let Some(user) = self.user.filter(|_| !confirmed.is_empty()) else {
            return;
        };
        if self.applying.is_some() {
            return;
        }
        let era = services(cx).era();
        self.failed.clear();
        self.applied = 0;
        self.applying = Some(Applying {
            confirmed,
            sending: Vec::new(),
            removed: HashSet::new(),
            done: 0,
            is_stopping: false,
            era,
            filled: HashSet::new(),
        });
        self.release(cx);
        cx.notify();
        let run = Run {
            review: cx.entity().downgrade(),
            user,
            has_asked: false,
        };
        cx.spawn(async move |this, cx| {
            run.all(cx).await;
            let _ = this.update(cx, Self::finish);
        })
        .detach();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(applying) = &mut self.applying {
            applying.is_stopping = true;
            cx.notify();
        }
    }

    /// Whether another request may be sent.
    fn goes_on(&self, cx: &Context<Self>) -> bool {
        let era = services(cx).era();
        let applying = self.applying.as_ref();
        applying.is_some_and(|it| !it.is_stopping && it.era == era)
    }

    /// The playlist to change next, and how.
    fn next_playlist(&self) -> Option<(PlaylistId, Verdict)> {
        let confirmed = &self.applying.as_ref()?.confirmed;
        let changes = self.changes();
        let mut open = changes
            .iter()
            .filter(|(song, _)| confirmed.contains_key(song));
        let (_, verdict) = open.next_back()?;
        // Songs are added first.
        Some(match verdict {
            Verdict::Add(target) => (*target, *verdict),
            _ => (self.id, *verdict),
        })
    }

    /// The songs that still have to be changed like this.
    fn open(&self, wanted: Verdict) -> Vec<SongId> {
        let Some(applying) = &self.applying else {
            return Vec::new();
        };
        let changes = self.changes().into_iter();
        let is_open = |(song, verdict): &(SongId, Verdict)| {
            *verdict == wanted && applying.confirmed.contains_key(song)
        };
        changes.filter(is_open).map(|(song, _)| song).collect()
    }

    /// Decides which songs go into the next request.
    fn begin_request(&mut self, verdict: Verdict) -> Vec<SongId> {
        let is_heart = verdict == Verdict::Remove && self.is_liked();
        let open = self.open(verdict);
        // Songs are added at the top of a playlist, so the last ones come first.
        let from = open
            .len()
            .saturating_sub(if is_heart { 1 } else { TOGETHER });
        let songs = open[from..].to_vec();
        if let Some(applying) = &mut self.applying {
            applying.sending.clone_from(&songs);
        }
        songs
    }

    /// Records that songs have been changed. `is_ours` is false if they already
    /// were before.
    fn succeeded(
        &mut self,
        songs: &[SongId],
        verdict: Verdict,
        is_ours: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(applying) = &mut self.applying else {
            return;
        };
        applying.finish(songs);
        self.applied += songs.len();
        let count = songs.len() as i64;
        let (playlist, more) = match verdict {
            Verdict::Add(target) => {
                applying.filled.insert(target);
                let here: HashSet<_> = self.entries.iter().map(|entry| entry.song).collect();
                let (stay, gone): (Vec<_>, Vec<_>) =
                    songs.iter().partition(|song| here.contains(song));
                self.save(&stay, Some(Verdict::Keep));
                self.save(&gone, None);
                (target, count)
            }
            _ => {
                applying.removed.extend(songs);
                self.save(songs, None);
                let library = services(cx).library.clone();
                if self.is_liked() {
                    library.update(cx, |library, cx| library.forget_liked(songs, cx));
                }
                self.take_entries(cx);
                (self.id, -count)
            }
        };
        if is_ours {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| library.count(playlist, more, cx));
        }
        cx.notify();
    }

    fn have_failed(&mut self, songs: &[SongId], error: &Error, cx: &mut Context<Self>) {
        if let Some(applying) = &mut self.applying {
            applying.finish(songs);
        }
        let why = words::trouble(error);
        (self.failed).extend(songs.iter().map(|song| (*song, why.clone())));
        cx.notify();
    }

    fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(applying) = self.applying.take() else {
            return;
        };
        cx.notify();
        if services(cx).era() != applying.era {
            return;
        }
        self.release(cx);
        let removed = applying.removed;
        if !removed.is_empty() {
            self.asked.update(cx, |asked, cx| {
                let leave_out = |playlist: &mut Arc<lapis_model::Playlist>| {
                    let entries = playlist.entries.iter();
                    let left = entries.filter(|entry| !removed.contains(&entry.song));
                    let left = left.copied().collect();
                    Arc::make_mut(playlist).entries = left;
                };
                asked.change(leave_out, cx);
            });
            self.look(cx);
        }
        // Pages may show these playlists.
        let own = (!removed.is_empty()).then_some(self.id);
        let library = services(cx).library.clone();
        library.update(cx, |library, cx| {
            for id in own.into_iter().chain(applying.filled) {
                library.tell_songs(id, cx);
            }
        });
        if !self.is_shown && !applying.is_stopping {
            self.tell_result(cx);
        }
    }

    fn tell_result(&self, cx: &mut Context<Self>) {
        let failed = self.failed.len();
        let title = self.playlist.as_ref().map(|it| it.summary.title.clone());
        let said = if failed == 0 {
            Toast::new(text::applied(self.applied)).icon(IconName::CircleCheck)
        } else {
            let review = Route::Review(self.id);
            Toast::new(text::failed(failed))
                .tone(ToastTone::Error)
                .action(common::see(), move |_, cx| navigator::go(review, cx))
        };
        let title = title.map_or_else(SharedString::default, SharedString::from);
        toast(cx, said.description(title));
    }
}

impl Applying {
    fn finish(&mut self, songs: &[SongId]) {
        self.sending.clear();
        for song in songs {
            self.confirmed.remove(song);
        }
        self.done += songs.len();
    }
}

struct Run {
    review: WeakEntity<Review>,
    /// The changes are only for this account.
    user: UserId,
    has_asked: bool,
}

/// The methods return `None` if nothing more may be sent.
impl Run {
    async fn all(mut self, cx: &mut AsyncApp) -> Option<()> {
        while let Some((id, verdict)) = self.with(cx, |review, _| review.next_playlist())? {
            self.change(id, verdict, cx).await?;
        }
        Some(())
    }

    fn with<T>(
        &self,
        cx: &mut AsyncApp,
        work: impl FnOnce(&mut Review, &mut Context<Review>) -> T,
    ) -> Option<T> {
        self.review.update(cx, work).ok()
    }

    /// Adds songs to a playlist or removes them from it. Reads it first, because
    /// some may be there already, or gone.
    async fn change(&mut self, id: PlaylistId, verdict: Verdict, cx: &mut AsyncApp) -> Option<()> {
        let mut there = match self.read(id, verdict, cx).await? {
            Ok(there) => there,
            Err(error) => {
                let open = self.with(cx, |review, _| review.open(verdict))?;
                return self.fail(&open, &error, cx);
            }
        };
        let is_done = |song: &SongId, there: &HashSet<SongId>| {
            there.contains(song) != (verdict == Verdict::Remove)
        };
        let mut was_duplicate = false;
        loop {
            self.with(cx, |review, cx| {
                let mut done = review.open(verdict);
                done.retain(|song| is_done(song, &there));
                if !done.is_empty() {
                    review.succeeded(&done, verdict, false, cx);
                }
            })?;
            if self.with(cx, |review, _| review.open(verdict).is_empty())? {
                return Some(());
            }
            self.pause(cx).await?;
            // Another long series may be changing the playlist.
            let turn = cx.update(|cx| {
                let library = services(cx).library.clone();
                library.update(cx, |library, _| library.turn(id))
            });
            let _turn = turn.lock().await;
            if !self.with(cx, |review, cx| review.goes_on(cx))? {
                return None;
            }
            // The user may have changed their mind until now.
            let songs = self.with(cx, |review, _| review.begin_request(verdict))?;
            if songs.is_empty() {
                return Some(());
            }
            let Err(error) = self.send(id, verdict, songs.clone(), cx).await else {
                self.with(cx, |review, cx| review.succeeded(&songs, verdict, true, cx))?;
                was_duplicate = false;
                continue;
            };
            let is_duplicate = error.kind == ErrorKind::Duplicate;
            if !is_unclear(&error) && !is_duplicate || is_duplicate && was_duplicate {
                self.fail(&songs, &error, cx)?;
                continue;
            }
            let Ok(now) = self.read(id, verdict, cx).await? else {
                self.fail(&songs, &error, cx)?;
                continue;
            };
            there = now;
            let (done, open): (Vec<_>, Vec<_>) =
                songs.iter().partition(|song| is_done(song, &there));
            // The service rejects all songs if some of them are there already.
            // Those are left out then.
            was_duplicate = is_duplicate;
            self.with(cx, |review, cx| {
                review.succeeded(&done, verdict, !is_duplicate, cx);
            })?;
            if !is_duplicate && !open.is_empty() {
                self.fail(&open, &error, cx)?;
            }
        }
    }

    fn fail(&self, songs: &[SongId], error: &Error, cx: &mut AsyncApp) -> Option<()> {
        self.with(cx, |review, cx| review.have_failed(songs, error, cx))?;
        (!stops(error)).then_some(())
    }

    /// The songs that are in a playlist now.
    async fn read(
        &mut self,
        id: PlaylistId,
        verdict: Verdict,
        cx: &mut AsyncApp,
    ) -> Option<Result<HashSet<SongId>>> {
        self.pause(cx).await?;
        let is_heart = self.is_heart(verdict, cx)?;
        let user = self.user;
        let read = cx.update(|cx| {
            services(cx).ask(|it| {
                let backend = it.clone();
                Box::pin(async move { songs_in(id, is_heart, user, &*backend).await })
            })
        });
        Some(read.await)
    }

    /// Whether the change is made by unliking the songs.
    fn is_heart(&self, verdict: Verdict, cx: &mut AsyncApp) -> Option<bool> {
        self.with(cx, |review, _| {
            verdict == Verdict::Remove && review.is_liked()
        })
    }

    async fn send(
        &self,
        id: PlaylistId,
        verdict: Verdict,
        songs: Vec<SongId>,
        cx: &mut AsyncApp,
    ) -> Result<()> {
        let is_heart = self.is_heart(verdict, cx) == Some(true);
        let change = match verdict {
            Verdict::Remove if is_heart => SongsChange::Unlike(songs),
            Verdict::Remove => SongsChange::Remove(songs),
            _ => SongsChange::Add(songs),
        };
        let user = self.user;
        let answer = cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| {
                library.change_songs_of(user, id, change, cx)
            })
        });
        answer.await
    }

    /// Waits before each request except the first.
    async fn pause(&mut self, cx: &mut AsyncApp) -> Option<()> {
        if std::mem::replace(&mut self.has_asked, true) {
            cx.background_executor().timer(PAUSE).await;
        }
        let goes_on = self.with(cx, |review, cx| review.goes_on(cx))?;
        goes_on.then_some(())
    }
}

async fn songs_in(
    id: PlaylistId,
    is_liked: bool,
    user: UserId,
    backend: &dyn Backend,
) -> Result<HashSet<SongId>> {
    check_account(user, backend).await?;
    if is_liked {
        return Ok(backend.liked_songs().await?.into_iter().collect());
    }
    let entries = backend.playlist(id).await?.entries;
    Ok(entries.iter().map(|entry| entry.song).collect())
}
