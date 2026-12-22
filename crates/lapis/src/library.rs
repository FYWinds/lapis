use std::collections::HashSet;
use std::sync::Arc;

use gpui::{Context, Task};
use lapis_model::{Account, Backend, Load, PlaylistKind, PlaylistSummary, SongId};

/// What belongs to the account.
pub struct Library {
    backend: Arc<dyn Backend>,
    /// `None` once it is known that nobody is signed in.
    account: Load<Option<Account>>,
    /// In the order of the service: the liked songs, own ones, subscribed ones.
    playlists: Load<Vec<PlaylistSummary>>,
    liked: HashSet<SongId>,
    /// Asking for all of it; a new question drops the old one.
    asking: Task<()>,
}

impl Library {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend,
            account: Load::default(),
            playlists: Load::default(),
            liked: HashSet::new(),
            asking: Task::ready(()),
        }
    }

    pub fn account(&self) -> &Load<Option<Account>> {
        &self.account
    }

    /// Whoever is signed in, as far as is known.
    pub fn user(&self) -> Option<&Account> {
        self.account.value()?.as_ref()
    }

    pub fn playlists(&self) -> &Load<Vec<PlaylistSummary>> {
        &self.playlists
    }

    pub fn is_liked(&self, song: SongId) -> bool {
        self.liked.contains(&song)
    }

    /// Only here: the service cannot be told yet.
    pub fn set_liked(&mut self, song: SongId, liked: bool, cx: &mut Context<Self>) {
        let changed = if liked {
            self.liked.insert(song)
        } else {
            self.liked.remove(&song)
        };
        if changed {
            cx.notify();
        }
    }

    /// Asks who is signed in, then for what is theirs.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.account.begin();
        self.playlists.begin();
        cx.notify();
        let backend = self.backend.clone();
        self.asking = cx.spawn(async move |this, cx| {
            let account = backend.account().await;
            let signed_in = matches!(account, Ok(Some(_)));
            let _ = this.update(cx, |this, cx| {
                this.account.finish(account);
                if !signed_in {
                    this.playlists.clear();
                    this.liked.clear();
                }
                cx.notify();
            });
            if !signed_in {
                return;
            }
            let playlists = backend.my_playlists().await;
            let liked = playlists.as_ref().ok().and_then(|playlists| {
                let liked = playlists
                    .iter()
                    .find(|playlist| playlist.kind == PlaylistKind::Liked)?;
                Some(liked.id)
            });
            let _ = this.update(cx, |this, cx| {
                this.playlists.finish(playlists);
                cx.notify();
            });
            // Without it the hearts stay empty, which a retry of the page of
            // that playlist does not repair; there is no better place to say so.
            if let Some(id) = liked
                && let Ok(playlist) = backend.playlist(id).await
            {
                let _ = this.update(cx, |this, cx| {
                    this.liked = playlist.entries.iter().map(|entry| entry.song).collect();
                    cx.notify();
                });
            }
        });
    }
}
