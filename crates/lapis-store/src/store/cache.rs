//! Content from the service, shown before the service answers and when it cannot
//! be reached.
//!
//! Every account has its own cache, because it determines what can be played.
//! Content in a format that this version does not know is treated as missing.

use std::{collections::HashMap, marker::PhantomData, sync::Arc, time::Duration};

use jiff::civil::Date;
use lapis_model::{
    Album, AlbumId, AlbumSummary, Artist, ArtistId, ArtistRef, ArtistSummary, Artwork, ChartGroup,
    CloudFiles, DailySong, Episode, EpisodeId, HomeKind, HomeSection, Lyrics, Page, Person, Played,
    Playlist, PlaylistId, PlaylistSummary, Podcast, PodcastCategory, PodcastCategoryId, PodcastId,
    PodcastSummary, RankedSong, RankingSpan, Song, SongId, SongMemory, SongTagGroup, SongWiki,
    StyleDaily, StyleGroup, TagGroup, UserId, UserProfile,
};
use rusqlite::{CachedStatement, Connection, OptionalExtension, params};
use serde::{Serialize, de::DeserializeOwned};

use super::{Pin, Profile, give_back};
use crate::Reply;

/// How often the use of an entry is recorded, in milliseconds. This is precise
/// enough to decide which entries to evict first.
const NOTED: i64 = 60 * 60 * 1000;

/// How long to trust that a song has no known chorus.
const NO_CHORUS: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cached<T> {
    pub value: T,
    pub saved_at: i64,
}

impl<T> Cached<T> {
    /// Whether it was saved at most `age` ago. Always false if the clock was set
    /// back since then.
    pub fn is_within(&self, age: Duration) -> bool {
        let gone = super::now() - self.saved_at;
        u64::try_from(gone).is_ok_and(|gone| Duration::from_millis(gone) <= age)
    }
}

/// The name and type of an entry in the cache. Songs, episodes and playlists have
/// their own methods instead of keys.
pub struct CacheKey<T> {
    pub(super) name: String,
    of: PhantomData<fn() -> T>,
}

impl<T> CacheKey<T> {
    pub(super) fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            of: PhantomData,
        }
    }
}

