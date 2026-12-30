//! Signing in and out. The player, the uploads and the profile belong to an
//! account; the downloads and the music library do not.

use std::{mem, sync::Arc};

use lapis_model::{Account, Error, ErrorKind, SessionEnd};
use lapis_player::{Listener, Paused};
use lapis_store::Profile;

use super::{
    Engine, listener, lock,
    queue::{restore, save},
};

/// A change to the account.
#[derive(Debug)]
pub enum Change {
    /// The service has completed the sign-in.
    SignedIn(Account),
    /// The user wants to sign out. The engine tells the service.
    SignOut,
    /// The session was ended by something other than the user.
    Ended(SessionEnd),
    /// The current account data from the service.
    Refreshed(Account),
    /// Show the service a random device from now on, or the real one again.
    RandomDevice(bool),
}

/// The result of a [`Change`], for the interface.
#[derive(Debug, Clone, PartialEq)]
pub enum Changed {
    /// Nothing changed.
    Nothing,
    /// The change failed and had no effect.
    Failed(Error),
    /// The name or picture changed.
    Looks,
    /// The membership changed, and with it which songs can be played. All loaded
    /// song data is out of date.
    Rights,
    /// Another account is signed in, or none. All loaded data is out of date.
    Account {
        /// The session could not be removed from this machine and may be back
        /// at the next start.
        session_left: bool,
    },
}

impl Engine {
    /// Applies a change to the account. Only one change may run at a time, and
    /// not on the UI thread.
    pub async fn change(&self, change: Change) -> Changed {
        let before = self.account();
        match change {
            Change::SignedIn(account) => {
                let profile = self.store.profile(Some(account.user.id));
                let new = Some(listener(&account));
                if before.is_some_and(|before| before.user.id != account.user.id) {
                    self.switch(new, restore(&profile).await, profile);
                } else {
                    // The queue from before the sign-in moves to the account.
                    self.take_over(new, profile);
                }
                self.close_uploads();
                self.open_uploads(account.user.id);
                *lock(&self.account) = Some(account);
                self.recall_episodes().await;
                self.recall_heard().await;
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
                if let Err(error) = self.connection.set_random_device(random).await {
                    return Changed::Failed(error);
                }
                self.preferences()
                    .update(|settings| settings.privacy.random_device = random);
                if before.is_none() {
                    return Changed::Nothing;
                }
                // The service signed the account out in the process.
                self.leave(true).await;
                Changed::Account {
                    session_left: false,
                }
            }
            Change::Refreshed(account) => match before {
                // The answer is stale: the account changed in the meantime.
                None => Changed::Nothing,
                Some(before) if before.user.id != account.user.id => Changed::Nothing,
                Some(before) if before == account => Changed::Nothing,
                Some(before) => self.refresh(&before, account),
            },
        }
    }

    fn refresh(&self, before: &Account, account: Account) -> Changed {
        let is_same =
            before.membership == account.membership && before.is_paid() == account.is_paid();
        let changed = if is_same {
            Changed::Looks
        } else {
            self.player.set_listener(Some(listener(&account)));
            Changed::Rights
        };
        *lock(&self.account) = Some(account);
        changed
    }

    /// Switches to the signed-out state.
    async fn leave(&self, with_queue: bool) {
        let nobody = self.store.profile(None);
        if with_queue {
            self.switch(None, restore(&nobody).await, nobody);
        } else {
            self.take_over(None, nobody);
        }
        self.close_uploads();
        *lock(&self.account) = None;
        self.recall_episodes().await;
        self.recall_heard().await;
        self.hold_transfers();
    }

    /// Saves the queue for the old profile and restores the one of the new.
    fn switch(&self, listener: Option<Listener>, new: Paused, profile: Profile) {
        // The current position also belongs to the old profile.
        self.keep_position();
        let mut kept = lock(&self.kept);
        // Reports what was heard so far, which belongs to the old profile.
        let left = self.player.switch_account(listener, new);
        let old = mem::replace(&mut *lock(&self.profile), profile);
        save(&old, &left.queue, left.at);
        *kept = Some(self.player.snapshot().queue);
    }

    /// Keeps the queue playing and moves it to another profile.
    fn take_over(&self, listener: Option<Listener>, profile: Profile) {
        let mut kept = lock(&self.kept);
        self.player.set_listener(listener);
        let queue = self.player.snapshot().queue;
        save(&profile, &queue, self.player.position().at);
        *lock(&self.profile) = profile;
        *kept = Some(Arc::clone(&queue));
    }

    fn close_uploads(&self) {
        // Dropping them waits for a thread, so release the lock first.
        let uploads = lock(&self.uploads).take();
        drop(uploads);
    }
}
