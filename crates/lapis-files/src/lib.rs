//! Music files on this computer.
//!
//! - [`Library`] has the songs in the folders that the user chose.
//! - [`Downloads`] loads songs and episodes into a folder of its own, which may
//!   be the one of the service's client; see [`official_folder`].
//! - [`Uploads`] puts files into the cloud drive of an account.
//! - [`Meter`] finds out how loud the files are.
//! - [`AudioFile`] reads the sound of any of them from any place on, also when
//!   it is inside an `.ncm` file; [`ncm`] reads and writes those.
//! - [`read`] and [`label`] read and write what a file says about itself, and
//!   [`Note`] is what the service's client knows its own files by.
//!
//! The first four keep their records in a [`Database`](lapis_store::Database)
//! that has to be opened with [`LIBRARY_SCHEMA`], [`DOWNLOADS_SCHEMA`],
//! [`UPLOADS_SCHEMA`] and [`LOUDNESS_SCHEMA`], and never make the caller wait
//! for a disk or the network. Functions that do say so.
//!
//! Points in time are milliseconds since the epoch.

mod beside;
mod clock;
mod cue;
mod download;
mod label;
mod library;
mod loudness;
mod ncm;
mod note;
mod official;
mod paths;
mod queue;
mod records;
mod signal;
mod tags;
#[cfg(test)]
mod testing;
mod text;
mod transfers;
mod uploads;
mod walk;
mod worker;

pub use beside::parse_lyrics;
pub use download::{
    Added, DownloadId, DownloadSettings, Downloaded, Downloads, DownloadsConfig, DownloadsState,
    FailureKind, Item, Job, JobId, JobState, Loaded, MoveState, Moving, Pictures, ReadAt,
    SCHEMA as DOWNLOADS_SCHEMA, Space, Upgrade, check_folder, name_of,
};
/// Tells when the state of one of them is another one.
pub use lapis_disk::Watch;
pub use library::{
    CuePart, FileState, Folder, Group, Library, LibraryOptions, LibraryState, LocalSong,
    LocalSound, Loose, MatchedBy, Online, OnlineSong, SCHEMA as LIBRARY_SCHEMA, Scan, Songs,
    find_groups,
};
pub use loudness::{Known, Meter, SCHEMA as LOUDNESS_SCHEMA};
pub use ncm::{AudioFile, AudioReader, NcmFile};
pub use note::{Note, NoteKind, NotedSong};
pub use official::{OfficialFolder, official_folder};
pub use tags::{FileInfo, Format, Problem, Tags, cover, read};
pub use transfers::{Failure, Progress, TransferState};
pub use uploads::{
    SCHEMA as UPLOADS_SCHEMA, UploadFailureKind, UploadId, UploadJob, UploadState, Uploaded,
    Uploads, UploadsAdded, UploadsConfig, UploadsState,
};
