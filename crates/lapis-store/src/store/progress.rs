//! Playback positions in episodes and lists.

use std::{iter, sync::Arc, time::Duration};

use lapis_model::{Artwork, Episode, EpisodeId, Origin, PodcastId, Track};
use rusqlite::{OptionalExtension, Row, params};
use serde::{Deserialize, de::DeserializeOwned};

use super::{
    Profile,
    cache::{CacheKey, episode_key, playlist_key},
    duration, millis,
};
use crate::Reply;

/// Maximum number of lists to remember.
const LISTS: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeProgress {
    pub episode: EpisodeId,
    pub podcast: PodcastId,
    pub position: Duration,
    /// Duration of the whole episode.
    pub duration: Duration,
    pub finished: bool,
    /// When it was last listened to.
    pub at: i64,
}

impl EpisodeProgress {
    /// Playing less than this from the beginning does not count as listening.
    pub const BEGUN: Duration = Duration::from_secs(5);
    /// If less than this is left, the episode counts as finished.
    pub const REST: Duration = Duration::from_secs(15);

    /// Returns where to resume. A finished episode starts from the beginning.
    pub fn resume_at(&self) -> Duration {
        if self.finished {
            Duration::ZERO
        } else {
            self.position
        }
    }
}

/// An episode that can be resumed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnfinishedEpisode {
    pub progress: EpisodeProgress,
    /// From the cache.
    pub episode: Option<Episode>,
}

/// The playback position in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListSpot {
    pub track: Track,
    /// Index of the track in the list, or in the playback order if `shuffled` is
    /// set, starting at zero.
    pub index: u32,
    pub count: u32,
    pub shuffled: bool,
    /// Position in the track.
    pub position: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListProgress {
    pub origin: Origin,
    /// From the cache, for playlists, albums and podcasts.
    pub face: Option<ListFace>,
    pub spot: ListSpot,
    /// When it was last listened to.
    pub at: i64,
}

/// The title and artwork of a list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ListFace {
    pub title: Arc<str>,
    pub artwork: Artwork,
}

impl Profile {
    /// Fast enough to call every few seconds. Does nothing in the first five
    /// seconds of an episode. With less than fifteen left, it is finished.
    pub fn save_episode(
        &self,
        episode: EpisodeId,
        podcast: PodcastId,
        position: Duration,
        duration: Duration,
    ) -> Reply<()> {
        let progress = EpisodeProgress {
            episode,
            podcast,
            position,
            duration,
            finished: position + EpisodeProgress::REST > duration,
            at: self.now(),
        };
        self.put_episodes((position >= EpisodeProgress::BEGUN).then_some(progress))
    }

    /// Restores the progress of an episode after [`Self::forget_episode`].
    pub fn restore_episode(&self, progress: EpisodeProgress) -> Reply<()> {
        self.put_episodes(Some(progress))
    }

    fn put_episodes(&self, progress: Option<EpisodeProgress>) -> Reply<()> {
        self.run(move |file, owner| {
            if let Some(progress) = progress {
                file.prepare_cached("REPLACE INTO episodes VALUES (?, ?, ?, ?, ?, ?, ?)")?
                    .execute(params![
                        owner,
                        progress.episode.0 as i64,
                        progress.podcast.0 as i64,
                        millis(progress.position),
                        millis(progress.duration),
                        progress.finished,
                        progress.at,
                    ])?;
            }
            Ok(())
        })
    }

    pub fn forget_episode(&self, episode: EpisodeId) -> Reply<()> {
        self.run(move |file, owner| {
            file.execute(
                "DELETE FROM episodes WHERE owner = ? AND episode = ?",
                [owner, episode.0 as i64],
            )?;
            Ok(())
        })
    }

    /// Returns the progress of the episodes that were listened to, in any order.
    pub fn episodes(&self, ids: Vec<EpisodeId>) -> Reply<Vec<EpisodeProgress>> {
        self.run(move |file, owner| {
            let mut query =
                file.prepare_cached("SELECT * FROM episodes WHERE owner = ? AND episode = ?")?;
            let mut found = Vec::new();
            for id in ids {
                let row = query.query_row([owner, id.0 as i64], episode);
                found.extend(row.optional()?);
            }
            Ok(found)
        })
    }

