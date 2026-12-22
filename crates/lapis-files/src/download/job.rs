use std::{io, path::Path, sync::Arc, time::Duration};

use lapis_model::{
    Access, Artwork, CloudFile, Episode, EpisodeId, Error, ErrorKind, PodcastId, PodcastRef,
    Quality, Song, Track, UserRef,
};
use serde::{Deserialize, Serialize};

use crate::tags::Format;

/// Something to download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Saved", into = "Saved")]
pub enum Item {
    /// What the account may do with it is not kept: it says nothing about a
    /// file on this machine.
    Song(Song),
    /// Without the songs heard in it, how often it was played and its mark.
    Episode(Episode),
    /// The user's own file, as it is.
    Cloud(CloudFile),
}

impl Item {
    pub fn track(&self) -> Track {
        match self {
            Self::Song(song) => Track::Song(song.id),
            Self::Episode(episode) => Track::Episode(episode.id),
            Self::Cloud(file) => Track::Song(file.song.id),
        }
    }

    /// As much of it as is kept.
    pub(super) fn plain(self) -> Self {
        Saved::from(self).into()
    }

    pub(super) fn is_same(&self, other: &Self) -> bool {
        self.track() == other.track()
            && matches!(self, Self::Cloud(_)) == matches!(other, Self::Cloud(_))
    }

    pub(super) fn duration(&self) -> Duration {
        match self {
            Self::Song(song) => song.duration,
            Self::Episode(episode) => episode.duration,
            Self::Cloud(file) => file.song.duration,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Saved {
    Song(Song),
    Episode {
        id: EpisodeId,
        title: Arc<str>,
        artwork: Artwork,
        podcast: (PodcastId, Arc<str>),
        host: Option<UserRef>,
        number: Option<u32>,
        published_at: i64,
        duration: Duration,
        description: Option<Arc<str>>,
    },
    Cloud {
        song: Song,
        matched: bool,
        name: Arc<str>,
        size: u64,
        bitrate: u32,
        added_at: i64,
    },
}

fn plain(song: Song) -> Song {
    Song {
        access: Access::FREE,
        ..song
    }
}

impl From<Item> for Saved {
    fn from(item: Item) -> Self {
        match item {
            Item::Song(song) => Self::Song(plain(song)),
            Item::Episode(episode) => Self::Episode {
                id: episode.id,
                title: episode.title,
                artwork: episode.artwork,
                podcast: (episode.podcast.id, episode.podcast.title),
                host: episode.host,
                number: episode.number,
                published_at: episode.published_at,
                duration: episode.duration,
                description: episode.description,
            },
            Item::Cloud(file) => Self::Cloud {
                song: plain(file.song),
                matched: file.matched,
                name: file.name,
                size: file.size,
                bitrate: file.bitrate,
                added_at: file.added_at,
            },
        }
    }
}

impl From<Saved> for Item {
    fn from(saved: Saved) -> Self {
        match saved {
            Saved::Song(song) => Self::Song(song),
            Saved::Episode {
                id,
                title,
                artwork,
                podcast: (podcast, podcast_title),
                host,
                number,
                published_at,
                duration,
                description,
            } => Self::Episode(Episode {
                id,
                title,
                artwork,
                podcast: PodcastRef {
                    id: podcast,
                    title: podcast_title,
                },
                host,
                play_count: 0,
                mark: None,
                number,
                published_at,
                duration,
                description,
                songs: Vec::new(),
            }),
            Saved::Cloud {
                song,
                matched,
                name,
                size,
                bitrate,
                added_at,
            } => Self::Cloud(CloudFile {
                song,
                matched,
                name,
                size,
                bitrate,
                added_at,
            }),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JobId(pub u64);

/// A download that is not done.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: JobId,
    pub item: Arc<Item>,
    /// The most that is wanted.
    pub quality: Quality,
    pub state: JobState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobState {
    /// For others that come first, or for what holds up all of them.
    Waiting,
    Running,
    /// By the user, or because the program was closed.
    Paused,
    Failed(Failure),
}

/// How far a download has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Bytes that are here.
    pub done: u64,
    /// Zero until it is known.
    pub size: u64,
    /// Bytes per second, over the last few seconds. Zero when nothing comes.
    pub speed: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub kind: FailureKind,
    /// For logs, not for reading.
    pub detail: Arc<str>,
    /// What the service wants the user to be told.
    pub notice: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureKind {
    /// The connection is gone, or breaks again and again.
    Network,
    /// The service does not do what it should.
    Service,
    SignedOut,
    /// Not to be had as a file, or not for this account.
    NotOffered,
    /// No more downloads for this month.
    Limit,
    /// What arrives is not the file that was promised.
    Damaged,
    DiskFull,
    /// The folder cannot be written to.
    NoPermission,
    /// The folder is not there, like one on a disk that is not connected.
    NoFolder,
    /// Something else is wrong with the disk.
    Disk,
}

impl FailureKind {
    /// Whether the same can end well another time.
    pub fn can_retry(self) -> bool {
        self != Self::NotOffered
    }

    /// Whether every other download would fail the same way.
    pub(super) fn stops_all(self) -> bool {
        matches!(
            self,
            Self::SignedOut | Self::Limit | Self::DiskFull | Self::NoPermission | Self::NoFolder
        )
    }
}

impl Failure {
    pub(super) fn new(kind: FailureKind, detail: impl Into<Arc<str>>) -> Self {
        Self {
            kind,
            detail: detail.into(),
            notice: None,
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let kind = match error.kind {
            ErrorKind::Offline => FailureKind::Network,
            ErrorKind::SignedOut => FailureKind::SignedOut,
            ErrorKind::Denied | ErrorKind::NotFound | ErrorKind::Refused => FailureKind::NotOffered,
            ErrorKind::Limit => FailureKind::Limit,
            ErrorKind::Storage => FailureKind::Disk,
            _ => FailureKind::Service,
        };
        Self {
            kind,
            detail: error.to_string().into(),
            notice: error.notice,
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::new(FailureKind::of(&error), error.to_string())
    }
}

impl FailureKind {
    pub(super) fn of(error: &io::Error) -> Self {
        /// "The media is write protected" and "the handle has no room": two
        /// that have no kind of their own.
        const WRITE_PROTECT: i32 = 19;
        const HANDLE_DISK_FULL: i32 = 39;
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => FailureKind::DiskFull,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                FailureKind::NoPermission
            }
            _ => match error.raw_os_error() {
                Some(WRITE_PROTECT) => FailureKind::NoPermission,
                Some(HANDLE_DISK_FULL) => FailureKind::DiskFull,
                _ => FailureKind::Disk,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DownloadId(pub u64);

/// A file that was downloaded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Downloaded {
    pub id: DownloadId,
    pub item: Arc<Item>,
    /// What came, which may be less than what was wanted.
    pub quality: Quality,
    pub path: Arc<Path>,
    /// Bytes.
    pub size: u64,
    /// Of the sound, also when that is in an `.ncm` file.
    pub format: Format,
    /// It is an `.ncm` file.
    pub sealed: bool,
    /// Bits per second.
    pub bitrate: u32,
    /// Loudness correction in dB, and the loudest sample; as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    pub finished_at: i64,
    /// The sound is right, but its tags could not be written.
    pub untagged: bool,
    /// Somebody took the file away.
    #[serde(skip)]
    pub missing: bool,
}
