use std::collections::{HashMap, HashSet};

use gpui::{Context, Task};
use lapis_model::{Account, ErrorKind, Load, PlaylistSummary, SongId};
use lapis_ui::{Toast, ToastTone, toast};

use crate::{services::services, words};

/// What belongs to the account.
pub struct Library {
    /// `None` while nobody is signed in.
    account: Option<Account>,
    /// In the order of the service: the liked songs, own ones, subscribed ones.
    playlists: Load<Vec<PlaylistSummary>>,
    /// As the user wants them to be.
    liked: HashSet<SongId>,
    /// What the service is being told about a song. It hears of a change that
    /// comes meanwhile when it has answered.
    telling: HashMap<SongId, Task<()>>,
    /// Asking for all of it; a new question drops the old one.
    asking: [Task<()>; 2],
}

fn nothing() -> [Task<()>; 2] {
    [Task::ready(()), Task::ready(())]
}

impl Library {
    pub fn new(account: Option<Account>) -> Self {
        Self {
            account,
            playlists: Load::default(),
            liked: HashSet::new(),
            telling: HashMap::new(),
            asking: nothing(),
        }
    }

    pub fn user(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    pub fn playlists(&self) -> &Load<Vec<PlaylistSummary>> {
        &self.playlists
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
        let asking = cx.spawn(async move |this, cx| {
            let playlists = playlists.await;
            let _ = this.update(cx, |this, cx| {
                this.playlists.finish(playlists);
                cx.notify();
            });
        });
        self.asking = [asking, self.ask_for_liked(cx)];
    }

    fn ask_for_liked(&self, cx: &mut Context<Self>) -> Task<()> {
        let liked = services(cx).backend().liked_songs();
        cx.spawn(async move |this, cx| match liked.await {
            Ok(songs) => {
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
            cx.notify();
        }
        let title = if liked {
            "没能添加到我喜欢的音乐"
        } else {
            "没能取消喜欢"
        };
        let failed = Toast::new(title).description(words::trouble(&error));
        toast(cx, failed.tone(ToastTone::Error));
        if error.kind == ErrorKind::Server {
            // It may have happened all the same.
            self.asking[1] = self.ask_for_liked(cx);
        }
    }
}
