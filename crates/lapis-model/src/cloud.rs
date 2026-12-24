use std::{path::PathBuf, pin::Pin, sync::Arc};

use futures_core::Stream;
use serde::{Deserialize, Serialize};

use crate::{Answer, Cursor, Download, FileTags, Lyrics, Page, Result, Song, SongId};

/// The user's cloud drive: their own music files, stored by the service.
pub trait Cloud: Send + Sync + 'static {
    fn cloud_files(&self, from: Option<Cursor>) -> Answer<CloudFiles>;

    /// Returns the songs that could not be deleted. Deletion cannot be undone.
    fn delete_cloud_files(&self, songs: Vec<SongId>) -> Answer<Vec<SongId>>;

    /// The download address of the original file. Playback uses
    /// [`Sound::media`](crate::Sound::media), as for any other song.
    fn cloud_download(&self, file: &CloudFile) -> Answer<Download>;

    /// Lyrics for songs that exist [only in the cloud
    /// drive](Song::is_only_in_cloud). For all others, use the catalog.
    fn cloud_lyrics(&self, song: SongId) -> Answer<Lyrics>;

    /// Uploads a file. Dropping the stream stops the upload; uploading the same
    /// file again resumes it if the service still has the partial upload. Fails
    /// with [`Limit`](crate::ErrorKind::Limit) if there is not enough space.
    fn upload(&self, upload: Upload) -> Uploading;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudFiles {
    pub page: Page<CloudFile>,
    pub space: CloudSpace,
}

/// In bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudSpace {
    pub used: u64,
    pub capacity: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloudFile {
    /// Taken from the catalog, or built from the tags of the file.
    pub song: Song,
    /// Whether the service matched the file to a song in the catalog.
    pub matched: bool,
    /// The file name including its extension.
    pub name: Arc<str>,
    /// Bytes.
    pub size: u64,
    /// Bits per second.
    pub bitrate: u32,
    pub added_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Upload {
    pub path: PathBuf,
    pub tags: FileTags,
    /// Bits per second.
    pub bitrate: u32,
}

/// Ends after [`UploadStep::Done`] or an error.
pub type Uploading = Pin<Box<dyn Stream<Item = Result<UploadStep>> + Send>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UploadStep {
    /// The number of bytes uploaded so far. A file the service already has is
    /// not uploaded again.
    Sent(u64),
    /// The upload is complete and the service is processing the file.
    Processing,
    Done(Box<CloudFile>),
}
