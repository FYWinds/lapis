use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_lock::Mutex;
use gpui::{App, Context, EventEmitter, Task};
use lapis_model::{
    Account, Answer, Error, ErrorKind, Load, Playlist, PlaylistId, PlaylistKind, PlaylistSummary,
    SongId, UserId,
};
use lapis_store::{CacheKey, Cached, Profile};
use lapis_ui::toast;

use crate::data::asked::or_kept;
use crate::data::switch::{self, Switch, Telling};
use crate::text::data as text;
use crate::{services::services, words};

mod changes;

pub use changes::SongsChange;

/// Several likes that fail together are one failure to the user.
const TOGETHER: Duration = Duration::from_millis(1500);

/// What belongs to the account.
pub struct Library {
    /// `None` while nobody is signed in.
    account: Option<Account>,
    /// Who that was, also after they left.
    last: Option<UserId>,
    /// When the service last said who that is and what they may do.
    seen_at: Option<i64>,
    /// In the order of the service: the liked songs, own ones, subscribed ones.
    playlists: Load<Vec<PlaylistSummary>>,
    /// As the user wants them to be.
    liked: HashSet<SongId>,
    telling: Telling<SongId>,
    /// Asking for all of it; a new question drops the old one.
    asking: [Task<()>; 2],
    /// Changes to one playlist wait for each other.
    turns: HashMap<PlaylistId, Arc<Mutex<()>>>,
    complained: Option<Instant>,
}

/// What a page that shows some of it cannot see from the library alone.
pub enum LibraryEvent {
    /// Other songs are in a playlist, by somebody else than its page.
    Songs(PlaylistId),
    /// The service did not let go of a song.
    StillLiked(SongId),
    /// The user changed what one says about itself.
    Edited(Box<Playlist>),
}

impl EventEmitter<LibraryEvent> for Library {}

/// The songs of a playlist as it was kept, if they were last changed then.
async fn unchanged(profile: &Profile, id: PlaylistId, changed: i64) -> Option<Vec<SongId>> {
    let kept = profile.cached_playlist(id).await.ok()??.value;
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
            complained: None,
        }
    }

    /// With everything that would have to be asked for.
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

    /// Whether they are who is signed in, or was until they left.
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

    /// The songs the account likes, in no order.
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
            self.seen_at = None;
        }
        self.account = account;
        self.last = self.user_id().or(self.last);
        cx.notify();
    }

    /// Asks for everything that is the account's.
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
        let asking = cx.spawn(async move |this, cx| {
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
                this.playlists.finish(playlists);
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

    /// Shows the hearts of the last time.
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
                // The hearts stay as they are, which nothing on the page of the
                // playlist repairs; there is no better place to say so.
                Err(error) => log::warn!("which songs are liked is not known: {error}"),
            }
        })
    }

    /// An answer that may be from before the service was told of a change.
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

    /// Likes a song or takes it back. It shows at once, and goes back if the
    /// service does not take it.
    pub fn set_liked(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        switch::set(song, liked, self, cx);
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
        let now = Instant::now();
        if (library.complained).is_none_or(|last| now - last > TOGETHER) {
            library.complained = Some(now);
            let title = if liked {
                text::not_liked()
            } else {
                text::not_unliked()
            };
            toast(cx, words::failed(title, &error));
        }
        if error.kind == ErrorKind::Server {
            // It may have happened all the same.
            library.asking[1] = library.ask_for_liked(cx);
        }
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::made_up;
    use lapis_fixtures::Scene;

    #[gpui::test]
    fn a_heart_goes_back_when_the_service_refuses(cx: &mut TestAppContext) {
        let song = SongId(100_001);
        let world = made_up::start(cx);
        made_up::until(cx, "the playlists", |cx| {
            services(cx).library.read(cx).playlists().value().is_some()
        });
        world.backend.set_scene(Scene::Denied);
        let was = cx.update(|cx| {
            let library = services(cx).library.clone();
            library.update(cx, |library, cx| {
                let was = library.is_liked(song);
                library.set_liked(song, !was, cx);
                assert_eq!(library.is_liked(song), !was);
                was
            })
        });
        made_up::until(cx, "the answer", |cx| {
            !services(cx).library.read(cx).telling.contains(song)
        });
        let is_liked = |cx: &App| services(cx).library.read(cx).is_liked(song);
        assert_eq!(cx.read(is_liked), was);
    }
}
