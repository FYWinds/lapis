use std::{io, path::Path, sync::Arc, time::Duration};

use lapis_model::{Access, CloudFile, Episode, Error, ErrorKind, Quality, Song, Track};
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    ERROR_HANDLE_DISK_FULL, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION, ERROR_WRITE_PROTECT,
};

use super::mover::Step;
use crate::{Failure, TransferState, tags::Format, transfers::Reason};

/// Something to download.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Item {
    /// What the account may do with it is not kept, except for what to ask for:
    /// it says nothing about a file on this machine.
    Song(Song),
    /// Without the songs heard in it.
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

    /// What the service is asked for: the same recording under another number,
    /// if it does not give this one.
    pub(super) fn sound(&self) -> Track {
        match self {
            Self::Song(song) => Track::Song(song.access.stand_in.unwrap_or(song.id)),
            _ => self.track(),
        }
    }

    /// As much of it as is kept.
    pub(super) fn plain(mut self) -> Self {
        match &mut self {
            Self::Song(song) => {
                song.access = Access {
                    stand_in: song.access.stand_in,
                    ..Access::FREE
                }
            }
            Self::Episode(episode) => episode.songs.clear(),
            Self::Cloud(file) => file.song.access = Access::FREE,
        }
        self
    }

    /// The same for the same file, and whether it is one of the user's own.
    pub(super) fn key(&self) -> (Track, bool) {
        (self.track(), matches!(self, Self::Cloud(_)))
    }

    pub fn title(&self) -> &Arc<str> {
        match self {
            Self::Song(song) => &song.title,
            Self::Episode(episode) => &episode.title,
            Self::Cloud(file) => &file.song.title,
        }
    }

    pub fn duration(&self) -> Duration {
        match self {
            Self::Song(song) => song.duration,
            Self::Episode(episode) => episode.duration,
            Self::Cloud(file) => file.song.duration,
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

pub type JobState = TransferState<FailureKind>;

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
    /// Another program has the file open and does not share it.
    InUse,
    /// Something else is wrong with the disk.
    Disk,
    /// The service has nothing better than the file that is there.
    NotBetter,
}

impl FailureKind {
    /// Whether the same can end well another time.
    pub fn can_retry(self) -> bool {
        !matches!(self, Self::NotOffered | Self::NotBetter)
    }
}

impl Reason for FailureKind {
    const NETWORK: Self = Self::Network;

    fn can_retry(self) -> bool {
        self.can_retry()
    }

    fn stops_all(self) -> bool {
        matches!(
            self,
            Self::SignedOut | Self::Limit | Self::DiskFull | Self::NoPermission | Self::NoFolder
        )
    }

    fn keeps_waiting(self) -> bool {
        self == Self::SignedOut
    }

    fn passes(self) -> bool {
        self == Self::Network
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
        Self::of(kind, error)
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::new(FailureKind::of(&error), error.to_string())
    }
}

impl FailureKind {
    pub(super) fn of(error: &io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => FailureKind::DiskFull,
            io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
                FailureKind::NoPermission
            }
            _ => match error.raw_os_error().map(|code| code as u32) {
                Some(ERROR_WRITE_PROTECT) => FailureKind::NoPermission,
                Some(ERROR_HANDLE_DISK_FULL) => FailureKind::DiskFull,
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => FailureKind::InUse,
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
    /// The lyrics beside it were written with it.
    #[serde(default)]
    pub lyrics: bool,
    /// The folder it was put into, which may be another one today.
    #[serde(default)]
    pub(super) root: Option<Arc<Path>>,
    /// It is to go into the folder of today.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) moving: Option<Step>,
    /// Somebody else put it there. When it was changed last, then. It is
    /// forgotten once its file is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) found: Option<i64>,
    /// It came since the start, and the user is not told of it.
    #[serde(skip)]
    pub(super) quiet: bool,
    /// The file it took the place of, if that could not go yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) old: Option<Arc<Path>>,
    /// Somebody took the file away.
    #[serde(skip)]
    pub missing: bool,
}
