//! Music files on this computer.
//!
//! - [`Library`] has the songs in the folders that the user chose.
//! - [`Downloads`] loads songs and episodes into a folder of its own.
//! - [`AudioFile`] reads the sound of any of them from any place on, also when
//!   it is inside an `.ncm` file; [`ncm`] reads and writes those.
//! - [`read`] and [`label`] read and write what a file says about itself, and
//!   [`Note`] is what the service's client knows its own files by.
//!
//! The first two keep their records in a [`Database`](lapis_store::Database)
//! that has to be opened with [`LIBRARY_SCHEMA`] and [`DOWNLOADS_SCHEMA`], and
//! never make the caller wait for a disk or the network. Functions that do say
//! so.
//!
//! Points in time are milliseconds since the epoch.

mod beside;
mod cue;
mod download;
mod label;
mod library;
pub mod ncm;
mod note;
mod paths;
mod signal;
mod tags;
#[cfg(test)]
mod testing;
mod text;

pub use beside::parse_lyrics;
pub use cue::{CueSheet, CueTrack};
pub use download::{
    Added, DownloadId, DownloadSettings, Downloaded, Downloads, DownloadsConfig, DownloadsState,
    Failure, FailureKind, Item, Job, JobId, JobState, Pictures, Progress,
    SCHEMA as DOWNLOADS_SCHEMA, Space, check_folder,
};
pub use label::{LabelError, NewTags, label};
pub use library::{
    CuePart, FileState, Folder, FolderId, Group, GroupOrder, Library, LibraryOptions, LibraryState,
    LocalSong, LocalSound, MatchedBy, Online, OnlineSong, SCHEMA as LIBRARY_SCHEMA, Scan,
    SongOrder, Songs, find_groups, find_songs, sort_groups, sort_songs,
};
pub use ncm::{AudioFile, AudioReader};
pub use note::{FileFacts, Note, NoteKind, NotedSong, nominal_bitrate};
pub use signal::Watch;
pub use tags::{FileInfo, Format, Problem, Tags, cover, read};
