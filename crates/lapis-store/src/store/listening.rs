use std::{ops::Range, time::Duration};

use lapis_model::{SongId, Track};
use rusqlite::params;

use super::{Profile, duration, millis};
use crate::Reply;

/// Listening for this long counts as having played something, or for half of it
/// if it is short.
const COUNTS: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongPlays {
    pub song: SongId,
    /// How many times. Skipping through does not count, but its time does.
    pub times: u32,
    pub listened: Duration,
}

impl Profile {
    /// Notes that something was played until now: `listened` is the time with
    /// sound, `duration` the length of the whole track. A file that is known to
    /// be a song of the service should be given as that: a [`Track::File`] adds
    /// to the time, but is not among the [`Self::most_played`].
    pub fn add_play(&self, track: Track, listened: Duration, duration: Duration) -> Reply<()> {
        let at = self.now();
        self.run(move |file, owner| {
            if listened.is_zero() {
                return Ok(());
            }
            let song = match track {
                Track::Song(id) if id.0 != 0 => Some(id.0 as i64),
                Track::Song(_) | Track::Episode(_) | Track::File(_) => None,
            };
            let counts = listened >= COUNTS.min(duration / 2);
            file.execute(
                "INSERT INTO plays VALUES (?, ?, ?, ?, ?)",
                params![owner, at, song, millis(listened), counts],
            )?;
            Ok(())
        })
    }

    /// How long something was heard, podcasts and files too, between each of the times
    /// and the next one. For days, give the midnights around them: only the
    /// caller knows where on earth it is.
    pub fn listening_time(&self, times: Vec<i64>) -> Reply<Vec<Duration>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT coalesce(sum(listened), 0) FROM plays
                 WHERE owner = ? AND at >= ? AND at < ?",
            )?;
            times
                .windows(2)
                .map(|span| {
                    query.query_row([owner, span[0], span[1]], |row| row.get(0).map(duration))
                })
                .collect()
        })
    }

    /// The songs that were played most within a time.
    pub fn most_played(&self, within: Range<i64>, limit: u32) -> Reply<Vec<SongPlays>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT song, sum(counts) AS times, sum(listened) AS total FROM plays
                 WHERE owner = ? AND at >= ? AND at < ? AND song IS NOT NULL
                 GROUP BY song HAVING times > 0
                 ORDER BY times DESC, total DESC, song LIMIT ?",
            )?;
            let rows = query.query_map([owner, within.start, within.end, limit.into()], |row| {
                Ok(SongPlays {
                    song: SongId(row.get::<_, i64>(0)? as u64),
                    times: row.get(1)?,
                    listened: duration(row.get(2)?),
                })
            })?;
            rows.collect()
        })
    }
}
