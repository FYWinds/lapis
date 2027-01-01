use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_lock::Mutex;
use gpui::{App, Context, EventEmitter, Task};
use lapis_model::{
    Account, Answer, Error, ErrorKind, Load, Playlist, PlaylistId, PlaylistKind, PlaylistSummary,
    SongId, Track, UserId,
};
use lapis_store::{CacheKey, Cached, Profile};
use lapis_ui::toast;

use crate::data::asked::or_kept;
use crate::data::switch::{self, LikeRefused, Switch, Telling};
use crate::text::data as text;
use crate::{services::services, words};

mod changes;
mod contents;
mod place;

pub use changes::{SongsChange, Swap, Swapped};
use contents::Contents;
pub use place::{Added, PAUSE, Place, Removed, Series, account_changed, is_unclear, stops};

/// Likes that fail within this time are reported to the user only once.
const TOGETHER: Duration = Duration::from_millis(1500);

/// The account with its playlists and liked songs.
pub struct Library {
    /// `None` while signed out.
    account: Option<Account>,
    /// The current user, or the last one after signing out.
    last: Option<UserId>,
    /// When the service last confirmed who is signed in and what they may do.
    seen_at: Option<i64>,
    /// In the order of the service: liked songs, own playlists, subscribed ones.
    playlists: Load<Vec<PlaylistSummary>>,
    /// Includes changes the service has not confirmed yet.
    liked: HashSet<SongId>,
    telling: Telling<SongId>,
    /// The running requests; starting a new one cancels the old one.
    asking: [Task<()>; 2],
    /// Makes changes to the same playlist wait for each other.
    turns: HashMap<PlaylistId, Arc<Mutex<()>>>,
    contents: Contents,
    /// The playlists that songs were added to, latest first.
    recent: Vec<PlaylistId>,
    /// When the service last answered with the playlists.
    checked_at: Option<Instant>,
    checking: Task<()>,
    /// Counts how often a change to the playlists was sent or answered, and those
    /// without an answer.
    changes: usize,
    open_changes: usize,
    complained: Option<Instant>,
}

/// Changes that a page cannot detect from the library alone.
pub enum LibraryEvent {
    /// The songs of a playlist were changed from outside its page.
    Songs(PlaylistId),
    /// The songs of a playlist were written to the cache.
    Kept,
    /// It has become known which songs some of the playlists contain, or that
    /// this cannot be loaded.
    Contents,
    /// The user removes these songs from a playlist or unlikes them. This does not
    /// include undoing an addition.
    Leaving(Vec<SongId>),
    /// The user undoes an addition of these songs, which has this number. Later
    /// changes have a higher one.
    TakenBack(Vec<SongId>, u64),
    /// The service refused to unlike a song.
    StillLiked(SongId),
    /// The user edited the details of a playlist.
    Edited(Box<Playlist>),
}

impl EventEmitter<LibraryEvent> for Library {}
impl EventEmitter<LikeRefused> for Library {}

/// The songs of a cached playlist, if they have not changed since.
async fn unchanged(profile: &Profile, id: PlaylistId, changed: i64) -> Option<Vec<SongId>> {
    let kept = profile.cached_entries(id).await.ok()??;
    let is_same = kept.summary.songs_changed_at == Some(changed);
    is_same.then(|| kept.entries.iter().map(|entry| entry.song).collect())
}

fn nothing() -> [Task<()>; 2] {
    [Task::ready(()), Task::ready(())]
}

impl Library {
    pub fn new(account: Option<Account>) -> Self {
        Self {
            last: account.as_ref().map(|account| account.user.id),
            account,
            seen_at: None,
            playlists: Load::default(),
            liked: HashSet::new(),
            telling: Telling::default(),
            asking: nothing(),
            turns: HashMap::new(),
            contents: Contents::default(),
            recent: Vec::new(),
            checked_at: None,
            checking: Task::ready(()),
            changes: 0,
            open_changes: 0,
            complained: None,
        }
    }

    /// A library that is already fully loaded.
    pub fn given(
        account: Account,
        playlists: Vec<PlaylistSummary>,
        liked: impl IntoIterator<Item = SongId>,
    ) -> Self {
        Self {
            playlists: Load::ready(playlists),
            liked: liked.into_iter().collect(),
            ..Self::new(Some(account))
        }
    }

