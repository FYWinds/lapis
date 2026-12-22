//! Where things were left.

use std::time::Duration;

use lapis_model::{EpisodeId, Origin, PodcastId, Track};
use rusqlite::{OptionalExtension, Row, params};

use super::{Profile, duration, millis};
use crate::Reply;

/// Less than this at the beginning is not listening yet.
const BEGUN: Duration = Duration::from_secs(5);
/// Less than this at the end is not worth coming back for.
const REST: Duration = Duration::from_secs(15);
/// Lists that are remembered.
const LISTS: u32 = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EpisodeProgress {
    pub episode: EpisodeId,
    pub podcast: PodcastId,
    pub position: Duration,
    /// Of the whole episode.
    pub duration: Duration,
    pub finished: bool,
    /// When it was last listened to.
    pub at: i64,
}

impl EpisodeProgress {
    /// Where to go on: what was finished begins again.
    pub fn resume_at(&self) -> Duration {
        if self.finished {
            Duration::ZERO
        } else {
            self.position
        }
    }
}

/// Where a list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListSpot {
    pub track: Track,
    /// Which one of the list it is, counted from zero.
    pub index: u32,
    pub count: u32,
    /// In the track.
    pub position: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListProgress {
    pub origin: Origin,
    pub spot: ListSpot,
    /// When it was last listened to.
    pub at: i64,
}

impl Profile {
    /// Cheap enough for every few seconds. The first five seconds of an episode
    /// change nothing, and with less than fifteen left it is finished.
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
            finished: position + REST > duration,
            at: self.now(),
        };
        self.put_episodes((position >= BEGUN).then_some(progress))
    }

    /// Puts an episode back to how it was, after [`Self::finish_episode`] or
    /// [`Self::forget_episode`].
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

    /// The user has heard enough of an episode that was begun.
    pub fn finish_episode(&self, episode: EpisodeId) -> Reply<()> {
        self.run(move |file, owner| {
            file.execute(
                "UPDATE episodes SET finished = 1 WHERE owner = ? AND episode = ?",
                [owner, episode.0 as i64],
            )?;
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

    /// Those of the episodes that were listened to, in any order.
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

    /// Every episode of a podcast that was listened to, the latest first.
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

    /// What can be gone on with, the latest first.
    pub fn unfinished_episodes(&self, limit: u32) -> Reply<Vec<EpisodeProgress>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT * FROM episodes WHERE owner = ? AND finished = 0
                 ORDER BY at DESC LIMIT ?",
            )?;
            query.query_map([owner, limit.into()], episode)?.collect()
        })
    }

    /// Notes how far a playlist or an album was played. As cheap as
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
                .prepare_cached("REPLACE INTO lists VALUES (?, ?, ?, ?, ?, ?, ?)")?
                .execute(params![
                    owner,
                    json(&origin)?,
                    json(&spot.track)?,
                    spot.index,
                    spot.count,
                    millis(spot.position),
                    at,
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

    /// It was played to its end, or is gone.
    pub fn forget_list(&self, origin: Origin) -> Reply<()> {
        self.run(move |file, owner| {
            file.execute(
                "DELETE FROM lists WHERE owner = ? AND origin = ?",
                params![owner, json(&origin)?],
            )?;
            Ok(())
        })
    }

    /// The latest first.
    pub fn lists(&self, limit: u32) -> Reply<Vec<ListProgress>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT origin, track, number, count, position, at FROM lists
                 WHERE owner = ? ORDER BY at DESC LIMIT ?",
            )?;
            let rows = query.query_map([owner, limit.into()], |row| {
                Ok(ListProgress {
                    origin: from_json(row, 0)?,
                    spot: ListSpot {
                        track: from_json(row, 1)?,
                        index: row.get(2)?,
                        count: row.get(3)?,
                        position: duration(row.get(4)?),
                    },
                    at: row.get(5)?,
                })
            })?;
            rows.collect()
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

fn json(value: &impl serde::Serialize) -> rusqlite::Result<String> {
    serde_json::to_string(value)
        .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))
}

fn from_json<T: serde::de::DeserializeOwned>(row: &Row<'_>, at: usize) -> rusqlite::Result<T> {
    let text = row.get_ref(at)?;
    serde_json::from_str(text.as_str()?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(at, text.data_type(), error.into())
    })
}
