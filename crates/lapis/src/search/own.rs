//! Finds the user's own music by name: the songs they like or have in their own
//! playlists, in files and in the cloud drive, and the playlists, albums and
//! artists they have collected. Only data on this computer is used.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use async_lock::OnceCell;
use gpui::{
    App, AppContext as _, AsyncApp, BackgroundExecutor, Global, SharedString, Subscription, Task,
};
use lapis_files::{Downloaded, FileState, Item, Songs as LocalSongs};
use lapis_find::{Found, Query};
use lapis_model::{
    AlbumSummary, ArtistSummary, BestMatch, PlaylistKind, PlaylistSummary, Song, SongId, Track,
};
use lapis_player::queue::Source;
use lapis_store::{CacheKey, Profile, Reply};

use crate::app::memory;
use crate::data::library::LibraryEvent;
use crate::data::own_files::blocked;
use crate::links;
use crate::pages::files;
use crate::playing::playback;
use crate::services::services;
use crate::text::shell as text;
use crate::things::song_actions::{self, Pick};

/// Songs per read from the cache, so that others can use it in between.
const LOT: usize = 500;

/// One of the user's songs.
#[derive(Clone)]
pub struct OwnSong {
    pub track: Track,
    pub song: Arc<Song>,
    place: Place,
}

/// Where the user has a song. If there are several places, the first of these.
#[derive(Clone)]
enum Place {
    Playlist(Arc<PlaylistSummary>),
    Downloads,
    Local,
    Cloud,
}

impl OwnSong {
    pub fn place(&self) -> SharedString {
        match &self.place {
            Place::Playlist(playlist) if playlist.kind == PlaylistKind::Liked => {
                text::liked_songs().into()
            }
            Place::Playlist(playlist) => playlist.title.clone().into(),
            Place::Downloads | Place::Local | Place::Cloud => self.source().name.into(),
        }
    }

    fn source(&self) -> Source {
        match &self.place {
            Place::Playlist(playlist) => playback::source(playlist),
            Place::Downloads => files::downloads_source(),
            Place::Local => files::local_source(),
            Place::Cloud => files::cloud_source(),
        }
    }

    fn pick(&self) -> Pick {
        Pick {
            track: self.track,
            song: self.song.clone(),
            podcast: None,
        }
    }

    /// Plays the song now and then continues with the queue.
    pub fn play(&self, cx: &mut App) {
        let is_blocked = blocked(self.track, &self.song, cx).is_some();
        match self.track {
            // What the cache says about that may be outdated.
            Track::Song(id) if is_blocked => links::play_song_from(id, self.source(), cx),
            _ => links::play_from(&self.pick(), self.source(), cx),
        }
    }

    pub fn play_next(&self, cx: &mut App) {
        song_actions::play_next(&[self.pick()], self.source(), cx);
    }
}

/// The names to search. It is only in memory while it is needed.
#[derive(Default)]
struct Index {
    songs: Vec<OwnSong>,
    things: Vec<BestMatch>,
}

/// The best matches.
pub struct Few {
    pub items: Vec<Match>,
    /// The number of all matches.
    pub count: usize,
}

pub enum Match {
    Song(OwnSong),
    Thing(BestMatch),
}

/// All matches, the best first.
pub struct All {
    pub songs: Vec<OwnSong>,
    pub things: Vec<BestMatch>,
}

/// How well something matches. The smallest is the best.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    found: Found,
    text: Text,
    part: Part,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Text {
    Name,
    /// The artists or the album.
    Details,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Whole,
    Beginning,
    Other,
}

