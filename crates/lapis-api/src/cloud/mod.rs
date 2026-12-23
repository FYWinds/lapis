//! The user's cloud drive.

mod content;
pub mod nos;
mod oss;
mod upload;

use std::{sync::Arc, time::Duration};

use lapis_model::{
    Access, AlbumRef, Answer, ArtistRef, Artwork, Cloud, CloudFile, CloudFiles, CloudSpace, Cursor,
    Download, Error, ErrorKind, Lyrics, Media, Quality, Result, Song, SongId, Track, Upload,
    Uploading,
};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    Api,
    catalog::lyrics,
    client::{Client, aside},
    params::Params,
    records::{
        files::{container, encrypted},
        json::{List, loose, moment, text},
        pages,
        songs::SongRecord,
    },
    transport::Request,
};
pub use upload::Unfinished;

impl Cloud for Api {
    fn cloud_files(&self, from: Option<Cursor>) -> Answer<CloudFiles> {
        self.run(async move |client: Arc<Client>| client.cloud_files(from).await)
    }

    fn delete_cloud_files(&self, songs: Vec<SongId>) -> Answer<Vec<SongId>> {
        self.carry_out(|client| client.delete_cloud_files(songs))
    }

    fn cloud_download(&self, file: &CloudFile) -> Answer<Download> {
        let (song, matched) = (file.song.id, file.matched);
        let (bitrate, size, name) = (file.bitrate, file.size, file.name.clone());
        self.run(async move |client: Arc<Client>| {
            let media = client.cloud_media(song, bitrate, size, &name).await?;
            // The user's own file: never in the service's container format, and
            // useful even without a label.
            let label = if matched {
                aside(client.label(song).await)
            } else {
                None
            };
            Ok(Download {
                media,
                label: label.unwrap_or_default(),
                episode: None,
            })
        })
    }

    fn cloud_lyrics(&self, song: SongId) -> Answer<Lyrics> {
        self.run(move |client| client.cloud_lyrics(song))
    }

    fn upload(&self, upload: Upload) -> Uploading {
        self.start_upload(upload)
    }
}

/// Timeout for one request that transfers a file. On a slow connection, sending
/// one piece takes a while.
const REQUEST_LIMIT: Duration = Duration::from_secs(180);

const FILES_PER_PAGE: u32 = 200;
const DELETED_AT_ONCE: usize = 1000;