    /// Returns every episode of a podcast that was listened to, latest first.
    pub fn episodes_of(&self, podcast: PodcastId) -> Reply<Vec<EpisodeProgress>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT * FROM episodes WHERE owner = ? AND podcast = ? ORDER BY at DESC",
            )?;
            query
                .query_map([owner, podcast.0 as i64], episode)?
                .collect()
        })
    }

    /// Returns the episodes that can be resumed, latest first.
    pub fn unfinished_episodes(&self, limit: u32) -> Reply<Vec<UnfinishedEpisode>> {
        let unfinished = self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT * FROM episodes WHERE owner = ? AND finished = 0
                 ORDER BY at DESC LIMIT ?",
            )?;
            query
                .query_map([owner, limit.into()], episode)?
                .collect::<rusqlite::Result<Vec<_>>>()
        });
        let profile = self.clone();
        Reply::several(async move {
            let unfinished = unfinished.await?;
            let keys = unfinished.iter().map(|one| Some(episode_key(one.episode)));
            let episodes = profile.look_up(keys.collect()).await;
            let pairs = unfinished.into_iter().zip(episodes);
            Ok(pairs
                .map(|(progress, episode)| UnfinishedEpisode { progress, episode })
                .collect())
        })
    }

    /// Returns the cached value for each of the keys, if there is one.
    async fn look_up<T>(&self, keys: Vec<Option<String>>) -> Vec<Option<T>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let count = keys.len();
        let found = self.read_cache(move |cache| {
            keys.iter()
                .map(|key| match key {
                    Some(key) => Ok(cache.get(key)?.map(|cached| cached.value)),
                    None => Ok(None),
                })
                .collect()
        });
        // The cached values are optional, so an error is ignored.
        found
            .await
            .unwrap_or_else(|_| iter::repeat_with(|| None).take(count).collect())
    }

    /// Saves the playback position in a playlist or an album. As fast as
    /// [`Self::save_episode`].
    pub fn save_list(&self, origin: Origin, spot: ListSpot) -> Reply<()> {
        let at = self.now();
        self.run(move |file, owner| {
            let change = file.transaction()?;
            let new = change
                .prepare_cached("SELECT 1 FROM lists WHERE owner = ? AND origin = ?")?
                .query_row(params![owner, json(&origin)?], |_| Ok(()))
                .optional()?
                .is_none();
            change
                .prepare_cached("REPLACE INTO lists VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?
                .execute(params![
                    owner,
                    json(&origin)?,
                    json(&spot.track)?,
                    spot.index,
                    spot.count,
                    millis(spot.position),
                    at,
                    spot.shuffled,
                ])?;
            if new {
                change.execute(
                    "DELETE FROM lists WHERE owner = ?1 AND origin NOT IN
                     (SELECT origin FROM lists WHERE owner = ?1 ORDER BY at DESC LIMIT ?2)",
                    [owner, LISTS.into()],
                )?;
            }
            change.commit()
        })
    }

    /// Removes a list that was played to its end or no longer exists.
    pub fn forget_list(&self, origin: Origin) -> Reply<()> {
        self.run(move |file, owner| {
            file.execute(
                "DELETE FROM lists WHERE owner = ? AND origin = ?",
                params![owner, json(&origin)?],
            )?;
            Ok(())
        })
    }

    /// Returns the lists that can be resumed, latest first.
    pub fn lists(&self, limit: u32) -> Reply<Vec<ListProgress>> {
        // All of them contain this, and nothing else in them is needed.
        #[derive(Deserialize)]
        struct Content {
            summary: ListFace,
        }
        let lists = self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT origin, track, number, count, position, at, shuffled FROM lists
                 WHERE owner = ? ORDER BY at DESC",
            )?;
            let rows = query.query_map([owner], |row| {
                Ok(ListProgress {
                    origin: from_json(row, 0)?,
                    face: None,
                    spot: ListSpot {
                        track: from_json(row, 1)?,
                        index: row.get(2)?,
                        count: row.get(3)?,
                        shuffled: row.get(6)?,
                        position: duration(row.get(4)?),
                    },
                    at: row.get(5)?,
                })
            })?;
            known(rows)
                .take(limit as usize)
                .collect::<rusqlite::Result<Vec<_>>>()
        });
        let profile = self.clone();
        Reply::several(async move {
            let mut lists = lists.await?;
            let keys = lists.iter().map(|list| match list.origin {
                Origin::Playlist(id) => Some(playlist_key(id)),
                Origin::Album(id) => Some(CacheKey::album(id).name),
                Origin::Podcast(id) => Some(CacheKey::podcast(id).name),
                _ => None,
            });
            let found = profile.look_up::<Content>(keys.collect()).await;
            for (list, content) in lists.iter_mut().zip(found) {
                list.face = content.map(|content| content.summary);
            }
            Ok(lists)
        })
    }
}

fn episode(row: &Row<'_>) -> rusqlite::Result<EpisodeProgress> {
    Ok(EpisodeProgress {
        episode: EpisodeId(row.get::<_, i64>("episode")? as u64),
        podcast: PodcastId(row.get::<_, i64>("podcast")? as u64),
        position: duration(row.get("position")?),
        duration: duration(row.get("duration")?),
        finished: row.get("finished")?,
        at: row.get("at")?,
    })
}

/// Skips rows with values that are unknown here, because another version may have
/// written them.
pub(super) fn known<T>(
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> impl Iterator<Item = rusqlite::Result<T>> {
    rows.filter(|row| match row {
        Err(error @ rusqlite::Error::FromSqlConversionFailure(..)) => {
            log::warn!("skipped an unknown list: {error}");
            false
        }
        _ => true,
    })
}

pub(super) fn json(value: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}

pub(super) fn from_json<T: DeserializeOwned>(row: &Row<'_>, at: usize) -> rusqlite::Result<T> {
    let text = row.get_ref(at)?;
    serde_json::from_str(text.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(at, text.data_type(), error.into())
    })
}
