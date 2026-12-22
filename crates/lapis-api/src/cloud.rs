//! The user's own files, kept by the service.

use futures_util::stream;
use lapis_model::{Answer, Cloud, CloudFile, CloudFiles, Cursor, Media, SongId, Upload, Uploading};

use crate::{
    Api,
    unfinished::{not_yet, unfinished},
};

impl Cloud for Api {
    fn cloud_files(&self, _from: Option<Cursor>) -> Answer<CloudFiles> {
        unfinished("cloud_files")
    }

    fn delete_cloud_files(&self, _songs: Vec<SongId>) -> Answer<Vec<SongId>> {
        unfinished("delete_cloud_files")
    }

    fn cloud_download(&self, _file: &CloudFile) -> Answer<Media> {
        unfinished("cloud_download")
    }

    fn upload(&self, _upload: Upload) -> Uploading {
        Box::pin(stream::iter([Err(not_yet("upload"))]))
    }
}
