use lapis_model::{
    ArtistId, ArtistSummary, PlaylistId, PlaylistSummary, PodcastId, PodcastSummary,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::Profile;
use crate::Reply;

/// Something in the user's collection that others add to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Collected {
    Playlist(PlaylistId),
    Artist(ArtistId),
    Podcast(PodcastId),
}

impl Collected {
    /// For the file: these numbers stay.
    pub(super) fn key(self) -> (i64, i64) {
        let (kind, id) = match self {
            Self::Playlist(id) => (0, id.0),
            Self::Artist(id) => (1, id.0),
            Self::Podcast(id) => (2, id.0),
        };
        (kind, id as i64)
    }
}

/// What tells whether there is anything new in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectedState {
    pub item: Collected,
    /// Of its songs, albums or episodes.
    pub count: u32,
    pub changed_at: Option<i64>,
}

impl From<&PlaylistSummary> for CollectedState {
    fn from(playlist: &PlaylistSummary) -> Self {
        Self {
            item: Collected::Playlist(playlist.id),
            count: playlist.song_count,
            changed_at: playlist.songs_changed_at,
        }
    }
}

impl From<&ArtistSummary> for CollectedState {
    fn from(artist: &ArtistSummary) -> Self {
        Self {
            item: Collected::Artist(artist.id),
            count: artist.album_count,
            changed_at: None,
        }
    }
}

impl From<&PodcastSummary> for CollectedState {
    fn from(podcast: &PodcastSummary) -> Self {
        Self {
            item: Collected::Podcast(podcast.id),
            count: podcast.episode_count,
            changed_at: podcast.updated_at,
        }
    }
}

/// It is not as the user last saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    pub item: Collected,
    /// How much more there is. Zero when things were only exchanged, or fewer
    /// came than went.
    pub added: u32,
    /// When what the user saw had last changed: what is later is new to them.
    pub since: Option<i64>,
}

impl Profile {
    /// Which of these have changed since the user saw them. One that is new here
    /// counts as seen: nobody wants a mark on everything after signing in.
    pub fn updates(&self, items: Vec<CollectedState>) -> Reply<Vec<Update>> {
        self.run(move |file, owner| {
            let change = file.transaction()?;
            let mut updates = Vec::new();
            for now in items {
                let (kind, id) = now.item.key();
                let seen = change
                    .prepare_cached(
                        "SELECT count, changed_at FROM seen
                         WHERE owner = ? AND kind = ? AND id = ?",
                    )?
                    .query_row([owner, kind, id], |row| {
                        Ok((row.get::<_, u32>(0)?, row.get::<_, Option<i64>>(1)?))
                    })
                    .optional()?;
                let Some((count, changed_at)) = seen else {
                    see(&change, owner, now)?;
                    continue;
                };
                let later = changed_at
                    .zip(now.changed_at)
                    .is_some_and(|(seen, now)| now > seen);
                if later || now.count > count {
                    updates.push(Update {
                        item: now.item,
                        added: now.count.saturating_sub(count),
                        since: changed_at,
                    });
                }
            }
            change.commit()?;
            Ok(updates)
        })
    }

    /// The user opened or played it, or changed it here.
    pub fn see(&self, item: CollectedState) -> Reply<()> {
        self.run(move |file, owner| see(file, owner, item))
    }
}

fn see(file: &Connection, owner: i64, state: CollectedState) -> rusqlite::Result<()> {
    let (kind, id) = state.item.key();
    file.prepare_cached("REPLACE INTO seen VALUES (?, ?, ?, ?, ?)")?
        .execute(params![owner, kind, id, state.count, state.changed_at])?;
    Ok(())
}
