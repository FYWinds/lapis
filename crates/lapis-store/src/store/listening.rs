use std::{ops::Range, time::Duration};

use lapis_model::{SongId, Track};
use rusqlite::params;

use super::{Profile, duration, millis};
use crate::Reply;

/// Something counts as played after this much listening time, or after half of
/// its duration if that is shorter.
const COUNTS: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SongPlays {
    pub song: SongId,
    /// Number of plays. A skipped song does not count, but its time does.
    pub times: u32,
    pub listened: Duration,
}

impl Profile {
    /// Records that something was played until now. `listened` is the time with
    /// audio, and `duration` is the length of the whole track. If a file is known
    /// to be a song of the service, pass the song. A [`Track::File`] adds to the
    /// listening time, but is not included in [`Self::most_played`].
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

    /// Returns the listening time between each of the times and the next one,
    /// including podcasts and files. For days, pass the midnights around them,
    /// because only the caller knows the time zone.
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

    /// Returns the most played songs within a time range.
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