/// The service does not say how long the URL of a file stays valid. This is the
/// value for songs.
const ADDRESS_VALID: Duration = Duration::from_secs(1200);

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FilesReply {
    #[serde(default)]
    data: List<FileRecord>,
    #[serde(default, deserialize_with = "loose")]
    count: Option<u32>,
    #[serde(default, deserialize_with = "loose")]
    has_more: bool,
    #[serde(default, deserialize_with = "loose")]
    size: u64,
    #[serde(default, deserialize_with = "loose")]
    max_size: u64,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRecord {
    #[serde(default, deserialize_with = "loose")]
    song_id: u64,
    /// The song in the catalog, or one generated from the other fields.
    #[serde(default, deserialize_with = "loose")]
    simple_song: Option<SongRecord>,
    #[serde(default, deserialize_with = "loose")]
    match_type: Option<String>,
    #[serde(default, deserialize_with = "loose")]
    song_name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    artist: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    album: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    file_name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    file_size: u64,
    /// Kilobits per second.
    #[serde(default, deserialize_with = "loose")]
    bitrate: u32,
    #[serde(default, deserialize_with = "moment")]
    add_time: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeletedReply {
    #[serde(default)]
    fail_ids: Vec<Value>,
}

#[derive(Deserialize)]
struct DownloadReply {
    #[serde(default, deserialize_with = "loose")]
    url: Option<String>,
    #[serde(default, deserialize_with = "loose")]
    name: String,
    #[serde(default, deserialize_with = "loose")]
    size: u64,
}

#[derive(Deserialize)]
struct LyricsReply {
    /// Not wrapped in an object, unlike the lyrics of other songs.
    #[serde(default, deserialize_with = "loose")]
    lrc: String,
}

impl Client {
    async fn cloud_files(self: &Arc<Self>, from: Option<Cursor>) -> Result<CloudFiles> {
        self.signed_in()?;
        let offset = pages::offset(from.as_ref())?;
        let request = Request::new(
            "/api/v1/cloud/get",
            Params::default()
                .with("offset", offset)
                .with("limit", FILES_PER_PAGE),
        );
        let reply: FilesReply = self.ask(&request).await?;
        let (more, total) = (reply.has_more, reply.count);
        let turn = |files: Vec<FileRecord>| {
            let files = files.into_iter();
            files.filter_map(|file| self.cloud_file(file)).collect()
        };
        Ok(CloudFiles {
            page: pages::page(reply.data, offset, more, total, request.label(), turn)?,
            space: CloudSpace {
                used: reply.size,
                capacity: reply.max_size,
            },
        })
    }

    /// Returns `None` if the record has neither a song nor a song ID.
    fn cloud_file(&self, record: FileRecord) -> Option<CloudFile> {
        let known = record
            .simple_song
            .and_then(|song| self.songs_from(vec![song], List::default()).pop());
        if known.is_none() && record.song_id == 0 {
            return None;
        }
        let mut song = known.unwrap_or_else(|| Song {
            id: SongId(record.song_id),
            title: Arc::default(),
            subtitle: None,
            artists: Arc::default(),
            album: AlbumRef {
                id: None,
                name: Arc::default(),
                artwork: Artwork::None,
            },
            duration: Duration::ZERO,
            disc: 0,
            number: 0,
            released_at: None,
            in_cloud: true,
            loudness: None,
            access: Access::FREE,
        });
        let name = record.file_name.unwrap_or_default();
        song.in_cloud = true;
        if song.title.is_empty() {
            song.title = text(record.song_name).unwrap_or_else(|| name.clone());
        }
        if song.artists.is_empty() {
            song.artists = text(record.artist)
                .map(|name| ArtistRef { id: None, name })
                .into_iter()
                .collect();
        }
        if song.album.name.is_empty() {
            song.album.name = record.album.unwrap_or_default();
        }
        Some(CloudFile {
            matched: match record.match_type {
                Some(kind) => kind == "matched",
                None => song.album.id.is_some(),
            },
            song,
            name,
            size: record.file_size,
            bitrate: record.bitrate.saturating_mul(1000),
            added_at: record.add_time,
        })
    }

    async fn delete_cloud_files(self: Arc<Self>, songs: Vec<SongId>) -> Result<Vec<SongId>> {
        let mut left = Vec::new();
        let mut failure = None;
        let mut deleted_any = false;
        for batch in songs.chunks(DELETED_AT_ONCE) {
            let ids: Vec<u64> = batch.iter().map(|song| song.0).collect();
            let request = Request::new("/api/cloud/del", Params::default().with("songIds", ids));
            match self.change(request, &[]).await {
                Ok(reply) => {
                    deleted_any = true;
                    // If there is no list of failures, there were none.
                    let failed = reply
                        .read::<DeletedReply>()
                        .map(|reply| reply.fail_ids)
                        .unwrap_or_default();
                    let failed: Vec<String> = failed.iter().map(plain).collect();
                    left.extend(
                        batch
                            .iter()
                            .filter(|song| failed.contains(&song.to_string())),
                    );
                }
                Err(error) => {
                    log::warn!("{} files were not deleted: {error}", batch.len());
                    left.extend_from_slice(batch);
                    failure.get_or_insert(error);
                }
            }
        }
        match failure {
            // Some files were deleted, and the answer has to say which ones.
            Some(error) if !deleted_any => Err(error),
            _ => Ok(left),
        }
    }

    async fn cloud_lyrics(self: Arc<Self>, song: SongId) -> Result<Lyrics> {
        let user = self.signed_in()?.0.user.id;
        let request = Request::new(
            "/api/cloud/lyric/get",
            Params::default()
                .with("songId", song.to_string())
                .with("userId", user.to_string())
                .with("lv", -1)
                .with("kv", -1),
        );
        let reply: LyricsReply = self.ask(&request).await?;
        Ok(lyrics::from_text(reply.lrc))
    }

    async fn cloud_media(
        self: &Arc<Self>,
        song: SongId,
        bitrate: u32,
        size: u64,
        name: &str,
    ) -> Result<Media> {
        self.signed_in()?;
        let request = Request::new(
            "/api/cloud/dowonload",
            Params::default().with("songId", song.to_string()),
        );
        let reply: DownloadReply = self.ask(&request).await?;
        let url = reply.url.filter(|url| !url.is_empty()).ok_or_else(|| {
            let detail = format!("{}: no URL for the file", request.label());
            Error::new(ErrorKind::Denied, detail)
        })?;

        Ok(Media {
            track: Track::Song(song),
            url: encrypted(url).into(),
            quality: Quality::of_rate(bitrate).unwrap_or(Quality::Standard),
            container: [reply.name.trim(), name.trim()]
                .into_iter()
                .find_map(|name| name.rsplit_once('.'))
                .map(|(_, ending)| container(ending)),
            size: if reply.size > 0 { reply.size } else { size },
            bitrate,
            gain: None,
            peak: None,
            md5: None,
            valid_for: ADDRESS_VALID,
            duration: None,
            trial: None,
        })
    }

    /// Returns the URL to use for a host other than the service's usual one. In
    /// tests, all of these hosts are on this machine.
    pub fn reach(&self, address: &str) -> Result<Url> {
        let wrong = || Error::new(ErrorKind::Protocol, "upload: not an address");
        let url = Url::parse(address).map_err(|_| wrong())?;
        if url.host_str().is_none() || !matches!(url.scheme(), "http" | "https") {
            return Err(wrong());
        }
        #[cfg(test)]
        if let Some(port) = self.tuning.files {
            let place = address.replacen("://", "/", 1);
            return Url::parse(&format!("http://127.0.0.1:{port}/{place}")).map_err(|_| wrong());
        }
        Ok(url)
    }
}

/// The service sends IDs both as text and as numbers.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    }
}