impl Rank {
    /// `names` and `details` are the texts of one item.
    fn of<'a>(
        query: &Query,
        names: impl Iterator<Item = &'a str> + Clone,
        details: impl Iterator<Item = &'a str> + Clone,
    ) -> Option<Self> {
        let anywhere = query.find(names.clone().chain(details.clone()))?;
        // Written in the details is still better than read in the name.
        if query.find(names.clone()) == Some(anywhere) {
            return Some(Self {
                found: anywhere,
                text: Text::Name,
                part: Part::of(query, names),
            });
        }
        Some(Self {
            found: anywhere,
            text: Text::Details,
            part: Part::of(query, details),
        })
    }

    fn of_song(query: &Query, song: &Song) -> Option<Self> {
        let names = [Some(&song.title), song.subtitle.as_ref()];
        let artists = song.artists.iter().map(|artist| &*artist.name);
        let details = artists.chain([&*song.album.name]);
        Self::of(query, names.into_iter().flatten().map(|it| &**it), details)
    }

    fn of_thing(query: &Query, thing: &BestMatch) -> Option<Self> {
        let none = || std::iter::empty();
        match thing {
            BestMatch::Artist(artist) => {
                let names = [Some(&artist.name), artist.subtitle.as_ref()];
                Self::of(query, names.into_iter().flatten().map(|it| &**it), none())
            }
            BestMatch::Album(album) => {
                let artists = album.artists.iter().map(|artist| &*artist.name);
                Self::of(query, [&*album.title].into_iter(), artists)
            }
            BestMatch::Playlist(playlist) => {
                Self::of(query, [&*playlist.title].into_iter(), none())
            }
            BestMatch::Podcast(podcast) => Self::of(query, [&*podcast.title].into_iter(), none()),
        }
    }
}

impl Part {
    /// The best of all the texts.
    fn of<'a>(query: &Query, texts: impl Iterator<Item = &'a str>) -> Self {
        let part = |text: &str| match &*query.hits(text) {
            [hit] if *hit == (0..text.len()) => Self::Whole,
            [hit, ..] if hit.start == 0 => Self::Beginning,
            _ => Self::Other,
        };
        texts.map(part).min().unwrap_or(Self::Other)
    }
}

impl Index {
    /// The indices of all matches, the best first. Those of things come after
    /// those of songs.
    fn matches(&self, query: &Query) -> Vec<(Rank, usize)> {
        let songs = self.songs.iter().map(|it| Rank::of_song(query, &it.song));
        let things = self.things.iter().map(|it| Rank::of_thing(query, it));
        let ranks = songs.chain(things).enumerate();
        let mut matches: Vec<_> = ranks.filter_map(|(at, rank)| Some((rank?, at))).collect();
        matches.sort_unstable();
        matches
    }

    fn few(&self, query: &Query, most: usize) -> Few {
        let matches = self.matches(query);
        let item = |&(_, at): &(Rank, usize)| match self.songs.get(at) {
            Some(song) => Match::Song(song.clone()),
            None => Match::Thing(self.things[at - self.songs.len()].clone()),
        };
        Few {
            items: matches.iter().take(most).map(item).collect(),
            count: matches.len(),
        }
    }

    fn all(&self, query: &Query) -> All {
        let mut all = All {
            songs: Vec::new(),
            things: Vec::new(),
        };
        for (_, at) in self.matches(query) {
            match self.songs.get(at) {
                Some(song) => all.songs.push(song.clone()),
                None => all.things.push(self.things[at - self.songs.len()].clone()),
            }
        }
        all
    }
}

/// Collects songs and leaves out those that are already there.
#[derive(Default)]
struct Collector {
    songs: Vec<OwnSong>,
    ids: HashSet<SongId>,
    /// Hashes of the titles and artists, for songs that are not in the catalog.
    names: HashSet<u64>,
}

impl Collector {
    fn add(&mut self, track: Track, song: Arc<Song>, place: Place) {
        let is_in_catalog = song.id != SongId(0) && !song.is_only_in_cloud();
        let is_new_name = self.names.insert(hash_of(&song));
        let is_new = match is_in_catalog {
            true => self.ids.insert(song.id),
            false => is_new_name,
        };
        if is_new {
            self.songs.push(OwnSong { track, song, place });
        }
    }
}

fn hash_of(song: &Song) -> u64 {
    let mut hasher = DefaultHasher::new();
    let artists = song.artists.iter().map(|artist| &artist.name);
    for name in [&song.title].into_iter().chain(artists) {
        let letters = name.chars().filter(|it| !it.is_whitespace());
        letters
            .flat_map(char::to_lowercase)
            .for_each(|it| it.hash(&mut hasher));
        '\n'.hash(&mut hasher);
    }
    hasher.finish()
}

