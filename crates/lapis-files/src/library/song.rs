use std::{cmp::Ordering, path::Path, sync::Arc, time::Duration};

use lapis_model::{
    Access, AlbumRef, ArtistRef, Artwork, FileId, FileTags, FolderId, Quality, Song, SongId,
};
use serde::{Deserialize, Serialize};

use crate::{
    note::NotedSong,
    tags::{Format, Problem, Tags, joined},
};

/// A song in one of the folders.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalSong {
    /// Never changes, even if the file is moved.
    pub id: FileId,
    pub folder: FolderId,
    /// The audio file.
    pub path: Arc<Path>,
    /// Set if the song is a part of the file, as defined by a cue sheet.
    pub cue: Option<CuePart>,
    /// The title is the file name if the file has none.
    pub tags: Tags,
    /// Whether the file has neither a title nor artists.
    pub unnamed: bool,
    pub duration: Option<Duration>,
    /// Bits per second. Zero if unknown.
    pub bitrate: u32,
    /// The matching quality level of the service.
    pub quality: Quality,
    /// Loudness correction in dB, and the peak sample value, as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    /// In bytes. For a part of a file, this is its share.
    pub size: u64,
    pub format: Format,
    /// Whether it is an `.ncm` file.
    pub sealed: bool,
    pub added_at: i64,
    pub state: FileState,
    pub online: Online,
    /// Whether the service was asked to identify the song.
    pub asked: bool,
}

impl LocalSong {
    /// All artists, joined into one string.
    pub fn artist(&self) -> String {
        joined(&self.tags.artists)
    }

    /// Converts to the type used for all songs. The id is zero if the song is not
    /// matched.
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
                    id: None,
                    name: name.clone(),
                });
                let album = AlbumRef {
                    id: None,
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
            loudness: None,
            access: Access::FREE,
        }
    }

    /// The tags to send to [`identify`](lapis_model::Catalog::identify).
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
    /// The folder does not exist, for example because its disk is not connected.
    Away,
    /// The folder exists, but the file does not.
    Missing,
    /// The file cannot be played.
    Unplayable(Problem),
}

/// The matching song in the catalog of the service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Online {
    #[default]
    Unknown,
    Song(OnlineSong),
    /// The user said that the catalog does not have the song.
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

/// Contains enough to like the song and open its pages without a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnlineSong {
    pub id: SongId,
    pub title: Arc<str>,
    pub artists: Arc<[ArtistRef]>,
    pub album: AlbumRef,
    pub duration: Duration,
    pub by: MatchedBy,
}

/// The source of a match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MatchedBy {
    /// The file itself, because it was downloaded from the service.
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

/// Orders songs by disc and number. Songs without a number come last on their
/// disc.
pub(super) fn in_album(a: &LocalSong, b: &LocalSong) -> Ordering {
    let place = |song: &LocalSong| {
        let tags = &song.tags;
        (tags.disc.max(1), tags.number.wrapping_sub(1))
    };
    place(a).cmp(&place(b))
}
