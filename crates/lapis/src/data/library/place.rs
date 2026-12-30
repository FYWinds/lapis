//! Changes to a playlist that depend on what is in it. They start with reading it
//! from the service, because the user may have changed it on another device.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use lapis_model::{Backend, Error, ErrorKind, PlaylistId, PlaylistKind, Result, SongId, UserId};

use crate::text::data as text;

/// The time between the requests of a long series, so that the service does not
/// reject them.
pub const PAUSE: Duration = Duration::from_millis(800);

/// A playlist of the account, including the liked songs.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    /// Nothing is changed any more once another account is signed in.
    pub user: UserId,
    pub id: PlaylistId,
    pub kind: PlaylistKind,
}

/// A change that failed.
pub struct NotMade {
    pub error: Error,
    /// The service may have made it anyway.
    pub is_unclear: bool,
}

impl From<Error> for NotMade {
    fn from(error: Error) -> Self {
        Self {
            error,
            is_unclear: false,
        }
    }
}

impl From<NotMade> for Error {
    fn from(it: NotMade) -> Self {
        it.error
    }
}

type Made = std::result::Result<(), NotMade>;

/// The result of adding songs.
#[derive(Debug, Default)]
pub struct Added {
    /// Those that were not in the playlist before.
    pub songs: Vec<SongId>,
    /// All songs of the playlist now, if it was read.
    pub now: Option<Vec<SongId>>,
    /// The service has not answered, and could not be asked again. The songs may
    /// have been added.
    pub doubt: Option<Error>,
}

/// The result of removing songs.
#[derive(Debug)]
pub struct Removed {
    /// Those that were in the playlist.
    pub songs: Vec<SongId>,
    /// All songs of the playlist before.
    pub before: Vec<SongId>,
    /// Like [`Added::doubt`]. The songs may have been removed.
    pub doubt: Option<Error>,
}

/// The result of liking or unliking several songs, which can stop halfway.
#[derive(Debug)]
pub struct Series {
    /// Those that were changed.
    pub songs: Vec<SongId>,
    /// Those that may have been changed although the requests failed.
    pub unclear: Vec<SongId>,
    /// How many should have been changed and were not.
    pub left: usize,
    /// Why the first of them was not. `None` if the user stopped it.
    pub error: Option<Error>,
}

/// Whether the requests after a failed one would fail as well.
pub fn stops(error: &Error) -> bool {
    use ErrorKind::*;
    matches!(
        error.kind,
        Offline | SignedOut | Verification | PhoneNeeded | Limit | Closed
    )
}

/// Whether a change may have been made although it failed.
pub fn is_unclear(error: &Error) -> bool {
    use ErrorKind::*;
    matches!(error.kind, Offline | Server | Protocol | Closed)
}

/// Fails unless this account is signed in.
pub async fn check_account(user: UserId, backend: &dyn Backend) -> Result<()> {
    let account = backend.account().await?;
    if account.is_some_and(|account| account.user.id == user) {
        return Ok(());
    }
    Err(account_changed())
}

pub fn account_changed() -> Error {
    let detail = "another account is signed in, or none";
    Error::new(ErrorKind::SignedOut, detail).with_notice(text::account_changed())
}

/// The songs that are there `now`, with those that come `back` at the places they
/// had `before`.
fn restored(now: &[SongId], back: &[SongId], before: &[SongId]) -> Vec<SongId> {
    let back: HashSet<_> = back.iter().collect();
    let there: HashSet<_> = now.iter().filter(|song| !back.contains(song)).collect();
    // Each song goes behind the last one before it that is still there.
    let mut first = Vec::new();
    let mut behind: HashMap<SongId, Vec<SongId>> = HashMap::new();
    let mut last = None;
    for &song in before {
        if there.contains(&song) {
            last = Some(song);
        } else if back.contains(&song) {
            match last {
                Some(last) => behind.entry(last).or_default().push(song),
                None => first.push(song),
            }
        }
    }
    let old: HashSet<_> = before.iter().collect();
    let mut all = Vec::with_capacity(now.len() + back.len());
    for song in now.iter().filter(|song| there.contains(song)) {
        // Songs that were added in the meantime stay at the top.
        if old.contains(song) {
            all.append(&mut first);
        }
        all.push(*song);
        all.extend(behind.remove(song).unwrap_or_default());
    }
    all.append(&mut first);
    all
}

