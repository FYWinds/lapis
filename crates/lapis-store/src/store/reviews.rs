use std::collections::HashMap;

use lapis_model::{PlaylistId, SongId};

use super::Profile;
use crate::Reply;

/// What the user has decided about a song while reviewing a playlist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Verdict {
    Keep,
    /// Remove it from the playlist. Not done yet.
    Remove,
    /// Add it to another playlist. Not done yet.
    Add(PlaylistId),
}

impl Verdict {
    const KEEP: i64 = 0;
    const REMOVE: i64 = -1;

    fn number(self) -> i64 {
        match self {
            Self::Keep => Self::KEEP,
            Self::Remove => Self::REMOVE,
            Self::Add(playlist) => playlist.0 as i64,
        }
    }

    fn of(number: i64) -> Self {
        match number {
            Self::KEEP => Self::Keep,
            Self::REMOVE => Self::Remove,
            playlist => Self::Add(PlaylistId(playlist as u64)),
        }
    }
}

impl Profile {
    pub fn verdicts(&self, playlist: PlaylistId) -> Reply<HashMap<SongId, Verdict>> {
        self.run(move |file, owner| {
            let mut query = file.prepare_cached(
                "SELECT song, verdict FROM reviews WHERE owner = ? AND playlist = ?",
            )?;
            let rows = query.query_map([owner, playlist.0 as i64], |row| {
                Ok((
                    SongId(row.get::<_, i64>(0)? as u64),
                    Verdict::of(row.get(1)?),
                ))
            })?;
            rows.collect()
        })
    }

    /// `None` removes the verdict about a song.
    pub fn save_verdicts(
        &self,
        playlist: PlaylistId,
        verdicts: Vec<(SongId, Option<Verdict>)>,
    ) -> Reply<()> {
        self.run(move |file, owner| {
            let playlist = playlist.0 as i64;
            let change = file.transaction()?;
            for (song, verdict) in verdicts {
                let song = song.0 as i64;
                match verdict {
                    Some(verdict) => change
                        .prepare_cached("REPLACE INTO reviews VALUES (?, ?, ?, ?)")?
                        .execute([owner, playlist, song, verdict.number()])?,
                    None => change
                        .prepare_cached(
                            "DELETE FROM reviews WHERE owner = ? AND playlist = ? AND song = ?",
                        )?
                        .execute([owner, playlist, song])?,
                };
            }
            change.commit()
        })
    }

    pub fn clear_verdicts(&self, playlist: PlaylistId) -> Reply<()> {
        self.run(move |file, owner| {
            file.execute(
                "DELETE FROM reviews WHERE owner = ? AND playlist = ?",
                [owner, playlist.0 as i64],
            )?;
            Ok(())
        })
    }
}
