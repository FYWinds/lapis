//! Content of the service, to be shown before it answers and when it cannot be
//! reached.
//!
//! It is kept per account, because what may be played depends on that. Content
//! in a form this version does not know counts as not there.

use std::sync::Arc;

use lapis_model::{Playlist, PlaylistId, Song, SongId};
use rusqlite::{CachedStatement, Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use super::{Profile, give_back};
use crate::Reply;

/// Looking at something is noted this often, in milliseconds: often enough for
/// deciding what goes first.
const NOTED: i64 = 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached<T> {
    pub value: T,
    pub saved_at: i64,
}

impl Profile {
    /// Keeps anything else than songs and playlists, under a name of the
    /// caller's choice.
    pub fn cache<T: Serialize + Send + 'static>(&self, key: &str, value: T) -> Reply<()> {
        let key = format!("other/{key}");
        self.write_cache(move |cache| cache.put(&key, &value))
    }

    pub fn cached<T>(&self, key: &str) -> Reply<Option<Cached<T>>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        let key = format!("other/{key}");
        self.read_cache(move |cache| cache.get(&key))
    }

    pub fn cache_songs(&self, songs: Vec<Song>) -> Reply<()> {
        self.write_cache(move |cache| cache.put_songs(&songs))
    }

    /// Like [`Catalog::songs`](lapis_model::Catalog::songs): in the order asked
    /// for, without the ones that are not there.
    pub fn cached_songs(&self, ids: Vec<SongId>) -> Reply<Vec<Song>> {
        self.read_cache(move |cache| cache.get_songs(ids))
    }

    /// Keeps a playlist and the songs that came with it.
    pub fn cache_playlist(&self, mut playlist: Playlist) -> Reply<()> {
        self.write_cache(move |cache| {
            // They are kept on their own: other playlists have them, too.
            let songs = std::mem::take(&mut playlist.songs);
            cache.put(&playlist_key(playlist.summary.id), &playlist)?;
            cache.put_songs(&songs)
        })
    }

    /// With all of its songs that are there, not only those that came with it.
    pub fn cached_playlist(&self, id: PlaylistId) -> Reply<Option<Cached<Playlist>>> {
        self.read_cache(move |cache| {
            let Some(mut playlist) = cache.get::<Playlist>(&playlist_key(id))? else {
                return Ok(None);
            };
            let entries = Arc::clone(&playlist.value.entries);
            playlist.value.songs = cache.get_songs(entries.iter().map(|entry| entry.song))?;
            Ok(Some(playlist))
        })
    }

    fn write_cache(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> rusqlite::Result<()> + Send + 'static,
    ) -> Reply<()> {
        let now = self.now();
        let limit = self.store.cache_limit;
        self.run(move |file, owner| {
            let change = file.transaction()?;
            let put = change.prepare_cached(
                "INSERT INTO cache (owner, key, data, size, saved_at, used_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT DO UPDATE SET data = excluded.data, size = excluded.size,
                 saved_at = excluded.saved_at, used_at = excluded.used_at",
            )?;
            let mut writer = Writer {
                put,
                owner,
                now,
                data: Vec::new(),
            };
            work(&mut writer)?;
            drop(writer);
            change.commit()?;
            evict(file, limit)
        })
    }

    fn read_cache<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Reader<'_>) -> rusqlite::Result<T> + Send + 'static,
    ) -> Reply<T> {
        let now = self.now();
        self.run(move |file, owner| {
            let change = file.transaction()?;
            let (found, used) = {
                let mut reader = Reader {
                    get: change.prepare_cached(
                        "SELECT id, data, saved_at, used_at FROM cache WHERE owner = ? AND key = ?",
                    )?,
                    owner,
                    now,
                    used: Vec::new(),
                };
                (work(&mut reader)?, reader.used)
            };
            for id in used {
                change
                    .prepare_cached("UPDATE cache SET used_at = ? WHERE id = ?")?
                    .execute([now, id])?;
            }
            change.commit()?;
            Ok(found)
        })
    }
}

fn song_key(id: SongId) -> String {
    format!("song/{id}")
}

fn playlist_key(id: PlaylistId) -> String {
    format!("playlist/{id}")
}

struct Writer<'a> {
    put: CachedStatement<'a>,
    owner: i64,
    now: i64,
    data: Vec<u8>,
}

impl Writer<'_> {
    fn put(&mut self, key: &str, value: &impl Serialize) -> rusqlite::Result<()> {
        self.data.clear();
        serde_json::to_writer(&mut self.data, value)
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let size = (key.len() + self.data.len()) as i64;
        self.put
            .execute(params![self.owner, key, self.data, size, self.now])?;
        Ok(())
    }

    fn put_songs(&mut self, songs: &[Song]) -> rusqlite::Result<()> {
        songs
            .iter()
            .try_for_each(|song| self.put(&song_key(song.id), song))
    }
}

struct Reader<'a> {
    get: CachedStatement<'a>,
    owner: i64,
    now: i64,
    /// The rows whose use has to be noted.
    used: Vec<i64>,
}

impl Reader<'_> {
    fn get<T: DeserializeOwned>(&mut self, key: &str) -> rusqlite::Result<Option<Cached<T>>> {
        let (now, used) = (self.now, &mut self.used);
        let row = self.get.query_row(params![self.owner, key], |row| {
            let Ok(value) = serde_json::from_slice(row.get_ref(1)?.as_blob()?) else {
                return Ok(None);
            };
            // Also when the clock was set back.
            if !(0..NOTED).contains(&(now - row.get::<_, i64>(3)?)) {
                used.push(row.get(0)?);
            }
            Ok(Some(Cached {
                value,
                saved_at: row.get(2)?,
            }))
        });
        Ok(row.optional()?.flatten())
    }

    fn get_songs(&mut self, ids: impl IntoIterator<Item = SongId>) -> rusqlite::Result<Vec<Song>> {
        let mut songs = Vec::new();
        for id in ids {
            songs.extend(self.get(&song_key(id))?.map(|song| song.value));
        }
        Ok(songs)
    }
}

pub(super) fn size(file: &Connection) -> rusqlite::Result<u64> {
    let sum = "SELECT coalesce(sum(size), 0) FROM cache";
    let size: i64 = file.prepare_cached(sum)?.query_row([], |row| row.get(0))?;
    Ok(size as u64)
}

/// What was not used for longest goes first.
fn evict(file: &Connection, limit: u64) -> rusqlite::Result<()> {
    if size(file)? <= limit {
        return Ok(());
    }
    // A bit more than needed, or it would start again with the next page.
    let keep = limit / 10 * 9;
    file.execute(
        "DELETE FROM cache WHERE id IN (
            SELECT id FROM (
                SELECT id, sum(size) OVER (ORDER BY used_at DESC, id DESC) AS total FROM cache
            ) WHERE total > ?
        )",
        [keep as i64],
    )?;
    give_back(file)
}