/// The index, which is read in the background as long as this exists.
pub struct Reading {
    index: Arc<OnceCell<Index>>,
    era: usize,
    /// The music has changed since.
    is_old: Rc<Cell<bool>>,
    executor: BackgroundExecutor,
    _task: Task<()>,
    _watching: [Subscription; 4],
}

impl Drop for Reading {
    /// Freeing many songs takes a while, too.
    fn drop(&mut self) {
        let index = std::mem::take(&mut self.index);
        let free = async move {
            drop(index);
            memory::give_back();
        };
        self.executor.spawn(free).detach();
    }
}

struct Shared(Weak<Reading>);

impl Global for Shared {}

/// Calls `changed` whenever there may be other music to find.
pub fn watch(cx: &mut App, changed: impl Fn(&mut App) + Clone + 'static) -> [Subscription; 4] {
    let (library, collection, own_files) = {
        let services = services(cx);
        (
            services.library.clone(),
            services.collection.clone(),
            services.own_files.clone(),
        )
    };
    let on_library = changed.clone();
    let on_kept = changed.clone();
    let on_collection = changed.clone();
    let mut before = files(cx);
    [
        cx.observe(&library, move |_, cx| on_library(cx)),
        cx.subscribe(&library, move |_, event, cx| {
            if matches!(event, LibraryEvent::Kept) {
                on_kept(cx);
            }
        }),
        cx.observe(&collection, move |_, cx| on_collection(cx)),
        // This also notifies about the progress of downloads.
        cx.observe(&own_files, move |_, cx| {
            let now = files(cx);
            let is_same = Arc::ptr_eq(&before.0, &now.0) && Arc::ptr_eq(&before.1, &now.1);
            if !is_same {
                before = now;
                changed(cx);
            }
        }),
    ]
}

/// The finished downloads and the local library.
fn files(cx: &App) -> (Arc<[Arc<Downloaded>]>, Arc<LocalSongs>) {
    let engine = &services(cx).engine;
    let downloads = engine.downloads().state().files().clone();
    (downloads, engine.local().state().songs.clone())
}

/// Starts to read the index, unless something else already uses it and it is up
/// to date. `None` while signed out.
pub fn read(cx: &mut App) -> Option<Rc<Reading>> {
    let era = services(cx).era();
    let shared = cx.try_global::<Shared>().and_then(|it| it.0.upgrade());
    if let Some(reading) = shared.filter(|it| it.era == era && !it.is_old.get()) {
        return Some(reading);
    }
    let sources = Sources::of(cx)?;
    let index = Arc::new(OnceCell::new());
    let cell = index.clone();
    let task = cx.spawn(async move |cx| {
        let read = sources.read(cx).await;
        // Nothing else sets it.
        let _ = cell.set(read).await;
    });
    let is_old = Rc::new(Cell::new(false));
    let ages = is_old.clone();
    let reading = Rc::new(Reading {
        index,
        era,
        is_old,
        executor: cx.background_executor().clone(),
        _task: task,
        _watching: watch(cx, move |_| ages.set(true)),
    });
    cx.set_global(Shared(Rc::downgrade(&reading)));
    Some(reading)
}

impl Reading {
    /// Searches in the background as soon as the index has been read.
    pub fn few(self: Rc<Self>, query: Query, most: usize, cx: &App) -> Task<(Query, Few)> {
        self.find(query, move |index, query| index.few(query, most), cx)
    }

    pub fn all(self: Rc<Self>, query: Query, cx: &App) -> Task<(Query, All)> {
        self.find(query, Index::all, cx)
    }

    fn find<T: Send + 'static>(
        self: Rc<Self>,
        query: Query,
        find: impl FnOnce(&Index, &Query) -> T + Send + 'static,
        cx: &App,
    ) -> Task<(Query, T)> {
        let index = self.index.clone();
        let found = cx.background_spawn(async move {
            let found = find(index.wait().await, &query);
            (query, found)
        });
        cx.spawn(async move |_| {
            let found = found.await;
            drop(self);
            found
        })
    }
}

