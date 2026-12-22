use std::time::Duration;

use rusqlite::{OptionalExtension, params};

use super::{Profile, duration, millis};
use crate::Reply;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedQueue {
    /// Exactly what was saved.
    pub data: Vec<u8>,
    /// In the current track.
    pub position: Duration,
}

impl Profile {
    /// For when the queue is another one, or goes on to another track. In
    /// between, [`Self::save_position`] is enough.
    pub fn save_queue(&self, data: Vec<u8>, position: Duration) -> Reply<()> {
        self.run(move |file, owner| {
            let change = file.transaction()?;
            change
                .prepare_cached("REPLACE INTO queues VALUES (?, ?)")?
                .execute(params![owner, data])?;
            change
                .prepare_cached("REPLACE INTO queue_positions VALUES (?, ?)")?
                .execute([owner, millis(position)])?;
            change.commit()
        })
    }

    /// Cheap, however long the queue is. It belongs to the queue that was saved
    /// last.
    pub fn save_position(&self, position: Duration) -> Reply<()> {
        self.run(move |file, owner| {
            file.prepare_cached("REPLACE INTO queue_positions VALUES (?, ?)")?
                .execute([owner, millis(position)])?;
            Ok(())
        })
    }

    pub fn queue(&self) -> Reply<Option<SavedQueue>> {
        self.run(|file, owner| {
            file.query_row(
                "SELECT data, position FROM queues JOIN queue_positions USING (owner)
                 WHERE owner = ?",
                [owner],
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
}
