use lapis_model::{
    ArtistId, ArtistSummary, PlaylistId, PlaylistSummary, PodcastId, PodcastSummary,
};
use rusqlite::{Connection, OptionalExtension, params};

use super::Profile;
use crate::Reply;

/// An item in the user's collection that others can add content to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Collected {
    Playlist(PlaylistId),
    Artist(ArtistId),
    Podcast(PodcastId),
}

impl Collected {
    /// These numbers are stored in the file and must not change.
    pub(super) fn key(self) -> (i64, i64) {
        let (kind, id) = match self {
            Self::Playlist(id) => (0, id.0),
            Self::Artist(id) => (1, id.0),
            Self::Podcast(id) => (2, id.0),
        };
        (kind, id as i64)
    }
}

/// The values that show whether an item has new content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CollectedState {
    pub item: Collected,
    /// Number of songs, albums or episodes, if known.
    pub count: Option<u32>,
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
            count: told(artist.album_count),
            changed_at: None,
        }
    }
}

impl From<&PodcastSummary> for CollectedState {
    fn from(podcast: &PodcastSummary) -> Self {
        Self {
            item: Collected::Podcast(podcast.id),
            count: told(podcast.episode_count),
            changed_at: podcast.updated_at,
        }
    }
}

/// Lists that do not include the number contain zero instead.
fn told(count: u32) -> Option<u32> {
    (count > 0).then_some(count)
}

/// An item that has changed since the user last saw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    pub item: Collected,
    /// How many more songs, albums or episodes there are. Zero if they were only
    /// replaced, if more were removed than added, or if it is unknown.
    pub added: u32,
    /// When the content the user saw had last changed. Anything later is new.
    pub since: Option<i64>,
}

impl Profile {
    /// Returns which of these have changed since the user saw them. Items that
    /// are not stored yet count as seen, or everything would be marked after
    /// signing in. Values that are unknown, now or then, are not compared.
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
                        Ok((row.get::<_, Option<u32>>(0)?, row.get::<_, Option<i64>>(1)?))
                    })
                    .optional()?;
                let Some((count, changed_at)) = seen else {
                    see(&change, owner, now)?;
                    continue;
                };
                let later = changed_at
                    .zip(now.changed_at)
                    .is_some_and(|(seen, now)| now > seen);
                let added = count
                    .zip(now.count)
                    .map_or(0, |(seen, now)| now.saturating_sub(seen));
                if later || added > 0 {
                    updates.push(Update {
                        item: now.item,
                        added,
                        since: changed_at,
                    });
                } else if count.is_none() || changed_at.is_none() {
                    // Store the values that were missing, to compare them next time.
                    let known = CollectedState {
                        item: now.item,
                        count: count.or(now.count),
                        changed_at: changed_at.or(now.changed_at),
                    };
                    see(&change, owner, known)?;
                }
            }
            change.commit()?;
            Ok(updates)
        })
    }

    /// Must be called after the user has opened, played or changed the item here.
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
