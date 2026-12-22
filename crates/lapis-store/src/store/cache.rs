//! Content of the service, to be shown before it answers and when it cannot be
//! reached.
//!
//! It is kept per account, because what may be played depends on that. Content
//! in a form this version does not know counts as not there.

use std::{marker::PhantomData, sync::Arc};

use lapis_model::{
    Album, AlbumId, AlbumSummary, Artist, ArtistId, ArtistSummary, ChartGroup, DailySong, Episode,
    EpisodeId, HomeKind, HomeSection, Lyrics, Page, Playlist, PlaylistId, PlaylistSummary, Podcast,
    PodcastId, PodcastSummary, Song, SongId,
};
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

/// Names something in the cache and says what it is. Songs, episodes and
/// playlists have no keys but methods of their own.
pub struct CacheKey<T> {
    name: String,
    of: PhantomData<fn() -> T>,
}

impl<T> CacheKey<T> {
    fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            of: PhantomData,
        }
    }

    /// For what is not listed here.
    pub fn other(name: &str) -> Self {
        Self::new(format!("other/{name}"))
    }
}

impl CacheKey<Option<HomeSection>> {
    /// Exactly what was answered, also that there is no such section.
    pub fn home(kind: HomeKind) -> Self {
        // These names are in files.
        let kind = match kind {
            HomeKind::Today => "today",
            HomeKind::Playlists => "playlists",
            HomeKind::SimilarSongs => "similar_songs",
            HomeKind::StyleSongs => "style_songs",
            HomeKind::MemberSongs => "member_songs",
            HomeKind::NewReleases => "new_releases",
            HomeKind::MusicEpisodes => "music_episodes",
            HomeKind::EpisodePicks => "episode_picks",
        };
        Self::new(format!("home/{kind}"))
    }
}

impl CacheKey<Vec<DailySong>> {
    pub fn daily_songs() -> Self {
        Self::new("daily_songs")
    }
}

impl CacheKey<Vec<ChartGroup>> {
    pub fn charts() -> Self {
        Self::new("charts")
    }
}

impl CacheKey<Album> {
    pub fn album(id: AlbumId) -> Self {
        Self::new(album_key(id))
    }
}

impl CacheKey<Artist> {
    pub fn artist(id: ArtistId) -> Self {
        Self::new(format!("artist/{id}"))
    }
}

impl CacheKey<Podcast> {
    pub fn podcast(id: PodcastId) -> Self {
        Self::new(podcast_key(id))
    }
}

impl CacheKey<Page<Episode>> {
    /// The first page, the latest episode first.
    pub fn podcast_episodes(id: PodcastId) -> Self {
        Self::new(format!("podcast_episodes/{id}"))
    }
}

impl CacheKey<Lyrics> {
    pub fn lyrics(song: SongId) -> Self {
        Self::new(format!("lyrics/{song}"))
    }
}

impl CacheKey<Vec<PlaylistSummary>> {
    pub fn my_playlists() -> Self {
        Self::new("my_playlists")
    }
}

impl CacheKey<Vec<SongId>> {
    pub fn liked_songs() -> Self {
        Self::new("liked_songs")
    }
}

impl CacheKey<Vec<AlbumSummary>> {
    pub fn saved_albums() -> Self {
        Self::new("saved_albums")
    }
}

impl CacheKey<Vec<ArtistSummary>> {
    pub fn followed_artists() -> Self {
        Self::new("followed_artists")
    }
}

impl CacheKey<Vec<PodcastSummary>> {
    pub fn my_podcasts() -> Self {
        Self::new("my_podcasts")
    }
}

