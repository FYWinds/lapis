use std::{path::PathBuf, pin::Pin, sync::Arc};

use futures_core::Stream;
use serde::{Deserialize, Serialize};

use crate::{Answer, Cursor, Download, FileTags, Lyrics, Page, Result, Song, SongId};

/// The user's own files, kept by the service.
pub trait Cloud: Send + Sync + 'static {
    fn cloud_files(&self, from: Option<Cursor>) -> Answer<CloudFiles>;

    /// Answers with the ones that are still there. There is no way back.
    fn delete_cloud_files(&self, songs: Vec<SongId>) -> Answer<Vec<SongId>>;

    /// Where to get the file itself. Playing it goes through
    /// [`Sound::media`](crate::Sound::media) like any other song.
    fn cloud_download(&self, file: &CloudFile) -> Answer<Download>;

    /// For songs that are [only there](Song::is_only_in_cloud). The catalogue
    /// has the lyrics of the others.
    fn cloud_lyrics(&self, song: SongId) -> Answer<Lyrics>;

    /// Puts a file there. Dropping the stream stops it; asking for the same
    /// file again goes on from there if the service still knows it. Fails with
    /// [`Limit`](crate::ErrorKind::Limit) when it does not fit.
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
    /// From the catalogue, or made up from what the file says about itself.
    pub song: Song,
    /// The service found the song in the catalogue.
    pub matched: bool,
    /// With its extension.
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
    /// This many bytes have arrived. A file the service has already is not sent
    /// at all.
    Sent(u64),
    /// All of it is there, and the service is busy with it.
    Processing,
    Done(Box<CloudFile>),
}
