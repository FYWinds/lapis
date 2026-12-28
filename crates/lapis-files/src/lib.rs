//! Music files on this computer.
//!
//! - [`Library`] indexes the songs in the folders the user chose.
//! - [`Downloads`] downloads songs and episodes into their own folder, which
//!   may be the download folder of the official client; see
//!   [`official_folder`].
//! - [`Uploads`] uploads files to the cloud drive of an account.
//! - [`Meter`] measures the loudness of files.
//! - [`AudioFile`] reads the audio data of any of these files at any offset,
//!   even inside an `.ncm` file; [`ncm`] reads and writes that format.
//! - [`read`] and [`label`] read and write the tags of a file. A [`Note`] is
//!   the metadata by which the official client recognizes its own files, and
//!   [`ExtraTags`] are for other players.
//!
//! The first four keep their records in a [`Database`](lapis_store::Database)
//! that must be opened with [`LIBRARY_SCHEMA`], [`DOWNLOADS_SCHEMA`],
//! [`UPLOADS_SCHEMA`] and [`LOUDNESS_SCHEMA`]. They never block the caller on
//! disk or network access. Functions that do block say so.
//!
//! Timestamps are in milliseconds since the Unix epoch.

mod beside;
mod clock;
mod cue;
mod download;
mod extra;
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
    SCHEMA as DOWNLOADS_SCHEMA, Space, Untagged, Upgrade, check_folder, name_of,
};
pub use extra::{Extra, ExtraTags};
/// Notifies about changes to the state of the types above.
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
