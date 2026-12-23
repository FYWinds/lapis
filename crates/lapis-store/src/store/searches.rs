use std::sync::Arc;

use rusqlite::{Connection, params};

use super::Profile;
use crate::Reply;

/// The number of searches that are shown. Searches that the user cannot see are
/// not kept.
const KEPT: u32 = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastSearch {
    pub words: Arc<str>,
    pub at: i64,
}

impl Profile {
    /// Returns the searches, latest first.
    pub fn searches(&self) -> Reply<Vec<PastSearch>> {
        self.run(|file, owner| {
            let mut query = file.prepare_cached(
                "SELECT words, at FROM searches WHERE owner = ? ORDER BY at DESC",
            )?;
            let rows = query.query_map([owner], |row| {
                Ok(PastSearch {
                    words: row.get(0)?,
                    at: row.get(1)?,
                })
            })?;
            rows.collect()
        })
    }

    pub fn add_search(&self, words: &str) -> Reply<()> {
        let words = words.trim();
        let search = (!words.is_empty()).then(|| PastSearch {
            words: words.into(),
            at: self.now(),
        });
        self.restore_searches(search)
    }

    /// Restores removed or cleared searches at their old positions.
    pub fn restore_searches(&self, searches: impl IntoIterator<Item = PastSearch>) -> Reply<()> {
        let searches: Vec<_> = searches.into_iter().collect();
        self.run(move |file, owner| {
            let change = file.transaction()?;
            for PastSearch { words, at } in searches {
                change
                    .prepare_cached(
                        "INSERT INTO searches VALUES (?, ?, ?)
                         ON CONFLICT DO UPDATE SET at = max(at, excluded.at)",
                    )?
                    .execute(params![owner, words, at])?;
            }
            trim(&change, owner)?;
            change.commit()
        })
    }

    pub fn remove_search(&self, words: &str) -> Reply<()> {
        let words: Arc<str> = words.into();
        self.run(move |file, owner| {
            file.execute(
                "DELETE FROM searches WHERE owner = ? AND words = ?",
                params![owner, words],
            )?;
            Ok(())
        })
    }

    pub fn clear_searches(&self) -> Reply<()> {
        self.run(|file, owner| {
            file.execute("DELETE FROM searches WHERE owner = ?", [owner])?;
            Ok(())
        })
    }
}

fn trim(file: &Connection, owner: i64) -> rusqlite::Result<()> {
    file.prepare_cached(
        "DELETE FROM searches WHERE owner = ?1 AND words NOT IN
         (SELECT words FROM searches WHERE owner = ?1 ORDER BY at DESC LIMIT ?2)",
    )?
    .execute([owner, KEPT.into()])?;
    Ok(())
}
