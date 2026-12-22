use std::{cmp::Ordering, path::Path, sync::Arc, time::Duration};

use lapis_model::{
    Access, AlbumId, AlbumRef, ArtistId, ArtistRef, Artwork, FileId, FileTags, Song, SongId,
};
use serde::{Deserialize, Serialize};

use crate::{
    note::NotedSong,
    tags::{Format, Problem, Tags, joined},
    text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(pub u64);

/// A song in one of the folders.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalSong {
    /// Stays with it for good, also when its file is moved.
    pub id: FileId,
    pub folder: FolderId,
    /// The audio file.
    pub path: Arc<Path>,
    /// It is only a part of the file, cut out by a sheet.
    pub cue: Option<CuePart>,
    /// The title is the name of the file if there is no other.
    pub tags: Tags,
    /// The file says neither its title nor who made it.
    pub unnamed: bool,
    pub duration: Option<Duration>,
    /// Bits per second; zero when unknown.
    pub bitrate: u32,
    /// Loudness correction in dB, and the loudest sample; as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    /// Bytes. Of a part, its share.
    pub size: u64,
    pub format: Format,
    /// It is an `.ncm` file.
    pub sealed: bool,
    pub added_at: i64,
    pub state: FileState,
    pub online: Online,
    /// The service was asked which song it is.
    pub asked: bool,
    pub(super) keys: Keys,
}

impl LocalSong {
    /// All who made it, in one text.
    pub fn artist(&self) -> String {
        joined(&self.tags.artists)
    }

    /// The same for everybody who shows songs. One that is not matched has zeros
    /// for ids.
    pub fn song(&self) -> Song {
        let tags = &self.tags;
        let cover = Artwork::File(self.id);
        let (id, title, artists, album) = match self.online.song() {
            Some(online) => (
                online.id,
                online.title.clone(),
                online.artists.clone(),
                AlbumRef {
                    artwork: match &online.album.artwork {
                        Artwork::None => cover,
                        artwork => artwork.clone(),
                    },
                    ..online.album.clone()
                },
            ),
            None => {
                let artists = tags.artists.iter().map(|name| ArtistRef {
                    id: ArtistId(0),
                    name: name.clone(),
                });
                let album = AlbumRef {
                    id: AlbumId(0),
                    name: tags.album.clone(),
                    artwork: cover,
                };
                (SongId(0), tags.title.clone(), artists.collect(), album)
            }
        };
        Song {
            id,
            title,
            subtitle: None,
            artists,
            album,
            duration: self.duration.unwrap_or_default(),
            disc: tags.disc,
            number: tags.number,
            released_at: None,
            in_cloud: false,
            access: Access::FREE,
        }
    }

    /// What [`identify`](lapis_model::Catalog::identify) wants to know.
    pub fn file_tags(&self) -> FileTags {
        let tags = &self.tags;
        FileTags {
            title: tags.title.clone(),
            artist: tags.artists.first().cloned().unwrap_or_default(),
            album: tags.album.clone(),
            duration: self.duration.unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuePart {
    pub sheet: Arc<Path>,
    pub start: Duration,
    /// `None` if it lasts until the end of the file.
    pub end: Option<Duration>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileState {
    Here,
    /// The folder is not there, like one on a disk that is not connected.
    Away,
    /// The folder is there and the file is not.
    Missing,
    /// It does not play.
    Unplayable(Problem),
}

/// What is known about the song in the service's catalogue.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Online {
    #[default]
    Unknown,
    Song(OnlineSong),
    /// The user says that it is none of them.
    Nothing,
}

impl Online {
    pub fn song(&self) -> Option<&OnlineSong> {
        match self {
            Self::Song(song) => Some(song),
            Self::Unknown | Self::Nothing => None,
        }
    }
}

/// Enough to like the song and to go to its pages without asking first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineSong {
    pub id: SongId,
    pub title: Arc<str>,
    pub artists: Arc<[ArtistRef]>,
    pub album: AlbumRef,
    pub duration: Duration,
    pub by: MatchedBy,
}

/// Who said which song it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MatchedBy {
    /// The file itself: it was downloaded.
    File,
    Service,
    User,
}

impl OnlineSong {
    pub fn new(song: &Song, by: MatchedBy) -> Self {
        Self {
            id: song.id,
            title: song.title.clone(),
            artists: song.artists.clone(),
            album: song.album.clone(),
            duration: song.duration,
            by,
        }
    }

    pub(super) fn noted(song: NotedSong) -> Self {
        Self {
            id: song.id,
            title: song.title,
            artists: song.artists,
            album: song.album,
            duration: song.duration,
            by: MatchedBy::File,
        }
    }
}

/// Made once for every song, because a list is sorted and searched often.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Keys {
    title: Box<[u8]>,
    artist: Box<[u8]>,
    album: Box<[u8]>,
    /// Everything that is searched.
    words: Box<str>,
}

impl Keys {
    pub fn new(tags: &Tags) -> Self {
        let artist = joined(&tags.artists);
        let words = [&*tags.title, &artist, &tags.album].join("\n");
        Self {
            title: text::sort_key(&tags.title),
            artist: text::sort_key(&artist),
            album: text::sort_key(&tags.album),
            words: text::fold(&words).into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SongOrder {
    Title,
    Artist,
    /// The songs of an album in its own order.
    Album,
    Added,
    Size,
    Format,
    Duration,
}

/// Sorts a list. Names go by their sound, and what has none comes last either
/// way.
pub fn sort_songs(songs: &mut [Arc<LocalSong>], order: SongOrder, descending: bool) {
    let turn = |order: Ordering| if descending { order.reverse() } else { order };
    let named = |a: &[u8], b: &[u8]| {
        let empty = a.is_empty().cmp(&b.is_empty());
        empty.then_with(|| turn(a.cmp(b)))
    };
    songs.sort_by(|a, b| {
        let title = || a.keys.title.cmp(&b.keys.title);
        let first = match order {
            SongOrder::Title => named(&a.keys.title, &b.keys.title),
            SongOrder::Artist => named(&a.keys.artist, &b.keys.artist),
            SongOrder::Album => named(&a.keys.album, &b.keys.album).then_with(|| in_album(a, b)),
            SongOrder::Added => turn(a.added_at.cmp(&b.added_at)),
            SongOrder::Size => turn(a.size.cmp(&b.size)),
            SongOrder::Format => {
                turn((a.format as u8, a.bitrate).cmp(&(b.format as u8, b.bitrate)))
            }
            SongOrder::Duration => turn(a.duration.cmp(&b.duration)),
        };
        first.then_with(title).then_with(|| a.id.cmp(&b.id))
    });
}

/// The place on an album; what has no number comes after what has one.
pub(super) fn in_album(a: &LocalSong, b: &LocalSong) -> Ordering {
    let place = |song: &LocalSong| {
        let tags = &song.tags;
        (tags.disc.max(1), tags.number.wrapping_sub(1))
    };
    place(a).cmp(&place(b))
}

/// The songs that have all of the words in their title, artists or album.
pub fn find_songs(songs: &[Arc<LocalSong>], words: &str) -> Vec<Arc<LocalSong>> {
    let words = text::fold(words);
    let words: Vec<&str> = words.split_whitespace().collect();
    let has = |song: &&Arc<LocalSong>| words.iter().all(|word| song.keys.words.contains(word));
    songs.iter().filter(has).cloned().collect()
}
