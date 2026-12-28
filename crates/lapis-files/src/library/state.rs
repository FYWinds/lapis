use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::Arc,
    time::Duration,
};

use lapis_model::{AlbumId, FileId, FolderId, Origin, SongId};
use lapis_store::Opened;

use super::song::{FileState, LocalSong, in_album};
use crate::{tags::joined, text};

/// A snapshot of the library. Cheap to clone.
#[derive(Debug, Clone)]
pub struct LibraryState {
    /// Whether the saved records have been loaded. Until then the rest is empty.
    pub loaded: bool,
    /// Whether the saved records were lost or cannot be saved.
    pub opened: Opened,
    pub folders: Arc<[Folder]>,
    /// The files of [`LibraryOptions::loose`](super::LibraryOptions::loose), if
    /// there are any.
    pub loose: Option<Folder>,
    pub songs: Arc<Songs>,
    pub scan: Option<Scan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub path: Arc<Path>,
    /// Whether the folder exists. If not, for example because its disk is not
    /// connected, its songs are not in the lists but still counted here.
    pub here: bool,
    /// When the whole folder was last scanned.
    pub scanned_at: Option<i64>,
    pub songs: u32,
    pub duration: Duration,
    /// In bytes.
    pub size: u64,
}

/// A scan in progress. Songs are added to the lists as soon as they are found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scan {
    pub folder: FolderId,
    /// Number of new and changed files in this folder that have been read, and
    /// their total number. Both are zero until the files have been listed.
    pub read: usize,
    pub found: usize,
}

/// The songs of the library, the most recently added last.
#[derive(Debug, Default)]
pub struct Songs {
    all: Vec<Arc<LocalSong>>,
    unplayable: Vec<Arc<LocalSong>>,
    away: Vec<Arc<LocalSong>>,
    /// The index in `all` of the best existing file of each catalog song.
    online: HashMap<SongId, usize>,
    albums: Arc<[Group]>,
    artists: Arc<[Group]>,
}

impl Songs {
    /// All lists must be sorted by id.
    pub(super) fn new(
        all: Vec<Arc<LocalSong>>,
        unplayable: Vec<Arc<LocalSong>>,
        away: Vec<Arc<LocalSong>>,
    ) -> Self {
        Self {
            albums: albums(&all),
            artists: artists(&all),
            online: online(&all),
            all,
            unplayable,
            away,
        }
    }

    /// Playable songs, including those whose file is missing.
    pub fn all(&self) -> &[Arc<LocalSong>] {
        &self.all
    }

    /// Songs in folders that are currently unavailable.
    pub fn away(&self) -> &[Arc<LocalSong>] {
        &self.away
    }

    pub fn get(&self, id: FileId) -> Option<&Arc<LocalSong>> {
        let lists = [&self.all, &self.unplayable, &self.away];
        lists.into_iter().find_map(|songs| {
            let at = songs.binary_search_by_key(&id, |song| song.id).ok()?;
            songs.get(at)
        })
    }

    /// Returns an existing file of a catalog song. Fast enough to call for every
    /// row of a long list.
    pub fn of_online(&self, id: SongId) -> Option<&Arc<LocalSong>> {
        self.all.get(*self.online.get(&id)?)
    }

    pub fn of_folder(&self, folder: FolderId) -> Vec<Arc<LocalSong>> {
        let songs = self.all.iter().filter(|song| song.folder == folder);
        songs.cloned().collect()
    }

    // Songs that need the user's attention.

    pub fn missing(&self) -> Vec<Arc<LocalSong>> {
        let songs = self.all.iter();
        let missing = songs.filter(|song| song.state == FileState::Missing);
        missing.cloned().collect()
    }

    /// Songs with neither tags nor a match in the catalog.
    pub fn unnamed(&self) -> Vec<Arc<LocalSong>> {
        let unknown = |song: &&Arc<LocalSong>| {
            song.unnamed && song.online.song().is_none() && song.state == FileState::Here
        };
        self.all.iter().filter(unknown).cloned().collect()
    }

    pub fn unplayable(&self) -> &[Arc<LocalSong>] {
        &self.unplayable
    }

    /// Sorted by key, like the artists.
    pub fn albums(&self) -> Arc<[Group]> {
        self.albums.clone()
    }

    /// A song by several artists is listed under each of them.
    pub fn artists(&self) -> Arc<[Group]> {
        self.artists.clone()
    }
}

fn online(songs: &[Arc<LocalSong>]) -> HashMap<SongId, usize> {
    let mut online: HashMap<SongId, usize> = HashMap::new();
    for (at, song) in songs.iter().enumerate() {
        let Some(known) = song.online.song().filter(|_| song.state == FileState::Here) else {
            continue;
        };
        online
            .entry(known.id)
            .and_modify(|best| {
                if song.quality > songs[*best].quality {
                    *best = at;
                }
            })
            .or_insert(at);
    }
    online
}

/// An album or an artist, with its songs in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Stays the same after a restart. Not meant for display.
    pub key: Arc<str>,
    /// Empty for the songs without an album or artist.
    pub name: Arc<str>,
    /// The artist of an album. Empty for an artist.
    pub artist: Arc<str>,
    /// Its page in the catalog of the service, if one of the songs has one.
    pub page: Option<Origin>,
    /// The songs of an album are in album order.
    pub songs: Arc<[Arc<LocalSong>]>,
    /// When the latest of the songs was added.
    pub added_at: i64,
}