/// Everything that is needed to read the index.
struct Sources {
    profile: Profile,
    playlists: Option<Vec<PlaylistSummary>>,
    albums: Option<Vec<AlbumSummary>>,
    artists: Option<Vec<ArtistSummary>>,
    liked: HashSet<SongId>,
    downloads: Arc<[Arc<Downloaded>]>,
    local: Arc<LocalSongs>,
}

impl Sources {
    fn of(cx: &App) -> Option<Self> {
        let services = services(cx);
        let (library, engine) = (services.library.read(cx), &services.engine);
        let collection = services.collection.read(cx);
        library.user()?;
        let (downloads, local) = files(cx);
        Some(Self {
            profile: engine.profile(),
            playlists: library.playlists().value().cloned(),
            albums: collection.shelf().items().value().cloned(),
            artists: collection.shelf().items().value().cloned(),
            liked: library.liked().collect(),
            downloads,
            local,
        })
    }

    async fn read(self, cx: &mut AsyncApp) -> Index {
        let Self {
            profile,
            playlists,
            albums,
            artists,
            liked,
            downloads,
            local,
        } = self;
        let (playlists, albums, artists) = (
            or_cached(playlists, &profile, CacheKey::my_playlists).await,
            or_cached(albums, &profile, CacheKey::saved_albums).await,
            or_cached(artists, &profile, CacheKey::followed_artists).await,
        );
        let cloud = or_empty(profile.cached(CacheKey::cloud_files())).await;

        let mut wanted: Vec<(SongId, Place)> = Vec::new();
        let mut seen = HashSet::new();
        for playlist in &playlists {
            let is_liked = playlist.kind == PlaylistKind::Liked;
            if !is_liked && playlist.kind != PlaylistKind::Own {
                continue;
            }
            let kept = or_empty(profile.cached_entries(playlist.id)).await;
            let ids = kept.iter().flat_map(|it| it.entries.iter());
            let ids = ids.map(|it| it.song);
            let place = Arc::new(playlist.clone());
            let mut want = |id: SongId| {
                if seen.insert(id) {
                    wanted.push((id, Place::Playlist(place.clone())));
                }
            };
            if is_liked && !liked.is_empty() {
                // The user may have changed them since the playlist was cached.
                ids.filter(|id| liked.contains(id)).for_each(&mut want);
                liked.iter().copied().for_each(want);
            } else {
                ids.for_each(want);
            }
        }

        let known: Vec<Option<Arc<Song>>> = cx.update(|cx| {
            let songs = services(cx).songs.read(cx);
            let known = wanted.iter().map(|(id, _)| songs.song(*id).cloned());
            known.collect()
        });
        let missing: Vec<SongId> = (wanted.iter().zip(&known))
            .filter(|(_, song)| song.is_none())
            .map(|((id, _), _)| *id)
            .collect();
        let lots: Vec<_> = (missing.chunks(LOT).map(<[_]>::to_vec)).collect();
        let songs = cx.background_spawn(async move {
            let mut cached = HashMap::with_capacity(missing.len());
            for lot in lots {
                let songs = profile.cached_songs(lot).await.unwrap_or_default();
                let songs = songs.into_iter().map(|song| Arc::new(song.value));
                cached.extend(songs.map(|song| (song.id, song)));
            }
            let mut all = Collector::default();
            for ((id, place), song) in wanted.into_iter().zip(known) {
                if let Some(song) = song.or_else(|| cached.remove(&id)) {
                    all.add(Track::Song(id), song, place);
                }
            }
            for file in downloads.iter().rev().filter(|file| !file.missing) {
                let song = match &*file.item {
                    Item::Song(song) => song,
                    Item::Cloud(cloud) => &cloud.song,
                    Item::Episode(_) => continue,
                };
                let track = file.item.track();
                all.add(track, Arc::new(song.clone()), Place::Downloads);
            }
            for file in local.all().iter().rev() {
                if file.state == FileState::Here {
                    let song = Arc::new(file.song());
                    all.add(Track::File(file.id), song, Place::Local);
                }
            }
            for file in cloud.into_iter().flat_map(|cloud| cloud.value.page.items) {
                let track = Track::Song(file.song.id);
                all.add(track, Arc::new(file.song), Place::Cloud);
            }
            all.songs.shrink_to_fit();
            all.songs
        });
        let playlists = playlists.into_iter().map(BestMatch::Playlist);
        let albums = albums.into_iter().map(BestMatch::Album);
        let artists = artists.into_iter().map(BestMatch::Artist);
        Index {
            things: playlists.chain(albums).chain(artists).collect(),
            songs: songs.await,
        }
    }
}

