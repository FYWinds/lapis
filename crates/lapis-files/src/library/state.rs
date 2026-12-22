use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};

use lapis_model::{FileId, Origin};
use lapis_store::Opened;

use super::song::{FileState, FolderId, LocalSong, in_album};
use crate::{tags::joined, text};

/// How the library is at a moment. Cheap to clone.
#[derive(Debug, Clone)]
pub struct LibraryState {
    /// The records of the last time are there. Until then everything is empty.
    pub loaded: bool,
    /// Whether they were lost, or are not kept.
    pub opened: Opened,
    pub folders: Arc<[Folder]>,
    pub songs: Arc<Songs>,
    pub scan: Option<Scan>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: FolderId,
    pub path: Arc<Path>,
    /// Otherwise its disk is not connected, or it is gone. Its songs are not in
    /// the lists then, but they are counted here.
    pub here: bool,
    /// All of it, the last time.
    pub scanned_at: Option<i64>,
    pub songs: u32,
    pub duration: Duration,
    /// Bytes.
    pub size: u64,
}

/// Looking through the folders. Songs are in the lists as soon as they are
/// found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scan {
    pub folder: FolderId,
    /// How many of the new and changed files of this folder were read, and how
    /// many there are. Both are zero while they are being looked for.
    pub read: usize,
    pub found: usize,
}

/// The songs of the library, the one added last at the end.
#[derive(Debug, Default)]
pub struct Songs {
    all: Vec<Arc<LocalSong>>,
    unplayable: Vec<Arc<LocalSong>>,
    away: Vec<Arc<LocalSong>>,
    albums: Arc<[Group]>,
    artists: Arc<[Group]>,
}

impl Songs {
    /// All in the order of their ids.
    pub(super) fn new(
        all: Vec<Arc<LocalSong>>,
        unplayable: Vec<Arc<LocalSong>>,
        away: Vec<Arc<LocalSong>>,
    ) -> Self {
        Self {
            albums: albums(&all),
            artists: artists(&all),
            all,
            unplayable,
            away,
        }
    }

    /// What plays, and what would if its file was not missing.
    pub fn all(&self) -> &[Arc<LocalSong>] {
        &self.all
    }

    /// What will be back with its folder, which is not there now.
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

    pub fn of_folder(&self, folder: FolderId) -> Vec<Arc<LocalSong>> {
        let songs = self.all.iter().filter(|song| song.folder == folder);
        songs.cloned().collect()
    }

    // What needs the user's attention.

    pub fn missing(&self) -> Vec<Arc<LocalSong>> {
        let songs = self.all.iter();
        let missing = songs.filter(|song| song.state == FileState::Missing);
        missing.cloned().collect()
    }

    /// Nobody knows what these are.
    pub fn unnamed(&self) -> Vec<Arc<LocalSong>> {
        let unknown = |song: &&Arc<LocalSong>| {
            song.unnamed && song.online.song().is_none() && song.state == FileState::Here
        };
        self.all.iter().filter(unknown).cloned().collect()
    }

    pub fn unplayable(&self) -> &[Arc<LocalSong>] {
        &self.unplayable
    }

    pub fn albums(&self) -> Arc<[Group]> {
        self.albums.clone()
    }

    /// A song of several artists is with each of them.
    pub fn artists(&self) -> Arc<[Group]> {
        self.artists.clone()
    }
}

/// An album or an artist, with the songs of it that are here.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The same after a restart. Not meant to be shown.
    pub key: Arc<str>,
    /// Empty for the songs that do not say.
    pub name: Arc<str>,
    /// Whose album it is. Empty for an artist.
    pub artist: Arc<str>,
    /// Its page in the service's catalogue, if one of the songs has one.
    pub page: Option<Origin>,
    /// Those of an album are in its order.
    pub songs: Arc<[Arc<LocalSong>]>,
    /// The last one of them.
    pub added_at: i64,
    sort_key: Box<[u8]>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GroupOrder {
    /// The latest first.
    Added,
    Name,
    /// The one with the most songs first.
    Songs,
}