/// Returns the groups whose name or album artist contains all of the words.
pub fn find_groups(groups: &[Group], words: &str) -> Vec<Group> {
    let words = text::fold(words);
    let words: Vec<&str> = words.split_whitespace().collect();
    let has = |group: &&Group| {
        let text = text::fold(&format!("{}\n{}", group.name, group.artist));
        words.iter().all(|word| text.contains(word))
    };
    groups.iter().filter(has).cloned().collect()
}

#[derive(Default)]
struct Gathered {
    name: Arc<str>,
    artist: Arc<str>,
    page: Option<Origin>,
    songs: Vec<Arc<LocalSong>>,
}

fn finish(groups: BTreeMap<String, Gathered>, album: bool) -> Arc<[Group]> {
    let groups = groups.into_iter().map(|(key, mut group)| {
        if album {
            group.songs.sort_by(|a, b| in_album(a, b));
        }
        Group {
            key: key.into(),
            name: group.name,
            artist: group.artist,
            page: group.page,
            added_at: group.songs.iter().map(|s| s.added_at).max().unwrap_or(0),
            songs: group.songs.into(),
        }
    });
    groups.collect()
}

fn albums(songs: &[Arc<LocalSong>]) -> Arc<[Group]> {
    let page_of = |song: &LocalSong| song.online.song()?.album.id;
    // Files from the service only have an album artist if they were downloaded
    // with additional tags. The others belong to the same album.
    let artists: HashMap<(AlbumId, String), Arc<str>> = (songs.iter())
        .filter(|song| !song.tags.album_artist.is_empty())
        .filter_map(|song| {
            let album = (page_of(song)?, text::fold(&song.tags.album));
            Some((album, song.tags.album_artist.clone()))
        })
        .collect();
    let mut groups: BTreeMap<String, Gathered> = BTreeMap::new();
    let mut only_online = Vec::new();
    for song in songs {
        let tags = &song.tags;
        let name = text::fold(&tags.album);
        if name.is_empty()
            && let Some(online) = song.online.song()
            && let Some(id) = online.album.id
        {
            only_online.push((song, online, id));
            continue;
        }
        let artist = match &*tags.album_artist {
            "" => page_of(song).and_then(|id| artists.get(&(id, name.clone()))),
            _ => Some(&tags.album_artist),
        };
        // Many albums have the same name. They are distinguished by their artist
        // or, without one, by the directory of the files.
        let key = if name.is_empty() {
            name
        } else if let Some(artist) = artist {
            format!("{name}\n\n{}", text::fold(artist))
        } else {
            let dir = song.path.parent().unwrap_or(&song.path);
            format!("{name}\n{}", text::fold(&dir.to_string_lossy()))
        };
        let group = groups.entry(key).or_insert_with(|| Gathered {
            name: tags.album.clone(),
            artist: match artist {
                None => joined(&tags.artists).into(),
                Some(artist) => artist.clone(),
            },
            ..Gathered::default()
        });
        if group.page.is_none() && !group.name.is_empty() {
            group.page = page_of(song).map(Origin::Album);
        }
        group.songs.push(song.clone());
    }
    // Files without an album name are added to the album with the same page.
    let mut pages: HashMap<Origin, String> = (groups.iter())
        .filter_map(|(key, group)| Some((group.page?, key.clone())))
        .collect();
    for (song, online, id) in only_online {
        let page = Origin::Album(id);
        let key = pages.entry(page).or_insert_with(|| {
            // Keys made from a name never start like this.
            format!("\n{id}")
        });
        let group = groups.entry(key.clone()).or_insert_with(|| {
            let names: Vec<_> = online.artists.iter().map(|it| it.name.clone()).collect();
            Gathered {
                name: online.album.name.clone(),
                artist: joined(&names).into(),
                page: Some(page),
                ..Gathered::default()
            }
        });
        group.songs.push(song.clone());
    }
    finish(groups, true)
}

fn artists(songs: &[Arc<LocalSong>]) -> Arc<[Group]> {
    let mut groups: BTreeMap<String, Gathered> = BTreeMap::new();
    let nobody: [Arc<str>; 1] = ["".into()];
    for song in songs {
        let online = song.online.song();
        let online: Vec<_> = (online.iter())
            .flat_map(|online| online.artists.iter().map(|artist| artist.name.clone()))
            .collect();
        let names = match (&*song.tags.artists, &*online) {
            ([], []) => &nobody[..],
            ([], online) => online,
            (names, _) => names,
        };
        for name in names {
            let key = text::fold(name);
            let online = song.online.song().and_then(|online| {
                let mut artists = online.artists.iter();
                artists.find_map(|artist| artist.id.filter(|_| text::fold(&artist.name) == key))
            });
            let group = groups.entry(key).or_insert_with(|| Gathered {
                name: name.clone(),
                ..Gathered::default()
            });
            if let Some(id) = online {
                group.page.get_or_insert(Origin::Artist(id));
            }
            // The same name can occur twice.
            if group.songs.last().is_none_or(|last| last.id != song.id) {
                group.songs.push(song.clone());
            }
        }
    }
    finish(groups, false)
}
