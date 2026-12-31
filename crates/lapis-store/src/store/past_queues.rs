use std::{sync::Arc, time::Duration};

use lapis_model::{Origin, Track};
use rusqlite::{OptionalExtension, params};

use super::{
    Profile, SavedQueue, duration, millis,
    progress::{from_json, json, known},
};
use crate::Reply;

/// The number of queues that are shown. Older ones are not kept.
const KEPT: u32 = 5;

/// A queue that was replaced by another one, without its tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastQueue {
    /// Identifies the saved tracks; see [`Profile::past_queue`].
    pub id: i64,
    pub about: QueueSummary,
    /// When it was replaced.
    pub at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueSummary {
    /// The list it was started with.
    pub origin: Origin,
    pub name: Arc<str>,
    /// The current track.
    pub track: Track,
    /// Index of the current track in the playback order, starting at zero.
    pub index: u32,
    pub count: u32,
    /// The tracks were chosen by heartbeat mode.
    pub is_heartbeat: bool,
}

impl Profile {
    /// Saves a queue that was replaced. Only the latest one of every list is
    /// kept.
    pub fn save_past_queue(
        &self,
        about: QueueSummary,
        data: Vec<u8>,
        position: Duration,
    ) -> Reply<()> {
        let at = self.now();
        self.run(move |file, owner| {
            let change = file.transaction()?;
            forget(&change, owner, about.origin, &about.name)?;
            change.execute(
                "INSERT INTO past_queues
                 (owner, origin, name, track, number, count, heartbeat, position, at, data)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    owner,
                    json(&about.origin)?,
                    about.name,
                    json(&about.track)?,
                    about.index,
                    about.count,
                    about.is_heartbeat,
                    millis(position),
                    at,
                    data,
                ],
            )?;
            change.execute(
                "DELETE FROM past_queues WHERE owner = ?1 AND id NOT IN
                 (SELECT id FROM past_queues WHERE owner = ?1 ORDER BY id DESC LIMIT ?2)",
                [owner, KEPT.into()],
            )?;
            change.commit()
        })
    }

    /// Returns the queues, latest first. Fast, regardless of their length.
    pub fn past_queues(&self) -> Reply<Vec<PastQueue>> {
        self.run(|file, owner| {
            let mut query = file.prepare_cached(
                "SELECT id, origin, name, track, number, count, heartbeat, at
                 FROM past_queues WHERE owner = ? ORDER BY id DESC",
            )?;
            let rows = query.query_map([owner], |row| {
                Ok(PastQueue {
                    id: row.get(0)?,
                    about: QueueSummary {
                        origin: from_json(row, 1)?,
                        name: row.get(2)?,
                        track: from_json(row, 3)?,
                        index: row.get(4)?,
                        count: row.get(5)?,
                        is_heartbeat: row.get(6)?,
                    },
                    at: row.get(7)?,
                })
            })?;
            known(rows).collect()
        })
    }

    /// Returns the tracks of a queue. `None` if it is no longer kept.
    pub fn past_queue(&self, id: i64) -> Reply<Option<SavedQueue>> {
        self.run(move |file, owner| {
            file.query_row(
                "SELECT data, position FROM past_queues WHERE owner = ? AND id = ?",
                [owner, id],
                |row| {
                    Ok(SavedQueue {
                        data: row.get(0)?,
                        position: duration(row.get(1)?),
                    })
                },
            )
            .optional()
        })
    }

    /// Removes the queue that was started with this list.
    pub fn forget_past_queue(&self, origin: Origin, name: Arc<str>) -> Reply<()> {
        self.run(move |file, owner| forget(file, owner, origin, &name))
    }
}

fn forget(
    file: &rusqlite::Connection,
    owner: i64,
    origin: Origin,
    name: &str,
) -> rusqlite::Result<()> {
    file.execute(
        "DELETE FROM past_queues WHERE owner = ? AND origin = ? AND (name = ? OR NOT ?)",
        params![owner, json(&origin)?, name, origin.is_shared()],
    )?;
    Ok(())
}
