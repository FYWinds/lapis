//! Signing in and out. The player, the uploads and the records belong to an
//! account; the downloads and the music library do not.

use std::{
    mem,
    sync::{Arc, atomic::Ordering},
};

use lapis_model::{Account, Error, ErrorKind, Membership, SessionEnd};
use lapis_player::Listener;
use lapis_store::Profile;

use super::{
    Engine, listener, lock,
    queue::{Restored, save},
};

/// Something that happened to the account.
#[derive(Debug)]
pub enum Change {
    /// Signing in is done, at the service.
    #[cfg_attr(
        not(any(test, feature = "devtools")),
        allow(dead_code, reason = "comes with the page for signing in")
    )]
    SignedIn(Account),
    /// The user wants to sign out. The service is told here.
    SignOut,
    /// Somebody else ended the session.
    Ended(SessionEnd),
    /// The account as the service has it now.
    Refreshed(Account),
    /// The service is to see a made-up device from now on, or this one again.
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "comes with the page for the settings")
    )]
    RandomDevice(bool),
}

/// What came of a [`Change`], for the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Changed {
    /// Everything stays as it is.
    Nothing,
    /// It could not be done, and everything stays as it is.
    Failed(Error),
    /// Another name or picture.
    Looks,
    /// What may be played is something else now: whatever is known about songs
    /// is out of date.
    Rights,
    /// Somebody else is signed in, or nobody. Nothing that was loaded counts
    /// any more.
    Account {
        /// The session could not be removed from this machine and may be back
        /// at the next start.
        session_left: bool,
    },
}

impl Engine {
    /// Does everything that has to happen then, in order. One change at a time,
    /// and not on the interface thread.
    pub async fn change(&self, change: Change) -> Changed {
        let before = self.account();
        match change {
            Change::SignedIn(account) => {
                let profile = self.store.profile(Some(account.user.id));
                let new = Some(listener(&account));
                if before.is_some_and(|before| before.user.id != account.user.id) {
                    let restored = Restored::from(&profile).await;
                    self.switch(new, restored, profile);
                } else {
                    // What nobody was signed in for goes on with the account.
                    self.take_over(new, profile);
                }
                self.close_uploads();
                self.open_uploads(account.user.id);
                *lock(&self.account) = Some(account);
                self.recall_episodes().await;
                self.hold_transfers();
                Changed::Account {
                    session_left: false,
                }
            }
            Change::SignOut => {
                self.leave(true).await;
                let answer = self.backend.sign_out().await;
                if let Err(error) = &answer {
                    log::warn!("signing out: {error}");
                }
                Changed::Account {
                    session_left: answer.is_err_and(|error| error.kind == ErrorKind::Storage),
                }
            }
            Change::Ended(end) => {
                self.leave(end.clear_queue).await;
                Changed::Account {
                    session_left: false,
                }
            }
            Change::RandomDevice(random) => {
                if let Some(api) = &self.api
                    && let Err(error) = api.set_random_device(random).await
                {
                    return Changed::Failed(error);
                }
                // The service signed the account out on the way.
                self.leave(true).await;
                self.preferences()
                    .update(|settings| settings.privacy.random_device = random);
                Changed::Account {
                    session_left: false,
                }
            }
            Change::Refreshed(account) => match before {
                // It was on its way while somebody else signed in.
                None => Changed::Nothing,
                Some(before) if before.user.id != account.user.id => Changed::Nothing,
                Some(before) if before == account => Changed::Nothing,
                Some(before) => self.refresh(before.membership, account),
            },
        }
    }

    fn refresh(&self, before: Membership, account: Account) -> Changed {
        let changed = if before == account.membership {
            Changed::Looks
        } else {
            self.player.set_listener(Some(listener(&account)));
            Changed::Rights
        };
        *lock(&self.account) = Some(account);
        changed
    }

    /// Nobody is signed in any more.
    async fn leave(&self, with_queue: bool) {
        let nobody = self.store.profile(None);
        if with_queue {
            let restored = Restored::from(&nobody).await;
            self.switch(None, restored, nobody);
        } else {
            self.take_over(None, nobody);
        }
        self.close_uploads();
        *lock(&self.account) = None;
        self.recall_episodes().await;
        self.hold_transfers();
    }

    /// Puts the queue aside and goes on with that of somebody else.
    fn switch(&self, listener: Option<Listener>, restored: Restored, profile: Profile) {
        // How far everything has come belongs to the old profile as well.
        self.keep_position();
        let mut kept = lock(&self.kept);
        // Tells what was heard so far, which belongs to the old profile.
        let left = self
            .player
            .switch_account(listener, restored.queue, restored.at);
        let old = mem::replace(&mut *lock(&self.profile), profile);
        save(&old, &left.queue, left.at);
        *kept = Some(self.player.snapshot().queue);
    }

    /// The queue plays on and belongs to somebody else now.
    fn take_over(&self, listener: Option<Listener>, profile: Profile) {
        let mut kept = lock(&self.kept);
        self.player.set_listener(listener);
        let queue = self.player.snapshot().queue;
        save(&profile, &queue, self.player.position().at);
        *lock(&self.profile) = profile;
        *kept = Some(Arc::clone(&queue));
    }

    /// Tells whether there is a network. What is loaded or sent waits for it.
    pub fn set_offline(&self, offline: bool) {
        self.offline.store(offline, Ordering::Relaxed);
        self.hold_transfers();
    }

    /// Without a network there is nothing to load or send, and nobody else but
    /// an account may load.
    pub(super) fn hold_transfers(&self) {
        let offline = self.offline.load(Ordering::Relaxed);
        self.downloads
            .hold(offline || lock(&self.account).is_none());
        if let Some(uploads) = &*lock(&self.uploads) {
            uploads.hold(offline);
        }
    }

    fn close_uploads(&self) {
        // Waits for a thread, and nobody else has to wait with it.
        let uploads = lock(&self.uploads).take();
        drop(uploads);
    }
}