impl Place {
    async fn check_account(&self, backend: &dyn Backend) -> Result<()> {
        check_account(self.user, backend).await
    }

    /// The songs in the playlist, as the service answers now.
    pub async fn songs(&self, backend: &dyn Backend) -> Result<Vec<SongId>> {
        self.check_account(backend).await?;
        if self.kind == PlaylistKind::Liked {
            return backend.liked_songs().await;
        }
        let entries = backend.playlist(self.id).await?.entries;
        Ok(entries.iter().map(|entry| entry.song).collect())
    }

    /// Reads the playlist again after an unclear failure. `is_made` tells from its
    /// songs whether the change was made.
    async fn settle(
        &self,
        made: Result<()>,
        is_made: impl FnOnce(&[SongId]) -> bool,
        backend: &dyn Backend,
    ) -> Made {
        match made {
            Err(error) if is_unclear(&error) => match self.songs(backend).await {
                Ok(now) if is_made(&now) => Ok(()),
                now => Err(NotMade {
                    error,
                    is_unclear: now.is_err(),
                }),
            },
            made => Ok(made?),
        }
    }

    /// Adds a song that is not there yet.
    pub async fn add(&self, song: SongId, backend: &dyn Backend) -> Made {
        self.add_all(&[song], backend).await
    }

    /// Adds songs that are not there yet.
    async fn add_all(&self, songs: &[SongId], backend: &dyn Backend) -> Made {
        self.check_account(backend).await?;
        let added = match (self.kind, songs) {
            (PlaylistKind::Liked, &[song]) => backend.set_liked(song, true).await,
            _ => backend.add_to_playlist(self.id, songs.to_vec()).await,
        };
        let is_made = |now: &[SongId]| {
            let now: HashSet<_> = now.iter().collect();
            songs.iter().all(|song| now.contains(song))
        };
        self.settle(added, is_made, backend).await
    }

    pub async fn order(&self, order: &[SongId], backend: &dyn Backend) -> Made {
        self.check_account(backend).await?;
        let ordered = backend.order_playlist(self.id, order.to_vec()).await;
        self.settle(ordered, |now| now == order, backend).await
    }

    pub async fn remove(&self, song: SongId, backend: &dyn Backend) -> Made {
        self.remove_all(&[song], backend).await
    }

    async fn remove_all(&self, songs: &[SongId], backend: &dyn Backend) -> Made {
        self.check_account(backend).await?;
        let removed = match (self.kind, songs) {
            (PlaylistKind::Liked, &[song]) => backend.set_liked(song, false).await,
            _ => backend.remove_from_playlist(self.id, songs.to_vec()).await,
        };
        let is_made = |now: &[SongId]| {
            let now: HashSet<_> = now.iter().collect();
            songs.iter().all(|song| !now.contains(song))
        };
        self.settle(removed, is_made, backend).await
    }

    /// Adds the songs that are not there yet.
    pub(super) async fn add_new(self, songs: Vec<SongId>, backend: &dyn Backend) -> Result<Added> {
        if let [song] = songs[..] {
            return self.add_if_new(song, backend).await;
        }
        let mut there = self.songs(backend).await?;
        let known: HashSet<_> = there.iter().copied().collect();
        // It is not known what the service does if only some of the songs are
        // there already.
        let new: Vec<_> = (songs.into_iter())
            .filter(|song| !known.contains(song))
            .collect();
        if !new.is_empty() {
            match self.add_all(&new, backend).await {
                Err(it) if it.is_unclear => {
                    return Ok(Added {
                        songs: new,
                        now: None,
                        doubt: Some(it.error),
                    });
                }
                made => made?,
            }
            there.splice(0..0, new.iter().copied());
        }
        Ok(Added {
            songs: new,
            now: Some(there),
            doubt: None,
        })
    }

