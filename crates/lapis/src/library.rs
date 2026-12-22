use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_lock::Mutex;
use gpui::{Context, EventEmitter, Task};
use lapis_model::{Account, ErrorKind, Load, Playlist, PlaylistId, PlaylistSummary, SongId};
use lapis_store::CacheKey;
use lapis_ui::{Toast, ToastTone, toast};

use crate::{network, services::services, words};

mod changes;

pub use changes::SongsChange;

/// Several likes that fail together are one failure to the user.
const TOGETHER: Duration = Duration::from_millis(1500);

/// What belongs to the account.
pub struct Library {
    /// `None` while nobody is signed in.
    account: Option<Account>,
    /// When the service last said who that is and what they may do.
    seen_at: Option<i64>,
    /// In the order of the service: the liked songs, own ones, subscribed ones.
    playlists: Load<Vec<PlaylistSummary>>,
    /// As the user wants them to be.
    liked: HashSet<SongId>,
    /// What the service is being told about a song. It hears of a change that
    /// comes meanwhile when it has answered.
    telling: HashMap<SongId, Task<()>>,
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
    /// A song could not be liked, or still is.
    Refused(SongId),
    /// The user changed what one says about itself.
    Edited(Box<Playlist>),
}

impl EventEmitter<LibraryEvent> for Library {}

fn nothing() -> [Task<()>; 2] {
    [Task::ready(()), Task::ready(())]
}

impl Library {
    pub fn new(account: Option<Account>) -> Self {
        Self {
            account,
            seen_at: None,
            playlists: Load::default(),
            liked: HashSet::new(),
            telling: HashMap::new(),
            asking: nothing(),
            turns: HashMap::new(),
            complained: None,
        }
    }

    pub fn user(&self) -> Option<&Account> {
        self.account.as_ref()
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
        let id = |account: &Option<Account>| account.as_ref().map(|it| it.user.id);
        if id(&self.account) != id(&account) {
            self.playlists.clear();
            self.liked.clear();
            self.telling.clear();
            self.seen_at = None;
        }
        self.account = account;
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
        let playlists = services(cx).backend().my_playlists();
        let profile = services(cx).engine.profile();
        let known = self.playlists.value().is_some();
        let kept = (!known).then(|| profile.cached(CacheKey::my_playlists()));
        let asking = cx.spawn(async move |this, cx| {
            // Those of the last time, until there is an answer.
            if let Some(kept) = kept
                && let Ok(Some(kept)) = kept.await
            {
                let _ = this.update(cx, |this, cx| {
                    this.playlists = Load::ready(kept.value);
                    this.playlists.begin();
                    cx.notify();
                });
            }
            let playlists = playlists.await;
            if let Ok(playlists) = &playlists {
                drop(profile.cache(CacheKey::my_playlists(), playlists.clone()));
            }
            let _ = this.update(cx, |this, cx| {
                network::heard(&playlists, cx);
                this.playlists.finish(playlists);
                cx.notify();
            });
        });
        self.asking = [asking, self.ask_for_liked(cx)];
    }

    fn ask_for_liked(&self, cx: &mut Context<Self>) -> Task<()> {
        let liked = services(cx).backend().liked_songs();
        let profile = services(cx).engine.profile();
        let kept = (self.liked.is_empty()).then(|| profile.cached(CacheKey::liked_songs()));
        cx.spawn(async move |this, cx| {
            if let Some(kept) = kept
                && let Ok(Some(kept)) = kept.await
            {
                let _ = this.update(cx, |this, cx| {
                    if this.telling.is_empty() {
                        this.liked = kept.value.into_iter().collect();
                        cx.notify();
                    }
                });
            }
            match liked.await {
                Ok(songs) => {
                    drop(profile.cache(CacheKey::liked_songs(), songs.clone()));
                    let _ = this.update(cx, |this, cx| {
                        let changing: Vec<_> = this.telling.keys().copied().collect();
                        let mut liked: HashSet<_> = songs.into_iter().collect();
                        // The answer may be from before the service was told.
                        for song in changing {
                            if this.liked.contains(&song) {
                                liked.insert(song);
                            } else {
                                liked.remove(&song);
                            }
                        }
                        this.liked = liked;
                        cx.notify();
                    });
                }
                // The hearts stay as they are, which nothing on the page of the
                // playlist repairs; there is no better place to say so.
                Err(error) => log::warn!("which songs are liked is not known: {error}"),
            }
        })
    }

    /// Likes a song or takes it back. It shows at once, and goes back if the
    /// service does not take it.
    pub fn set_liked(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        let changed = if liked {
            self.liked.insert(song)
        } else {
            self.liked.remove(&song)
        };
        if changed {
            cx.notify();
            if !self.telling.contains_key(&song) {
                self.tell(song, liked, cx);
            }
        }
    }

    fn tell(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        let answer = services(cx).backend().set_liked(song, liked);
        let telling = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.told(song, liked, answer, cx));
        });
        self.telling.insert(song, telling);
    }

    fn told(
        &mut self,
        song: SongId,
        liked: bool,
        answer: lapis_model::Result<()>,
        cx: &mut Context<Self>,
    ) {
        let telling = self.telling.remove(&song);
        // This is the end of that task, which must not be dropped while it runs.
        telling.into_iter().for_each(Task::detach);
        let wanted = self.liked.contains(&song);
        let Err(error) = answer else {
            if wanted != liked {
                self.tell(song, wanted, cx);
            }
            return;
        };
        if wanted == liked {
            if liked {
                self.liked.remove(&song);
            } else {
                self.liked.insert(song);
            }
            cx.emit(LibraryEvent::Refused(song));
            cx.notify();
        }
        let now = Instant::now();
        if self.complained.is_none_or(|last| now - last > TOGETHER) {
            self.complained = Some(now);
            let title = if liked {
                "没能添加到我喜欢的音乐"
            } else {
                "没能取消喜欢"
            };
            let failed = Toast::new(title).description(words::trouble(&error));
            toast(cx, failed.tone(ToastTone::Error));
        }
        if error.kind == ErrorKind::Server {
            // It may have happened all the same.
            self.asking[1] = self.ask_for_liked(cx);
        }
    }
}
