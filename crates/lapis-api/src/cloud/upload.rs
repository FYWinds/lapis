//! Putting a file into the cloud drive.
//!
//! The service is asked whether it has the file already; if not, the file goes
//! to a storage. Then the service is told what it is, looks at it for a while,
//! and in the end the song is published into the drive.

use std::{
    collections::{BTreeMap, HashMap},
    ffi::OsStr,
    path::{Component, Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll},
    time::Duration,
};

use futures_util::Stream;
use lapis_model::{
    Answer, CloudFile, Error, ErrorKind, Result, SongId, Upload, UploadStep, Uploading, UserId,
};
use reqwest::{
    RequestBuilder, StatusCode,
    header::{CONTENT_TYPE, COOKIE, HeaderValue},
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    sync::mpsc::{self, UnboundedReceiver, UnboundedSender},
    task::block_in_place,
    time::sleep,
};

use super::{
    FileRecord, REQUEST_LIMIT,
    content::Content,
    nos::Target,
    oss::{News, Parts, Slot},
    plain,
};
use crate::{
    Api,
    client::Client,
    crypto,
    params::{Params, escape},
    records::json::{Head, List, loose},
    refusal,
    transport::{Request, describe, header},
};

/// The service's own client asks both without encryption. That would show the
/// sign-in to everybody on the way.
const MAIN_HOST: &str = "https://music.163.com";
const UPLOAD_HOST: &str = "https://musicupload.netease.com";

/// They know which hosts of the service's own storage are up.
const BALANCERS: [&str; 4] = [
    "http://wanproxy.127.net/lbs",
    "http://wanproxy-hz.127.net/lbs",
    "http://wanproxy-bj.127.net/lbs",
    "http://wanproxy-oversea.127.net/lbs",
];

const SOUND_ENDINGS: [&str; 8] = ["mp3", "aac", "wma", "wav", "ogg", "m4a", "ape", "flac"];

/// When the service does not say how large a file may be.
const USUAL_SIZE_LIMIT: u64 = 100 * 1024 * 1024;

/// Before asking for the first time whether the service is done with a file.
const FIRST_WAIT_MOST: Duration = Duration::from_secs(60);
const WAIT_LEAST: Duration = Duration::from_millis(500);
const WAIT_MOST: Duration = Duration::from_secs(30);
/// Questions in a row without an answer that end the waiting.
const SILENCE_LIMIT: u32 = 10;

const NO_SPACE: i64 = 506;
/// Wants proof of a human.
const RISKY: i64 = -462;

/// Shown to the user, in the words of the service's own client.
const NOT_SOUND: &str = "不支持该格式";
const TOO_LARGE: &str = "文件超过了云盘允许的大小";
const FORBIDDEN: &str = "涉嫌违规，无法上传";

/// Uploads that broke off and may go on where they were.
#[derive(Default)]
pub struct Unfinished(Mutex<HashMap<Whose, Place>>);

/// Whose file it is, and its digest.
type Whose = (UserId, String);

/// How far a file got. Good only as long as it goes to the same place again.
struct Place {
    bucket: String,
    key: String,
    so_far: SoFar,
}

#[derive(Clone)]
enum SoFar {
    /// The storage's name for it.
    Pieces(String),
    Parts(Parts),
}