    /// The service itself says if a single song is there already, so that it need
    /// not be asked first.
    async fn add_if_new(self, song: SongId, backend: &dyn Backend) -> Result<Added> {
        self.check_account(backend).await?;
        let not_new = |now, doubt| {
            Ok(Added {
                songs: Vec::new(),
                now,
                doubt,
            })
        };
        match backend.add_to_playlist(self.id, vec![song]).await {
            Ok(()) => Ok(Added {
                songs: vec![song],
                now: None,
                doubt: None,
            }),
            Err(error) if error.kind == ErrorKind::Duplicate => not_new(None, None),
            // It may have been there before, so this must not be undone.
            Err(error) if is_unclear(&error) => match self.songs(backend).await {
                Ok(now) if now.contains(&song) => not_new(Some(now), None),
                Ok(_) => Err(error),
                Err(_) => not_new(None, Some(error)),
            },
            Err(error) => Err(error),
        }
    }

    /// Fails unless all of the songs are there.
    pub(super) async fn confirm(self, songs: Vec<SongId>, backend: &dyn Backend) -> Result<()> {
        let there: HashSet<_> = self.songs(backend).await?.into_iter().collect();
        if songs.iter().all(|song| there.contains(song)) {
            return Ok(());
        }
        let detail = "some songs are not in the playlist";
        Err(Error::new(ErrorKind::Outdated, detail))
    }

    /// Removes those of the songs that are there.
    pub(super) async fn remove_known(
        self,
        mut songs: Vec<SongId>,
        backend: &dyn Backend,
    ) -> Result<Removed> {
        let before = self.songs(backend).await?;
        let there: HashSet<_> = before.iter().collect();
        songs.retain(|song| there.contains(song));
        let mut doubt = None;
        if !songs.is_empty() {
            match self.remove_all(&songs, backend).await {
                Err(it) if it.is_unclear => doubt = Some(it.error),
                made => made?,
            }
        }
        Ok(Removed {
            songs,
            before,
            doubt,
        })
    }

    /// Adds removed songs again, at the places they had `before`, and returns all
    /// songs of the playlist. Can be repeated if it fails.
    pub(super) async fn restore(
        self,
        songs: Vec<SongId>,
        before: Vec<SongId>,
        backend: &dyn Backend,
    ) -> Result<Vec<SongId>> {
        let mut now = self.songs(backend).await?;
        let there: HashSet<_> = now.iter().copied().collect();
        let missing = songs.iter().filter(|song| !there.contains(song));
        let missing: Vec<_> = missing.copied().collect();
        if !missing.is_empty() {
            self.add_all(&missing, backend).await?;
            now.splice(0..0, missing);
        }
        let order = restored(&now, &songs, &before);
        if order != now {
            self.order(&order, backend).await?;
        }
        Ok(order)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_songs_leave_the_order_of_the_others_alone() {
        let ids = |ids: &[u64]| ids.iter().copied().map(SongId).collect::<Vec<_>>();
        let restored = |now: &[u64], back: &[u64], before: &[u64]| {
            restored(&ids(now), &ids(back), &ids(before))
        };
        let before = [1, 2, 3, 4, 5];
        assert_eq!(restored(&[2, 4, 5], &[1, 3], &before), ids(&before));
        // One was added, one removed and two were swapped on another device.
        assert_eq!(
            restored(&[9, 5, 4], &[1, 3], &before),
            ids(&[9, 1, 3, 5, 4])
        );
        // They are back, but at the top.
        assert_eq!(restored(&[3, 1, 2, 4, 5], &[1, 3], &before), ids(&before));
        assert_eq!(restored(&[9], &[1, 3], &before), ids(&[9, 1, 3]));
    }
}
