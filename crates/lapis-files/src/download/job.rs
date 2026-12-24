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
    /// The access rights of the account are not saved, except for the substitute
    /// to request. They say nothing about a local file.
    Song(Song),
    /// The songs heard in it are not saved.
    Episode(Episode),
    /// A file of the user, downloaded unchanged.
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

    /// The track to request from the service. If the song itself is not available,
    /// this is a substitute id for the same recording.
    pub(super) fn sound(&self) -> Track {
        match self {
            Self::Song(song) => Track::Song(song.access.stand_in.unwrap_or(song.id)),
            _ => self.track(),
        }
    }

    /// Removes the data that is not saved.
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

    /// Identifies the file: its track, and whether it is one of the user's own.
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

/// An unfinished download.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub id: JobId,
    pub item: Arc<Item>,
    /// The highest quality to request.
    pub quality: Quality,
    pub state: JobState,
}

pub type JobState = TransferState<FailureKind>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FailureKind {
    /// There is no connection, or it breaks repeatedly.
    Network,
    /// The service did not respond as expected.
    Service,
    SignedOut,
    /// Not available as a download, or not for this account.
    NotOffered,
    /// The download limit for this month is reached.
    Limit,
    /// The received data does not match the expected file.
    Damaged,
    DiskFull,
    /// The folder is not writable.
    NoPermission,
    /// The folder does not exist, for example because its disk is not connected.
    NoFolder,
    /// Another program has the file open without sharing it.
    InUse,
    /// Any other disk error.
    Disk,
    /// The service has nothing better than the existing file.
    NotBetter,
}

impl FailureKind {
    /// Whether a retry can succeed.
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

/// A downloaded file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Downloaded {
    pub id: DownloadId,
    pub item: Arc<Item>,
    /// The quality received, which may be lower than requested.
    pub quality: Quality,
    pub path: Arc<Path>,
    /// In bytes.
    pub size: u64,
    /// The format of the audio, even if it is inside an `.ncm` file.
    pub format: Format,
    /// Whether it is an `.ncm` file.
    pub sealed: bool,
    /// Bits per second.
    pub bitrate: u32,
    /// Loudness correction in dB, and the peak sample value, as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    pub finished_at: i64,
    /// The audio is fine, but the tags could not be written.
    pub untagged: bool,
    /// The lyrics file next to it was saved together with it.
    #[serde(default)]
    pub lyrics: bool,
    /// The folder it was saved into, which may differ from the current setting.
    #[serde(default)]
    pub(super) root: Option<Arc<Path>>,
    /// Set while it still has to be moved to the current folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) moving: Option<Step>,
    /// The modification time, if the file was not downloaded with this program.
    /// Its record is deleted once the file is gone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) found: Option<i64>,
    /// Downloaded in the background since the start, without telling the user.
    #[serde(skip)]
    pub(super) quiet: bool,
    /// The file it replaced, if that could not be recycled yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) old: Option<Arc<Path>>,
    /// The file no longer exists.
    #[serde(skip)]
    pub missing: bool,
}
