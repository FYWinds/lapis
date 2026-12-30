use lapis_model::PlaylistId;
use rusqlite::params;

use super::Profile;
use crate::Reply;

impl Profile {
    /// Returns the playlists that the user has added songs to, latest first.
    pub fn additions(&self) -> Reply<Vec<PlaylistId>> {
        self.run(|file, owner| {
            let mut query = file.prepare_cached(
                "SELECT playlist FROM additions WHERE owner = ? ORDER BY at DESC",
            )?;
            let rows =
                query.query_map([owner], |row| Ok(PlaylistId(row.get::<_, i64>(0)? as u64)))?;
            rows.collect()
        })
    }

    /// Records that the user has just added songs to a playlist.
    pub fn note_addition(&self, to: PlaylistId) -> Reply<()> {
        let now = self.now();
        self.run(move |file, owner| {
            file.prepare_cached("REPLACE INTO additions VALUES (?, ?, ?)")?
                .execute(params![owner, to.0 as i64, now])?;
            Ok(())
        })
    }
}
