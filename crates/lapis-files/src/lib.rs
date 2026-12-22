//! Music files on this computer.

mod beside;
mod cue;
mod download;
mod label;
mod library;
mod ncm;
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
pub use ncm::{AudioFile, AudioReader, NcmError, NcmFile};
pub use note::{FileFacts, Note, NoteKind, NotedSong, nominal_bitrate};
pub use signal::Watch;
pub use tags::{FileInfo, Format, Problem, Tags, cover, read};