macro_rules! keys {
    ($($(#[$doc:meta])* $key:ident($($id:ident: $of:ty)?) -> $what:ty = $name:literal;)*) => {
        $(impl CacheKey<$what> {
            $(#[$doc])*
            pub fn $key($($id: $of)?) -> Self {
                Self::new(format!($name))
            }
        })*
    };
}

keys! {
    daily_songs() -> Vec<DailySong> = "daily_songs";
    past_days() -> Vec<Date> = "past_days";
    past_daily(day: Date) -> Vec<DailySong> = "past_daily/{day}";
    /// The styles to choose from for the daily songs.
    daily_styles() -> Vec<StyleGroup> = "daily_styles";
    style_daily() -> StyleDaily = "style_daily";
    charts() -> Vec<ChartGroup> = "charts";
    album(id: AlbumId) -> Album = "album/{id}";
    /// The artists of an album. `None` if the album no longer exists.
    album_artists(id: AlbumId) -> Option<Arc<[ArtistRef]>> = "album_artists/{id}";
    /// The service was asked for this song, but did not provide a release date.
    no_release_date(song: SongId) -> () = "no_release_date/{song}";
    artist(id: ArtistId) -> Artist = "artist/{id}";
    /// The picture of an artist, for places that show nothing else about them.
    portrait(id: ArtistId) -> Artwork = "portrait/{id}";
    /// The first page.
    artist_songs(id: ArtistId) -> Page<Song> = "artist_songs/{id}";
    /// The first page.
    artist_albums(id: ArtistId) -> Page<AlbumSummary> = "artist_albums/{id}";
    similar_artists(id: ArtistId) -> Vec<ArtistSummary> = "similar_artists/{id}";
    similar_songs(id: SongId) -> Vec<Song> = "similar_songs/{id}";
    lyrics(song: SongId) -> Lyrics = "lyrics/{song}";
    song_wiki(song: SongId) -> SongWiki = "song_wiki/{song}";
    song_memory(song: SongId) -> Option<SongMemory> = "song_memory/{song}";
    /// The text for the tags of a file. `None` if the service has none.
    lyric_text(song: SongId) -> Option<Arc<str>> = "lyric_text/{song}";
    /// For a song that only exists in the cloud drive of the account.
    cloud_lyrics(song: SongId) -> Lyrics = "cloud_lyrics/{song}";
    /// The titles and first artists of songs, and whether they were found to be
    /// sung in Japanese. Only for songs where nothing else provides this.
    sung_scripts() -> Vec<(Arc<str>, Arc<str>, bool)> = "sung_scripts";
    /// The first page.
    cloud_files() -> CloudFiles = "cloud_files";

    /// The available tags for playlists.
    playlist_tags() -> Vec<TagGroup> = "playlist_tags";
    tagged_playlists(tag: &str) -> Vec<PlaylistSummary> = "tagged_playlists/{tag}";
    /// The tags of the songs in a playlist.
    song_tags(id: PlaylistId) -> Vec<SongTagGroup> = "song_tags/{id}";

    podcast(id: PodcastId) -> Podcast = "podcast/{id}";
    /// The first page, the latest episode first.
    podcast_episodes(id: PodcastId) -> Page<Episode> = "podcast_episodes/{id}";
    /// The first page, the earliest episode first.
    earliest_episodes(id: PodcastId) -> Page<Episode> = "earliest_episodes/{id}";
    /// The first page.
    podcast_updates() -> Page<Episode> = "podcast_updates";
    podcast_categories() -> Vec<PodcastCategory> = "podcast_categories";
    top_podcasts() -> Vec<PodcastSummary> = "top_podcasts";
    top_episodes() -> Vec<Episode> = "top_episodes";

    my_playlists() -> Vec<PlaylistSummary> = "my_playlists";
    liked_songs() -> Vec<SongId> = "liked_songs";
    saved_albums() -> Vec<AlbumSummary> = "saved_albums";
    followed_artists() -> Vec<ArtistSummary> = "followed_artists";
    followed_users() -> Vec<Person> = "followed_users";
    my_podcasts() -> Vec<PodcastSummary> = "my_podcasts";

    recent_songs() -> Vec<Played<Song>> = "recent_songs";
    recent_playlists() -> Vec<Played<PlaylistSummary>> = "recent_playlists";
    recent_albums() -> Vec<Played<AlbumSummary>> = "recent_albums";
    recent_podcasts() -> Vec<Played<PodcastSummary>> = "recent_podcasts";
    recent_episodes() -> Vec<Played<Episode>> = "recent_episodes";

    user(id: UserId) -> UserProfile = "user/{id}";
    user_playlists(id: UserId) -> Vec<PlaylistSummary> = "user_playlists/{id}";
    /// The users that this user follows.
    user_follows(id: UserId) -> Vec<Person> = "user_follows/{id}";
    /// When the service last reported who is signed in.
    account_seen() -> () = "account_seen";
}

impl CacheKey<Option<HomeSection>> {
    /// The exact answer, which can also be that there is no such section.
    pub fn home(kind: HomeKind) -> Self {
        // These names are stored in the cache file.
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

impl CacheKey<Vec<RankedSong>> {
    pub fn listening_ranking(id: UserId, span: RankingSpan) -> Self {
        // These names are stored in the cache file.
        let span = match span {
            RankingSpan::Week => "week",
            RankingSpan::AllTime => "all_time",
        };
        Self::new(format!("listening_ranking/{id}/{span}"))
    }
}

impl CacheKey<Page<PodcastSummary>> {
    /// The first page of a category or of one of its parts.
    pub fn podcasts_in(category: &PodcastCategoryId, part: Option<&PodcastCategoryId>) -> Self {
        Self::new(match part {
            Some(part) => format!("podcasts_in/{category}/{part}"),
            None => format!("podcasts_in/{category}"),
        })
    }
}

impl CacheKey<String> {
    /// The name of a pinned item. `None` for pages of the app, whose names are
    /// fixed.
    pub fn pin_name(pin: Pin) -> Option<Self> {
        let name = match pin {
            Pin::Playlist(id) | Pin::Chart(id) => format!("name/playlist/{id}"),
            Pin::Album(id) => format!("name/album/{id}"),
            Pin::Artist(id) => format!("name/artist/{id}"),
            Pin::Podcast(id) => format!("name/podcast/{id}"),
            _ => return None,
        };
        Some(Self::new(name))
    }
}

impl Profile {
    pub fn cache<T: Serialize + Send + 'static>(&self, key: CacheKey<T>, value: T) -> Reply<()> {
        self.write_cache(move |cache| cache.put(&key.name, &value))
    }

    /// Returns the cached value, however old it is.
    pub fn cached<T>(&self, key: CacheKey<T>) -> Reply<Option<Cached<T>>>
    where
        T: DeserializeOwned + Send + 'static,
    {
        self.read_cache(move |cache| cache.get(&key.name))
    }

    /// Songs that only exist in a local file are not cached.
    pub fn cache_songs(&self, songs: Vec<Song>) -> Reply<()> {
        self.write_cache(move |cache| cache.put_songs(&songs))
    }

    /// Like [`Catalog::songs`](lapis_model::Catalog::songs): in the requested
    /// order, without the songs that are missing.
    pub fn cached_songs(&self, ids: Vec<SongId>) -> Reply<Vec<Cached<Song>>> {
        self.read_cache(move |cache| cache.get_all(ids.into_iter().map(song_key)))
    }

    /// `None` for songs that have no known chorus.
    pub fn cache_choruses(&self, starts: HashMap<SongId, Option<Duration>>) -> Reply<()> {
        self.write_cache(move |cache| {
            (starts.iter()).try_for_each(|(song, start)| {
                let millis = start.map(|start| start.as_millis() as u64);
                cache.put(&chorus_key(*song), &millis)
            })
        })
    }

    /// Returns where the choruses of songs start, without the songs that are
    /// missing.
    pub fn cached_choruses(&self, songs: Vec<SongId>) -> Reply<HashMap<SongId, Option<Duration>>> {
        self.read_cache(move |cache| {
            let mut starts = HashMap::new();
            for song in songs {
                let Some(start) = cache.get::<Option<u64>>(&chorus_key(song))? else {
                    continue;
                };
                if start.value.is_some() || start.is_within(NO_CHORUS) {
                    starts.insert(song, start.value.map(Duration::from_millis));
                }
            }
            Ok(starts)
        })
    }

    /// Must be called at least for episodes that are played, because
    /// [`Self::unfinished_episodes`] reads them from the cache.
    pub fn cache_episodes(&self, episodes: Vec<Episode>) -> Reply<()> {
        self.write_cache(move |cache| {
            episodes
                .iter()
                .try_for_each(|episode| cache.put(&episode_key(episode.id), episode))
        })
    }

    /// Like [`Self::cached_songs`].
    pub fn cached_episodes(&self, ids: Vec<EpisodeId>) -> Reply<Vec<Cached<Episode>>> {
        self.read_cache(move |cache| cache.get_all(ids.into_iter().map(episode_key)))
    }

    /// Caches a playlist and the songs that were loaded with it.
    pub fn cache_playlist(&self, mut playlist: Playlist) -> Reply<()> {
        self.write_cache(move |cache| {
            // Stored separately, because other playlists can contain them, too.
            let songs = std::mem::take(&mut playlist.songs);
            cache.put(&playlist_key(playlist.summary.id), &playlist)?;
            cache.put_songs(&songs)
        })
    }

    /// A cached playlist with its entries, without looking up the songs.
    pub fn cached_entries(&self, id: PlaylistId) -> Reply<Option<Playlist>> {
        self.read_cache(move |cache| {
            let playlist = cache.get::<Playlist>(&playlist_key(id))?;
            Ok(playlist.map(|playlist| playlist.value))
        })
    }

    /// Includes all of its songs that are cached, even if they were not loaded
    /// with the playlist.
    pub fn cached_playlist(&self, id: PlaylistId) -> Reply<Option<Cached<Playlist>>> {
        self.read_cache(move |cache| {
            let Some(mut playlist) = cache.get::<Playlist>(&playlist_key(id))? else {
                return Ok(None);
            };
            let entries = Arc::clone(&playlist.value.entries);
            let songs = cache.get_all(entries.iter().map(|entry| song_key(entry.song)))?;
            playlist.value.songs = songs.into_iter().map(|song| song.value).collect();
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
            // The result is valid even if this fails.
            if let Err(error) = note_use(file, now, &used) {
                log::warn!("cannot record the use of cache entries: {error}");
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

fn chorus_key(id: SongId) -> String {
    format!("chorus/{id}")
}

pub(super) fn episode_key(id: EpisodeId) -> String {
    format!("episode/{id}")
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
            // Songs that only exist in local files all have this ID.
            .filter(|song| song.id != SongId(0))
            .try_for_each(|song| self.put(&song_key(song.id), song))
    }
}

pub(super) struct Reader<'a> {
    get: CachedStatement<'a>,
    owner: i64,
    now: i64,
    /// The rows whose last use has to be updated.
    used: Vec<i64>,
}

impl Reader<'_> {
    pub fn get<T: DeserializeOwned>(&mut self, key: &str) -> rusqlite::Result<Option<Cached<T>>> {
        let (now, used) = (self.now, &mut self.used);
        let row = self.get.query_row(params![self.owner, key], |row| {
            let Ok(value) = serde_json::from_slice(row.get_ref(1)?.as_blob()?) else {
                return Ok(None);
            };
            // This is also the case if the clock was set back.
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
    ) -> rusqlite::Result<Vec<Cached<T>>> {
        let mut found = Vec::new();
        for key in keys {
            found.extend(self.get(&key)?);
        }
        Ok(found)
    }
}

pub(super) fn size(file: &Connection) -> rusqlite::Result<u64> {
    let sum = "SELECT coalesce(sum(size), 0) FROM cache";
    let size: i64 = file.prepare_cached(sum)?.query_row([], |row| row.get(0))?;
    Ok(size as u64)
}

/// Deletes the least recently used entries.
fn evict(file: &Connection, limit: u64) -> rusqlite::Result<()> {
    if size(file)? <= limit {
        return Ok(());
    }
    // Delete a bit more than necessary, or the next write would evict again.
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