async fn or_cached<T: serde::de::DeserializeOwned + Send + 'static>(
    loaded: Option<Vec<T>>,
    profile: &Profile,
    key: fn() -> CacheKey<Vec<T>>,
) -> Vec<T> {
    match loaded {
        Some(loaded) => loaded,
        None => (or_empty(profile.cached(key())).await).map_or_else(Vec::new, |it| it.value),
    }
}

async fn or_empty<T>(reply: Reply<Option<T>>) -> Option<T> {
    reply.await.unwrap_or_else(|error| {
        log::warn!("could not read the user's music: {error}");
        None
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use lapis_model::{Access, AlbumRef, ArtistRef, Artwork, FileId};

    use super::*;

    fn song(id: u64, title: &str, artist: &str, album: &str) -> Arc<Song> {
        Arc::new(Song {
            id: SongId(id),
            title: title.into(),
            subtitle: None,
            artists: Arc::new([ArtistRef {
                id: None,
                name: artist.into(),
            }]),
            album: AlbumRef {
                id: None,
                name: album.into(),
                artwork: Artwork::None,
            },
            duration: Duration::ZERO,
            disc: 0,
            number: 0,
            released_at: None,
            in_cloud: false,
            loudness: None,
            access: Access::FREE,
        })
    }

    fn index(songs: impl IntoIterator<Item = Arc<Song>>) -> Index {
        let own = |song: Arc<Song>| OwnSong {
            track: Track::Song(song.id),
            song,
            place: Place::Cloud,
        };
        Index {
            songs: songs.into_iter().map(own).collect(),
            things: Vec::new(),
        }
    }

    #[test]
    fn the_best_match_comes_first() {
        let songs = index([
            song(5, "E", "e", "看海"),
            song(4, "D", "海", "d"),
            song(3, "看海", "C", "c"),
            song(2, "海边", "B", "b"),
            song(1, "海", "A", "a"),
        ]);
        for typed in ["海", "hai"] {
            let found = songs.all(&Query::new(typed)).songs;
            let ids: Vec<u64> = found.iter().map(|own| own.song.id.0).collect();
            assert_eq!(ids, [1, 2, 3, 4, 5], "{typed}");
        }
        // Written in an album is better than read in a title.
        let songs = index([song(1, "海边", "", ""), song(2, "F", "", "Haibian")]);
        let few = songs.few(&Query::new("haibian"), 1);
        assert_eq!(few.count, 2);
        assert!(matches!(&few.items[..], [Match::Song(own)] if own.song.id == SongId(2)));
    }

    #[test]
    fn a_song_is_listed_once() {
        let mut all = Collector::default();
        let mut add = |track, song| all.add(track, song, Place::Cloud);
        add(Track::Song(SongId(1)), song(1, "Rain", "A", "a"));
        // Another recording in the catalog, and the file of the first one.
        add(Track::Song(SongId(2)), song(2, "Rain", "A", "b"));
        add(Track::File(FileId(1)), song(1, "Rain", "A", "a"));
        // Files that are not matched with the catalog.
        add(Track::File(FileId(2)), song(0, "rain ", "a", ""));
        add(Track::File(FileId(3)), song(0, "Snow", "A", ""));
        let tracks: Vec<_> = all.songs.iter().map(|own| own.track).collect();
        assert_eq!(
            tracks,
            [
                Track::Song(SongId(1)),
                Track::Song(SongId(2)),
                Track::File(FileId(3))
            ]
        );
    }
}