    pub fn user(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    pub fn user_id(&self) -> Option<UserId> {
        self.user().map(|account| account.user.id)
    }

    /// Whether this is the current user, or the last one while signed out.
    pub fn is_own(&self, user: UserId) -> bool {
        self.last == Some(user)
    }

    pub fn seen_at(&self) -> Option<i64> {
        self.seen_at
    }

    pub fn set_seen_at(&mut self, at: Option<i64>, cx: &mut Context<Self>) {
        self.seen_at = at;
        cx.notify();
    }

    pub fn playlists(&self) -> &Load<Vec<PlaylistSummary>> {
        &self.playlists
    }

    /// The songs the account likes, in no particular order.
    pub fn liked(&self) -> impl Iterator<Item = SongId> {
        self.liked.iter().copied()
    }

    pub fn is_liked(&self, song: SongId) -> bool {
        self.liked.contains(&song)
    }

    pub fn set_account(&mut self, account: Option<Account>, cx: &mut Context<Self>) {
        if self.user_id() != account.as_ref().map(|account| account.user.id) {
            self.playlists.clear();
            self.liked.clear();
            self.telling.clear();
            self.recent.clear();
            self.checked_at = None;
            self.checking = Task::ready(());
            self.seen_at = None;
        }
        // The answers to requests from an earlier era do not get here.
        self.contents.follow(services(cx).era());
        self.account = account;
        self.last = self.user_id().or(self.last);
        cx.notify();
    }

    /// Requests all data of the account.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.asking = nothing();
        if self.account.is_none() {
            return;
        }
        self.playlists.begin();
        cx.notify();
        let playlists = services(cx).ask(|it| it.my_playlists());
        let profile = services(cx).engine.profile();
        let known = self.playlists.value().is_some();
        let kept = (!known).then(|| profile.cached(CacheKey::my_playlists()));
        let additions = profile.additions();
        let asking = cx.spawn(async move |this, cx| {
            if let Ok(additions) = additions.await {
                let _ = this.update(cx, |this, _| this.recent = additions);
            }
            let playlists = or_kept(kept, playlists, |kept| {
                let _ = this.update(cx, |this, cx| {
                    this.playlists = Load::kept(kept.value);
                    cx.notify();
                });
            });
            let playlists = playlists.await;
            if let Ok(playlists) = &playlists {
                drop(profile.cache(CacheKey::my_playlists(), playlists.clone()));
            }
            let liked = playlists.as_ref().ok().and_then(|all| {
                let liked = all.iter().find(|it| it.kind == PlaylistKind::Liked)?;
                Some((liked.id, liked.songs_changed_at?))
            });
            let _ = this.update(cx, |this, cx| {
                if playlists.is_ok() {
                    this.confirmed();
                }
                this.playlists.finish(playlists);
                this.retry_contents(cx);
                cx.notify();
            });
            let known = match liked {
                Some((id, changed)) => unchanged(&profile, id, changed).await,
                None => None,
            };
            let _ = this.update(cx, |this, cx| match known {
                Some(songs) => {
                    drop(profile.cache(CacheKey::liked_songs(), songs.clone()));
                    this.take_liked(songs, cx);
                }
                None => this.asking[1] = this.ask_for_liked(cx),
            });
        });
        self.asking = [asking, self.recall_liked(cx)];
    }

    /// Shows the liked songs cached by the last run.
    fn recall_liked(&self, cx: &mut Context<Self>) -> Task<()> {
        if !self.liked.is_empty() {
            return Task::ready(());
        }
        let kept = services(cx)
            .engine
            .profile()
            .cached(CacheKey::liked_songs());
        cx.spawn(async move |this, cx| {
            if let Ok(Some(kept)) = kept.await {
                let _ = this.update(cx, |this, cx| this.take_liked(kept.value, cx));
            }
        })
    }

    fn ask_for_liked(&self, cx: &mut Context<Self>) -> Task<()> {
        let liked = services(cx).ask(|it| it.liked_songs());
        let profile = services(cx).engine.profile();
        let kept = (self.liked.is_empty()).then(|| profile.cached(CacheKey::liked_songs()));
        cx.spawn(async move |this, cx| {
            let liked = or_kept(kept, liked, |kept: Cached<Vec<SongId>>| {
                let _ = this.update(cx, |this, cx| this.take_liked(kept.value, cx));
            });
            match liked.await {
                Ok(songs) => {
                    drop(profile.cache(CacheKey::liked_songs(), songs.clone()));
                    let _ = this.update(cx, |this, cx| this.take_liked(songs, cx));
                }
                // The hearts stay as they are. Nothing on the playlist page can
                // fix that, and there is no better place to report it.
                Err(error) => log::warn!("failed to load the liked songs: {error}"),
            }
        })
    }

    /// Applies a list that may be older than changes still being sent.
    fn take_liked(&mut self, songs: Vec<SongId>, cx: &mut Context<Self>) {
        self.liked = songs.into_iter().collect();
        for (song, liked) in self.telling.wanted() {
            if liked {
                self.liked.insert(song);
            } else {
                self.liked.remove(&song);
            }
        }
        cx.notify();
    }

    /// Likes or unlikes a song. The change is shown at once and reverted if the
    /// service rejects it.
    pub fn set_liked(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        if !liked {
            cx.emit(LibraryEvent::Leaving(vec![song]));
        }
        switch::set(song, liked, self, cx);
    }

    /// Waits until the service has answered all likes of these songs.
    pub fn likes_sent(&self, songs: Vec<SongId>, cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            for song in songs {
                // Another change may follow the first.
                while let Ok(Some(answered)) =
                    this.read_with(cx, |this, _| this.telling.answered(song))
                {
                    let _ = answered.recv().await;
                }
            }
        })
    }

    /// Whether the service has not yet answered the like of a song.
    pub fn is_telling(&self, song: SongId) -> bool {
        self.telling.contains(song)
    }
}

impl Switch for SongId {
    type Owner = Library;
    type Key = Self;

    fn key(&self) -> Self {
        *self
    }

    fn telling(library: &mut Library) -> &mut Telling<Self> {
        &mut library.telling
    }

    fn turn(&self, liked: bool, library: &mut Library) -> bool {
        if liked {
            library.liked.insert(*self)
        } else {
            library.liked.remove(self)
        }
    }

    fn tell(&self, liked: bool, cx: &App) -> Answer<()> {
        services(cx).ask(|it| it.set_liked(*self, liked))
    }

    fn refused(&self, liked: bool, error: Error, library: &mut Library, cx: &mut Context<Library>) {
        if !liked {
            cx.emit(LibraryEvent::StillLiked(*self));
        }
        let title = if liked {
            text::not_liked()
        } else {
            text::not_unliked()
        };
        cx.emit(LikeRefused {
            track: Track::Song(*self),
            liked,
            title,
            why: words::trouble(&error),
        });
        let now = Instant::now();
        if (library.complained).is_none_or(|last| now - last > TOGETHER) {
            library.complained = Some(now);
            toast(cx, words::failed(title, &error));
        }
        if error.kind == ErrorKind::Server {
            // The change may have been applied despite the error.
            library.asking[1] = library.ask_for_liked(cx);
        }
    }
}