/// Sorts albums or artists. What has no name comes last.
pub fn sort_groups(groups: &mut [Group], order: GroupOrder) {
    groups.sort_by(|a, b| {
        let first = match order {
            GroupOrder::Added => b.added_at.cmp(&a.added_at),
            GroupOrder::Name => a.sort_key.cmp(&b.sort_key),
            GroupOrder::Songs => b.songs.len().cmp(&a.songs.len()),
        };
        let unnamed = a.name.is_empty().cmp(&b.name.is_empty());
        let name = || a.sort_key.cmp(&b.sort_key);
        unnamed.then(first).then_with(name)
    });
}

/// The ones whose name, or whose album it is, has all of the words.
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

fn finish(groups: HashMap<String, Gathered>, album: bool) -> Arc<[Group]> {
    let mut groups: Vec<Group> = groups
        .into_iter()
        .map(|(key, mut group)| {
            if album {
                group.songs.sort_by(|a, b| in_album(a, b));
            }
            Group {
                key: key.into(),
                sort_key: text::sort_key(&group.name),
                name: group.name,
                artist: group.artist,
                page: group.page,
                added_at: group.songs.iter().map(|s| s.added_at).max().unwrap_or(0),
                songs: group.songs.into(),
            }
        })
        .collect();
    sort_groups(&mut groups, GroupOrder::Added);
    groups.into()
}

fn albums(songs: &[Arc<LocalSong>]) -> Arc<[Group]> {
    let mut groups: HashMap<String, Gathered> = HashMap::new();
    let mut only_online = Vec::new();
    for song in songs {
        let tags = &song.tags;
        let name = text::fold(&tags.album);
        if name.is_empty()
            && let Some(online) = song.online.song()
            && online.album.id.0 > 0
        {
            only_online.push((song, online));
            continue;
        }
        // Many albums have the same name. Whose it is tells them apart, or else
        // where the files are.
        let key = if name.is_empty() {
            name
        } else if tags.album_artist.is_empty() {
            let dir = song.path.parent().unwrap_or(&song.path);
            format!("{name}\n{}", text::fold(&dir.to_string_lossy()))
        } else {
            format!("{name}\n\n{}", text::fold(&tags.album_artist))
        };
        let group = groups.entry(key).or_insert_with(|| Gathered {
            name: tags.album.clone(),
            artist: match &*tags.album_artist {
                "" => joined(&tags.artists).into(),
                _ => tags.album_artist.clone(),
            },
            ..Gathered::default()
        });
        if let Some(online) = song.online.song()
            && group.page.is_none()
            && online.album.id.0 > 0
            && !group.name.is_empty()
        {
            group.page = Some(Origin::Album(online.album.id));
        }
        group.songs.push(song.clone());
    }
    // Files that do not say are with those that do.
    let mut pages: HashMap<Origin, String> = (groups.iter())
        .filter_map(|(key, group)| Some((group.page.clone()?, key.clone())))
        .collect();
    for (song, online) in only_online {
        let page = Origin::Album(online.album.id);
        let key = pages.entry(page.clone()).or_insert_with(|| {
            // No name can begin like this.
            format!("\n{}", online.album.id.0)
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
    let mut groups: HashMap<String, Gathered> = HashMap::new();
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
                artists.find(|artist| artist.id.0 > 0 && text::fold(&artist.name) == key)
            });
            let group = groups.entry(key).or_insert_with(|| Gathered {
                name: name.clone(),
                ..Gathered::default()
            });
            if let Some(artist) = online {
                group.page.get_or_insert(Origin::Artist(artist.id));
            }
            // The same name can be there twice.
            if group.songs.last().is_none_or(|last| last.id != song.id) {
                group.songs.push(song.clone());
            }
        }
    }
    finish(groups, false)
}