impl Profile {
    pub fn cache<T: Serialize + Send + 'static>(&self, key: CacheKey<T>, value: T) -> Reply<()> {
        self.write_cache(move |cache| cache.put(&key.name, &value))
    }

    /// However old it is.
    pub fn cached<T>(&self, key: CacheKey<T>) -> Reply<Option<Cached<T>>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.read_cache(move |cache| cache.get(&key.name))
    }

    /// Without the ones that only a file on this machine has.
    pub fn cache_songs(&self, songs: Vec<Song>) -> Reply<()> {
        self.write_cache(move |cache| cache.put_songs(&songs))
    }

    /// Like [`Catalog::songs`](lapis_model::Catalog::songs): in the order asked
    /// for, without the ones that are not there.
    pub fn cached_songs(&self, ids: Vec<SongId>) -> Reply<Vec<Song>> {
        self.read_cache(move |cache| cache.get_all(ids.into_iter().map(song_key)))
    }

    /// Of episodes that are played, at least: [`Self::unfinished_episodes`]
    /// finds them here.
    pub fn cache_episodes(&self, episodes: Vec<Episode>) -> Reply<()> {
        self.write_cache(move |cache| {
            episodes
                .iter()
                .try_for_each(|episode| cache.put(&episode_key(episode.id), episode))
        })
    }

    /// Like [`Self::cached_songs`].
    pub fn cached_episodes(&self, ids: Vec<EpisodeId>) -> Reply<Vec<Episode>> {
        self.read_cache(move |cache| cache.get_all(ids.into_iter().map(episode_key)))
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
            playlist.value.songs =
                cache.get_all(entries.iter().map(|entry| song_key(entry.song)))?;
            Ok(Some(playlist))
        })
    }

    fn write_cache(
        &self,
        work: impl FnOnce(&mut Writer<'_>) -> rusqlite::Result<()> + Send + 'static,
    ) -> Reply<()> {
        let now = self.now();
        let limit = self.store.cache_limit;
        let owner = self.owner;
        self.store.cache.run(move |file| {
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

    pub(super) fn read_cache<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Reader<'_>) -> rusqlite::Result<T> + Send + 'static,
    ) -> Reply<T> {
        let now = self.now();
        let owner = self.owner;
        self.store.cache.run(move |file| {
            let (found, used) = {
                let mut reader = Reader {
                    get: file.prepare_cached(
                        "SELECT id, data, saved_at, used_at FROM cache WHERE owner = ? AND key = ?",
                    )?,
                    owner,
                    now,
                    used: Vec::new(),
                };
                (work(&mut reader)?, reader.used)
            };
            // What was found is good all the same.
            if let Err(error) = note_use(file, now, &used) {
                log::warn!("cannot note what was used in the cache: {error}");
            }
            Ok(found)
        })
    }
}

fn note_use(file: &mut Connection, now: i64, used: &[i64]) -> rusqlite::Result<()> {
    if used.is_empty() {
        return Ok(());
    }
    let change = file.transaction()?;
    for id in used {
        change
            .prepare_cached("UPDATE cache SET used_at = ? WHERE id = ?")?
            .execute([now, *id])?;
    }
    change.commit()
}

fn song_key(id: SongId) -> String {
    format!("song/{id}")
}

pub(super) fn episode_key(id: EpisodeId) -> String {
    format!("episode/{id}")
}

pub(super) fn album_key(id: AlbumId) -> String {
    format!("album/{id}")
}

pub(super) fn podcast_key(id: PodcastId) -> String {
    format!("podcast/{id}")
}

pub(super) fn playlist_key(id: PlaylistId) -> String {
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
            // They all have the same number.
            .filter(|song| song.id != SongId(0))
            .try_for_each(|song| self.put(&song_key(song.id), song))
    }
}

pub(super) struct Reader<'a> {
    get: CachedStatement<'a>,
    owner: i64,
    now: i64,
    /// The rows whose use has to be noted.
    used: Vec<i64>,
}

impl Reader<'_> {
    pub fn get<T: DeserializeOwned>(&mut self, key: &str) -> rusqlite::Result<Option<Cached<T>>> {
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

    fn get_all<T: DeserializeOwned>(
        &mut self,
        keys: impl Iterator<Item = String>,
    ) -> rusqlite::Result<Vec<T>> {
        let mut found = Vec::new();
        for key in keys {
            found.extend(self.get(&key)?.map(|cached| cached.value));
        }
        Ok(found)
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