impl Unfinished {
    fn change<T>(&self, change: impl FnOnce(&mut HashMap<Whose, Place>) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Steps {
    steps: UnboundedReceiver<UploadStep>,
    /// Gone after its result. Dropping it stops the upload.
    work: Option<Answer<CloudFile>>,
}

impl Stream for Steps {
    type Item = Result<UploadStep>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = &mut *self;
        let Some(work) = &mut this.work else {
            return Poll::Ready(None);
        };
        match this.steps.poll_recv(cx) {
            Poll::Ready(Some(step)) => Poll::Ready(Some(Ok(step))),
            Poll::Pending => Poll::Pending,
            // The work is over, and every step was handed on.
            Poll::Ready(None) => work.as_mut().poll(cx).map(|result| {
                this.work = None;
                Some(result.map(UploadStep::Done))
            }),
        }
    }
}

impl Api {
    pub(super) fn start_upload(&self, upload: Upload) -> Uploading {
        let (sender, steps) = mpsc::unbounded_channel();
        let work = self.run(move |client| client.upload(upload, sender));
        Box::pin(Steps {
            steps,
            work: Some(work),
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LimitReply {
    /// Bytes, as text.
    #[serde(default)]
    max_private_cloud_upload_size: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckReply {
    #[serde(default)]
    song_id: Value,
    #[serde(default = "yes", deserialize_with = "loose")]
    need_upload: bool,
}

fn yes() -> bool {
    true
}

/// Leave to put one file into a storage, and which one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SlotRecord {
    bucket: String,
    key: String,
    token: String,
    #[serde(default)]
    resource_id: Value,
    channel: i64,
    access_key_id: Option<String>,
    secret_access_key: Option<String>,
    endpoint: Option<String>,
}

#[derive(Deserialize)]
struct SlotReply {
    data: SlotRecord,
}

#[derive(Deserialize)]
struct SmallSlotReply {
    result: SmallSlot,
}

/// The same for a picture or lyrics.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SmallSlot {
    bucket: String,
    object_key: String,
    token: String,
    doc_id: Value,
}

#[derive(Deserialize)]
struct BalancerReply {
    upload: List<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnteredReply {
    #[serde(default)]
    song_id: Value,
    #[serde(default, deserialize_with = "loose")]
    exists: bool,
    /// Seconds.
    #[serde(default, deserialize_with = "loose")]
    wait_time: u64,
    #[serde(default, deserialize_with = "loose")]
    private_cloud: Option<Entered>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entered {
    #[serde(default, deserialize_with = "loose")]
    simple_song: EnteredSong,
    #[serde(default, deserialize_with = "loose")]
    msg: Option<String>,
}

#[derive(Default, Deserialize)]
struct EnteredSong {
    #[serde(default, deserialize_with = "loose")]
    id: u64,
    #[serde(default, deserialize_with = "loose")]
    mst: i64,
}

#[derive(Deserialize)]
struct StatusReply {
    #[serde(default, deserialize_with = "loose")]
    statuses: HashMap<String, Status>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    status: i64,
    /// Seconds.
    #[serde(default, deserialize_with = "loose")]
    wait_time: u64,
    #[serde(default, deserialize_with = "loose")]
    error_message: Option<String>,
}

/// The service is done with a file.
const READY: i64 = 9;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PublishedReply {
    #[serde(default, deserialize_with = "loose")]
    private_cloud: FileRecord,
}

/// An answer of the hosts for uploads.
struct Answered {
    label: &'static str,
    code: i64,
    message: Option<String>,
    body: String,
}

impl Answered {
    fn read<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_str(&self.body).map_err(|_| {
            let detail = format!("{}: unexpected answer", self.label);
            Error::new(ErrorKind::Protocol, detail)
        })
    }

    fn accept(self, known: &[(i64, ErrorKind)]) -> Result<Self> {
        if self.code == refusal::OK {
            return Ok(self);
        }
        let message = self.message.as_deref();
        Err(refusal::of_change(self.label, self.code, message, known))
    }
}

/// A file that is where it belongs, for the service to be told.
struct Stored {
    resource: String,
    object: String,
}

impl Client {
    async fn upload(
        self: Arc<Self>,
        upload: Upload,
        steps: UnboundedSender<UploadStep>,
    ) -> Result<CloudFile> {
        let user = self.state().signed_in()?.user.id;
        let Upload {
            path,
            tags,
            bitrate,
        } = upload;
        let kbps = bitrate.saturating_add(500) / 1000;
        let (name, stem) = (words(path.file_name()), words(path.file_stem()));
        let ending = words(path.extension()).to_lowercase();
        if !SOUND_ENDINGS.contains(&ending.as_str()) {
            return Err(refused(ErrorKind::Refused, "not a file it takes").with_notice(NOT_SOUND));
        }

        let content = Content::open(&path)?;
        let size = content.size();
        if size == 0 {
            return Err(refused(ErrorKind::Refused, "an empty file").with_notice(NOT_SOUND));
        }
        if size > self.size_limit().await {
            return Err(refused(ErrorKind::Limit, "too large a file").with_notice(TOO_LARGE));
        }
        let space = self.cloud_files(None).await?.space;
        if space.capacity > 0 && space.used.saturating_add(size) > space.capacity {
            return Err(refused(ErrorKind::Limit, "the drive has no room for it"));
        }

        let digest = content.md5().await?;
        tell(&steps, UploadStep::Sent(0));
        let checked = self
            .ask_uploads(
                MAIN_HOST,
                "/api/cloud/upload/check",
                json!({
                    "bitrate": kbps,
                    "checkToken": "",
                    "ext": format!(".{ending}"),
                    "length": size,
                    "md5": digest,
                    "songId": "0",
                    "version": 1,
                }),
            )
            .await?
            .accept(&[
                (NO_SPACE, ErrorKind::Limit),
                (RISKY, ErrorKind::Verification),
            ])?;
        let checked: CheckReply = checked.read()?;
        let song = plain(&checked.song_id);
        if song.is_empty() {
            return Err(refused(ErrorKind::Server, "the file got no number"));
        }

        let stored = if checked.need_upload {
            let file_name = format!("{stem}.{ending}");
            let whose = (user, digest.clone());
            Some(self.store(&content, &file_name, whose, &steps).await?)
        } else {
            None
        };
        tell(&steps, UploadStep::Processing);

        let mut entry = json!({
            "bitrate": kbps,
            "filename": name,
            "md5": digest,
            "songid": song,
        });
        if let Some(Stored { resource, object }) = stored {
            entry["resourceId"] = resource.into();
            entry["objectKey"] = object.into();
        }
        let title = if tags.title.is_empty() {
            &stem
        } else {
            &*tags.title
        };
        for (field, value) in [
            ("song", title),
            ("album", &*tags.album),
            ("artist", &*tags.artist),
        ] {
            if !value.is_empty() {
                entry[field] = value.into();
            }
        }
        let cover = block_in_place(|| cover_beside(&path, &stem, &tags.album));
        if let Some(cover) = self.store_beside(cover, "image").await {
            entry["coverid"] = cover.into();
        }
        let lyrics = block_in_place(|| lyrics_beside(&path, &stem));
        if let Some(lyrics) = self.store_beside(lyrics, "txt").await {
            entry["lyricid"] = lyrics.into();
            entry["lyrictype"] = "lrc".into();
        }
        let (song, wait) = self.enter(entry).await?;
        self.uploads.change(|places| places.remove(&(user, digest)));
        if let Some(wait) = wait {
            self.until_ready(song, wait).await?;
        }

        let mut record = self.publish(song).await?;
        record.song_id = song.0;
        record.file_name = Some(name.as_str().into());
        if record.file_size == 0 {
            record.file_size = size;
        }
        if record.bitrate == 0 {
            record.bitrate = kbps;
        }
        if record.add_time == 0 {
            record.add_time = crate::cookies::now();
        }
        record.song_name.get_or_insert_with(|| title.into());
        record.artist.get_or_insert(tags.artist);
        record.album.get_or_insert(tags.album);
        self.cloud_file(record)
            .ok_or_else(|| refused(ErrorKind::Server, "the file got no song"))
    }

    async fn size_limit(self: &Arc<Self>) -> u64 {
        let version =
            |version: &str| json!({"version": version, "bitArchitecture": 64}).to_string();
        let appver = &self.start().await.version.appver;
        let request = Request::new(
            "/api/pc/version",
            Params::default()
                .with("core", version(appver))
                .with("native", version(""))
                .with("orpheus", version("")),
        );
        match self.ask::<LimitReply>(&request).await {
            Ok(reply) => plain(&reply.max_private_cloud_upload_size)
                .parse()
                .unwrap_or(USUAL_SIZE_LIMIT),
            Err(error) => {
                log::warn!("the usual limit for uploads is assumed: {error}");
                USUAL_SIZE_LIMIT
            }
        }
    }

    /// Sends the file to the storage the service names, from where an earlier
    /// attempt got to.
    async fn store(
        self: &Arc<Self>,
        content: &Content,
        name: &str,
        whose: Whose,
        steps: &UnboundedSender<UploadStep>,
    ) -> Result<Stored> {
        let slot = self.slot(name, &whose.1).await?;
        let earlier = self.uploads.change(|places| {
            places
                .get(&whose)
                .filter(|place| place.bucket == slot.bucket && place.key == slot.key)
                .map(|place| place.so_far.clone())
        });
        let resumed = earlier.is_some();
        let mut result = self.fill(&slot, content, earlier, &whose, steps).await;
        if resumed && matches!(&result, Err(error) if error.kind == ErrorKind::NotFound) {
            self.uploads.change(|places| places.remove(&whose));
            tell(steps, UploadStep::Sent(0));
            result = self.fill(&slot, content, None, &whose, steps).await;
        }
        result.map_err(|error| match error.kind {
            // It is the storage that was not found, not what the user sees.
            ErrorKind::NotFound => Error {
                kind: ErrorKind::Server,
                ..error
            },
            _ => error,
        })?;
        tell(steps, UploadStep::Sent(content.size()));
        Ok(Stored {
            resource: plain(&slot.resource_id),
            object: format!("{}/{}", slot.bucket, slot.key),
        })
    }

    async fn fill(
        &self,
        slot: &SlotRecord,
        content: &Content,
        earlier: Option<SoFar>,
        whose: &Whose,
        steps: &UnboundedSender<UploadStep>,
    ) -> Result<()> {
        let remember = |so_far| {
            let place = Place {
                bucket: slot.bucket.clone(),
                key: slot.key.clone(),
                so_far,
            };
            self.uploads
                .change(|places| places.insert(whose.clone(), place));
        };
        match slot.channel {
            1 => {
                let hosts = self.storage_hosts(&slot.bucket).await?;
                let target = Target {
                    hosts: &hosts,
                    bucket: &slot.bucket,
                    key: &slot.key,
                    token: &slot.token,
                    content_type: None,
                    content_md5: None,
                };
                let context = match earlier {
                    Some(SoFar::Pieces(context)) => Some(context),
                    _ => None,
                };
                let mut arrived = |context: &str, sent| {
                    remember(SoFar::Pieces(context.to_owned()));
                    tell(steps, UploadStep::Sent(sent));
                };
                self.put_pieces(&target, content, context, &mut arrived)
                    .await
            }
            3 => {
                let (Some(endpoint), Some(id), Some(secret)) =
                    (&slot.endpoint, &slot.access_key_id, &slot.secret_access_key)
                else {
                    return Err(refused(ErrorKind::Protocol, "a storage without a key"));
                };
                let rented = Slot {
                    endpoint,
                    bucket: &slot.bucket,
                    key: &slot.key,
                    id,
                    secret,
                    token: &slot.token,
                };
                let parts = match earlier {
                    Some(SoFar::Parts(parts)) => Some(parts),
                    _ => None,
                };
                let resumed = parts.is_some();
                let mut heard = |news: News<'_>, sent| {
                    match news {
                        News::Begun(_) if resumed => {}
                        News::Begun(upload) => remember(SoFar::Parts(Parts {
                            upload: upload.to_owned(),
                            done: BTreeMap::new(),
                        })),
                        News::Arrived(number, tag) => self.uploads.change(|places| {
                            if let Some(place) = places.get_mut(whose)
                                && let SoFar::Parts(parts) = &mut place.so_far
                            {
                                parts.done.insert(number, tag.to_owned());
                            }
                        }),
                    }
                    tell(steps, UploadStep::Sent(sent));
                };
                self.put_parts(&rented, content, parts, &mut heard).await
            }
            channel => {
                let detail = format!("a storage of kind {channel}");
                Err(refused(ErrorKind::Protocol, &detail))
            }
        }
    }

    async fn slot(self: &Arc<Self>, name: &str, digest: &str) -> Result<SlotRecord> {
        let mut form = String::new();
        for (field, value) in [
            ("bizKey", "9af6516d"),
            ("bucket", "jd-musicrep-privatecloud-audio-public"),
            ("channel", "3"),
            ("filename", name),
            ("md5", digest),
            ("type", "audio"),
        ] {
            form.push_str(field);
            form.push('=');
            form.extend(escape(value));
            form.push('&');
        }
        let path = "/api/whale/token/alloc";
        let mut reply = self
            .send_uploads(UPLOAD_HOST, path, None, form.clone())
            .await;
        if is_worth_repeating(&reply) {
            reply = self.send_uploads(UPLOAD_HOST, path, None, form).await;
        }
        Ok(reply?.accept(&[])?.read::<SlotReply>()?.data)
    }

    async fn storage_hosts(&self, bucket: &str) -> Result<Vec<String>> {
        let mut query = String::from("?version=1.0&bucketname=");
        query.extend(escape(bucket));
        for balancer in BALANCERS {
            let url = self.reach(&format!("{balancer}{query}"))?;
            let request = self.transport.files.get(url).timeout(REQUEST_LIMIT);
            let body = match receive(request).await {
                Ok(body) => body,
                Err(error) => {
                    log::debug!("storage hosts: {}", error.detail);
                    continue;
                }
            };
            let hosts = serde_json::from_slice::<BalancerReply>(&body)
                .map(|reply| reply.upload.items)
                .unwrap_or_default();
            if !hosts.is_empty() {
                return Ok(hosts
                    .into_iter()
                    .map(|host| {
                        if host.contains("://") {
                            host
                        } else {
                            format!("http://{host}")
                        }
                    })
                    .collect());
            }
        }
        Err(refused(ErrorKind::Offline, "no storage host is known"))
    }

    /// Stores a picture or lyrics that lie beside a song, and returns the
    /// service's name for them. A song is worth uploading without them.
    async fn store_beside(self: &Arc<Self>, path: Option<PathBuf>, kind: &str) -> Option<String> {
        let path = path?;
        match self.store_small(&path, kind).await {
            Ok(name) => Some(name),
            Err(error) => {
                log::warn!("a song goes without its {kind}: {error}");
                None
            }
        }
    }

    async fn store_small(self: &Arc<Self>, path: &Path, kind: &str) -> Result<String> {
        let ending = match words(path.extension()).to_lowercase().as_str() {
            "jpg" => "jpeg".to_owned(),
            ending => ending.to_owned(),
        };
        let kind = match (kind, ending.as_str()) {
            ("txt", "krc" | "qrc" | "trc") => "other",
            _ => kind,
        };
        let content = Content::open(path)?;
        let wanted = json!({
            "ext": ending,
            "filename": words(path.file_stem()),
            "type": kind,
        });
        let path = "/api/nos/token/alloc";
        let mut reply = self.ask_uploads(UPLOAD_HOST, path, wanted.clone()).await;
        if is_worth_repeating(&reply) {
            reply = self.ask_uploads(UPLOAD_HOST, path, wanted).await;
        }
        let slot = reply?.accept(&[])?.read::<SmallSlotReply>()?.result;
        let hosts = self.storage_hosts(&slot.bucket).await?;
        let content_type = (kind == "image").then(|| format!("image/{ending}"));
        let target = Target {
            hosts: &hosts,
            bucket: &slot.bucket,
            key: &slot.object_key,
            token: &slot.token,
            content_type: content_type.as_deref(),
            content_md5: None,
        };
        self.put_pieces(&target, &content, None, &mut |_, _| {})
            .await?;
        Some(plain(&slot.doc_id))
            .filter(|name| !name.is_empty())
            .ok_or_else(|| refused(ErrorKind::Protocol, "a file without a name"))
    }

    /// Tells the service what the file is. Returns its song, and how long to
    /// wait before asking about it; `None` when it is ready.
    async fn enter(self: &Arc<Self>, entry: Value) -> Result<(SongId, Option<Duration>)> {
        let mut answer = self
            .ask_uploads(UPLOAD_HOST, "/api/upload/cloud/info/v2", entry)
            .await?;
        let entered = answer.read::<EnteredReply>();
        if answer.code == 409
            && let Ok(EnteredReply {
                private_cloud: Some(Entered { msg: Some(why), .. }),
                ..
            }) = &entered
        {
            answer.message = Some(why.clone());
        }
        if answer.code == 410 && answer.message.as_deref().is_none_or(str::is_empty) {
            answer.message = Some(FORBIDDEN.to_owned());
        }
        answer.accept(&[(NO_SPACE, ErrorKind::Limit)])?;
        let entered = entered?;
        let file = entered
            .private_cloud
            .ok_or_else(|| refused(ErrorKind::Server, "the file was not entered"))?;
        let song = match file.simple_song.id {
            0 => plain(&entered.song_id).parse().unwrap_or(0),
            id => id,
        };
        if song == 0 {
            return Err(refused(ErrorKind::Server, "the file got no song"));
        }
        let ready = entered.exists || file.simple_song.mst == READY;
        let wait = Duration::from_secs(entered.wait_time).min(FIRST_WAIT_MOST);
        Ok((SongId(song), (!ready).then_some(wait)))
    }

    /// Waits for the service to have looked at the file.
    async fn until_ready(self: &Arc<Self>, song: SongId, first: Duration) -> Result<()> {
        let mut wait = first;
        let mut silent = 0;
        loop {
            sleep(wait).await;
            let request = Request::new(
                "/api/v1/cloud/music/status",
                Params::default().with("songIds", vec![song.0]),
            );
            let reply: StatusReply = match self.ask(&request).await {
                Ok(reply) => reply,
                Err(error)
                    if matches!(error.kind, ErrorKind::Offline | ErrorKind::Server)
                        && silent < SILENCE_LIMIT =>
                {
                    silent += 1;
                    wait = WAIT_MOST;
                    continue;
                }
                Err(error) => return Err(error),
            };
            silent = 0;
            let status = reply.statuses.get(&song.to_string());
            let status = status.ok_or_else(|| refused(ErrorKind::Server, "no word of the file"))?;
            match status.status {
                READY => return Ok(()),
                0 | 1 => {
                    wait = Duration::from_secs(status.wait_time).clamp(WAIT_LEAST, WAIT_MOST);
                }
                -1 => {
                    let error = refused(ErrorKind::Refused, "the service cannot use the file");
                    return Err(match &status.error_message {
                        Some(why) if !why.is_empty() => error.with_notice(why.as_str()),
                        _ => error,
                    });
                }
                other => {
                    let detail = format!("the file came to status {other}");
                    return Err(refused(ErrorKind::Server, &detail));
                }
            }
        }
    }

    async fn publish(self: &Arc<Self>, song: SongId) -> Result<FileRecord> {
        let request = Request::new(
            "/api/cloud/pub/v2",
            Params::default().with("songid", song.to_string()),
        );
        let reply = self
            .change(request, &[(NO_SPACE, ErrorKind::Limit)])
            .await?;
        // It is there, whatever else the answer says.
        Ok(reply
            .read::<PublishedReply>()
            .map(|reply| reply.private_cloud)
            .unwrap_or_default())
    }

    /// Asks one of the hosts for uploads. They want the device described in
    /// another form than the usual host does, and answer without encryption.
    async fn ask_uploads(
        self: &Arc<Self>,
        host: &str,
        path: &'static str,
        mut params: Value,
    ) -> Result<Answered> {
        let mut number = [0; 4];
        getrandom::fill(&mut number)
            .map_err(|_| refused(ErrorKind::Storage, "the system has no random numbers"))?;
        params["header"] = json!({
            "appver": self.start().await.version.appver,
            "clientSign": self.identity.client_sign,
            "deviceId": self.identity.device_id,
            "os": "pc",
            "requestId": format!("{:08}", u32::from_le_bytes(number) % 100_000_000),
        });
        let body = crypto::unsigned_body(path, &params.to_string());
        self.send_uploads(host, path, Some("/eapi/"), body).await
    }

    /// `form` takes the place of `/api/` in the address.
    async fn send_uploads(
        self: &Arc<Self>,
        host: &str,
        path: &'static str,
        form: Option<&str>,
        body: String,
    ) -> Result<Answered> {
        let target = match form {
            Some(form) => path.replacen("/api/", form, 1),
            None => path.to_owned(),
        };
        let version = &self.start().await.version;
        let mut cookie = header(self.cookie_line(version, None, &target))?;
        cookie.set_sensitive(true);
        let request = self
            .transport
            .files
            .post(self.reach(&format!("{host}{target}"))?)
            .timeout(REQUEST_LIMIT)
            .header(COOKIE, cookie)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_static("application/x-www-form-urlencoded"),
            )
            .body(body);
        let named = |error: Error| Error::new(error.kind, format!("{path}: {}", error.detail));
        let body = receive(request).await.map_err(named)?;
        let body = crypto::open_answer(body)
            .map_err(|reason| named(Error::new(ErrorKind::Protocol, reason)))?;
        let mut answered = Answered {
            label: path,
            code: refusal::OK,
            message: None,
            body,
        };
        let head: Head = answered.read()?;
        if let Some(code) = head.code.0.filter(|&code| code != 0) {
            answered.code = code;
        }
        answered.message = head.msg.or(head.message);
        log::debug!("{path}: code {}", answered.code);
        Ok(answered)
    }
}

async fn receive(request: RequestBuilder) -> Result<Vec<u8>> {
    let broken = |error: reqwest::Error| Error::new(ErrorKind::Offline, describe(&error));
    let response = request.send().await.map_err(broken)?;
    let status = response.status();
    if status != StatusCode::OK {
        let detail = format!("HTTP {}", status.as_u16());
        return Err(Error::new(ErrorKind::Server, detail));
    }
    Ok(response.bytes().await.map_err(broken)?.into())
}

/// Asking for leave to store something does nothing yet, so it can be asked for
/// twice.
fn is_worth_repeating(reply: &Result<Answered>) -> bool {
    matches!(reply, Err(error) if error.kind == ErrorKind::Offline)
}

fn tell(steps: &UnboundedSender<UploadStep>, step: UploadStep) {
    // Nobody listens any more once the upload is given up; that is no failure.
    let _ = steps.send(step);
}

fn words(part: Option<&OsStr>) -> String {
    part.map(|part| part.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn refused(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("upload: {detail}"))
}

/// The picture of a song, where people keep them.
fn cover_beside(song: &Path, stem: &str, album: &str) -> Option<PathBuf> {
    let dir = song.parent()?;
    let candidates = [stem, album]
        .into_iter()
        .filter(|name| is_file_name(name))
        .flat_map(|name| {
            ["", "album", "cover", "picture"]
                .into_iter()
                .flat_map(move |below| {
                    ["jpg", "png"].map(|ending| dir.join(below).join(format!("{name}.{ending}")))
                })
        });
    first_file(candidates)
}

fn lyrics_beside(song: &Path, stem: &str) -> Option<PathBuf> {
    let dir = song.parent()?;
    let candidates = ["krc", "lrc", "qrc", "trc"].into_iter().flat_map(|ending| {
        ["", "lyric", "lrc"].map(|below| dir.join(below).join(format!("{stem}.{ending}")))
    });
    first_file(candidates)
}

/// The name of an album comes out of a file and must not lead anywhere else.
fn is_file_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == name
    ) && !name.contains(':')
}

fn first_file(mut candidates: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.find(|path| {
        path.metadata()
            .is_ok_and(|found: std::fs::Metadata| found.is_file() && found.len() > 0)
    })
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use super::*;

    #[test]
    fn pictures_and_lyrics_are_found_beside_the_song() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let song = dir.path().join("a.mp3");
        fs::create_dir_all(dir.path().join("music/cover"))?;
        fs::create_dir(dir.path().join("lyric"))?;
        assert_eq!(cover_beside(&song, "a", "b"), None);

        fs::create_dir(dir.path().join("cover"))?;
        fs::write(dir.path().join("b.jpg"), "x")?;
        fs::write(dir.path().join("cover/a.png"), "x")?;
        fs::write(dir.path().join("a.jpg"), "")?;
        // The song's own name goes first, wherever the file lies.
        let found = cover_beside(&song, "a", "b");
        assert_eq!(found, Some(dir.path().join("cover").join("a.png")));
        assert_eq!(
            cover_beside(&song, "c", "b"),
            Some(dir.path().join("b.jpg"))
        );

        fs::write(dir.path().join("lyric/a.krc"), "x")?;
        fs::write(dir.path().join("a.lrc"), "x")?;
        let found = lyrics_beside(&song, "a");
        assert_eq!(found, Some(dir.path().join("lyric").join("a.krc")));

        // An album cannot name a file somewhere else.
        let song = dir.path().join("music").join("a.mp3");
        for album in ["../b", "..", "/b", "C:b", ""] {
            assert_eq!(cover_beside(&song, "c", album), None, "{album}");
        }
        Ok(())
    }
}
