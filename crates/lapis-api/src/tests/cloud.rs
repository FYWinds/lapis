//! The user's cloud drive.

use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};

use futures_util::StreamExt;
use lapis_model::{
    Cloud, Container, Error, ErrorKind, FileTags, Label, SongId, Upload, UploadStep, Uploading,
};
use serde_json::{Value, json};

use super::{
    Bench, LOG, SECRET, block_on, eventually,
    server::{Listener, Say, Seen, Service},
    tell,
};
use crate::crypto::server::open_body;

const LIST: &str = "/api/v1/cloud/get";
const STATUS: &str = "/api/v1/cloud/music/status";
const PUBLISH: &str = "/api/cloud/pub/v2";
const CHECK: &str = "/https/music.163.com/eapi/cloud/upload/check";
const LEAVE: &str = "/https/music.163.com/api/whale/token/alloc";
const SMALL_LEAVE: &str = "/https/music.163.com/eapi/nos/token/alloc";
const ENTER: &str = "/https/music.163.com/eapi/upload/cloud/info/v2";
const PIECES: &str = "/http/storage.example/bucket/dir%2Fkey";
const PARTS: &str = "/https/bucket.oss.example/dir/key";

const MIB: usize = 1024 * 1024;

pub fn serve(service: &Service) {
    service.on("/api/pc/version", |_| {
        Say::json(json!({"code": 200, "maxPrivateCloudUploadSize": "8388608"}))
    });
    service.on(LIST, |request| {
        let more = request.params["offset"] == "0";
        Say::json(
            json!({"code": 200, "count": 5, "hasMore": more, "size": 1000,
                "maxSize": 100_000_000, "data": [
                {"songId": 1, "matchType": "matched", "fileName": "a.flac", "fileSize": 10,
                 "bitrate": 900, "addTime": 5, "songName": "tag", "artist": "tag", "album": "tag",
                 "simpleSong": {"id": 1, "name": "Song", "ar": [{"id": 2, "name": "Artist"}],
                                "al": {"id": 3, "name": "Album"}}},
                {"songId": 4, "matchType": "unmatched", "fileName": "b.mp3", "bitrate": 128,
                 "songName": "", "artist": "me", "album": "mine",
                 "simpleSong": {"id": 4, "name": null, "ar": [{"id": 0, "name": null}],
                                "al": {"id": 0, "name": null}}},
                {"songId": 5, "fileName": "c.mp3", "songName": "alone", "simpleSong": "?"},
                {"fileName": "of nothing"},
            ]}),
        )
    });
    service.on(STATUS, |_| {
        Say::json(json!({"code": 200, "statuses": {"44": {"status": 9}}}))
    });
    service.on(PUBLISH, |_| {
        Say::json(
            json!({"code": 201, "privateCloud": {"addTime": 5, "bitrate": 320,
            "simpleSong": {"id": 44, "name": "Song", "ar": [], "al": {"id": 3, "name": "Album"}}}}),
        )
    });
}

#[test]
fn deleting_tells_what_is_left() {
    let bench = Bench::signed_in();
    let path = "/api/cloud/del";
    let delete = |songs: Vec<u64>| {
        let songs = songs.into_iter().map(SongId).collect();
        block_on(bench.api.delete_cloud_files(songs))
    };
    let reply = json!({"code": 200, "succIds": [1], "failIds": ["2", 9]});
    bench.service.say(path, Say::json(reply));
    assert_eq!(delete(vec![1, 2]), Ok(vec![SongId(2)]));
    let sent = bench.service.last(path).business();
    assert_eq!(sent, json!({"songIds": "[1,2]"}));

    // If only some files were deleted, the rest is returned. If none were, it
    // fails.
    bench.service.usual(path);
    bench.service.on(path, |request| {
        let ids = request.params["songIds"].as_str().expect("text");
        let code = if ids.starts_with("[0,") { 200 } else { 512 };
        Say::json(json!({"code": code}))
    });
    assert_eq!(delete((0..1001).collect()), Ok(vec![SongId(1000)]));
    let error = delete(vec![1]).expect_err("refused");
    assert_eq!(error.kind, ErrorKind::Refused);
}

#[test]
fn files_can_be_had_whatever_is_known_of_them() {
    let bench = Bench::signed_in();
    let files = block_on(bench.api.cloud_files(None)).expect("files");
    let [first, second, third] = &files.page.items[..] else {
        panic!("{} files", files.page.items.len());
    };
    assert!(first.matched && !second.matched);
    let song = &second.song;
    assert_eq!((&*song.title, &*song.album.name), ("b.mp3", "mine"));
    assert_eq!((third.song.id, &*third.song.title), (SongId(5), "alone"));

    let broken = Say::json(json!({"code": 500}));
    bench.service.say("/api/v3/song/detail", broken);
    let path = "/api/cloud/dowonload";
    let reply = json!({"code": 200, "name": "", "size": 11, "url": "http://m7.example/a"});
    bench.service.say(path, Say::json(reply));
    let found = block_on(bench.api.cloud_download(first)).expect("a URL");
    assert_eq!(found.label, Label::default());
    assert_eq!(&*found.media.url, "https://m7.example/a");
    assert_eq!(found.media.container, Some(Container::Flac));
}

/// The usual answers of the upload hosts.
fn storage(request: &Seen, channel: i64) -> Say {
    let reply = match request.path.as_str() {
        CHECK => json!({"code": 200, "songId": "33", "needUpload": true}),
        LEAVE => json!({"code": 200, "data": {"bucket": "bucket", "key": "dir/key",
            "token": "S3CRET-token", "outerUrl": "", "resourceId": 77, "channel": channel,
            "accessKeyId": "id", "secretAccessKey": "S3CRET", "endpoint": "oss.example"}}),
        SMALL_LEAVE => json!({"code": 200, "result": {"bucket": "bucket",
            "objectKey": "dir/key", "token": "S3CRET-small", "docId": 88}}),
        ENTER => json!({"code": 200, "songId": "44", "exists": false, "waitTime": 0,
            "privateCloud": {"simpleSong": {"id": 44, "mst": 0}}}),
        "/http/wanproxy.127.net/lbs" => return Say::Status(503),
        "/http/wanproxy-hz.127.net/lbs" => {
            json!({"lbs": "x", "upload": ["http://storage.example"]})
        }
        PIECES => {
            let end = number(request, "offset") + request.body.len();
            json!({"requestId": "r", "offset": end, "context": "con/text", "callbackRetMsg": ""})
        }
        PARTS => {
            let query = request
                .target
                .split_once('?')
                .map_or("", |(_, query)| query);
            if query == "uploads" {
                return Say::Bytes(b"<R><UploadId>UP</UploadId></R>".to_vec());
            }
            let tag = format!("\"tag{}\"", number(request, "partNumber"));
            return Say::Full {
                headers: vec![("ETag", tag)],
                body: Vec::new(),
            };
        }
        other => panic!("unexpected request to {other}"),
    };
    Say::Bytes(reply.to_string().into_bytes())
}

/// Returns zero if the URL does not contain it.
fn number(request: &Seen, name: &str) -> usize {
    let query = request
        .target
        .split_once('?')
        .map_or("", |(_, query)| query);
    let mut pairs = query.split('&').filter_map(|pair| pair.split_once('='));
    pairs
        .find(|(known, _)| *known == name)
        .map_or(0, |(_, value)| value.parse().expect("a number"))
}

fn sound(size: usize) -> Vec<u8> {
    (0..size).map(|at| (at % 251) as u8).collect()
}

struct Uploads {
    bench: Bench,
    hosts: Arc<Listener>,
    dir: tempfile::TempDir,
}

impl Uploads {
    fn start(handler: impl Fn(&Seen) -> Say + Send + Sync + 'static) -> Self {
        let hosts = Arc::new(Listener::start(handler));
        let bench = Bench::with_files(&hosts);
        bench.sign_in();
        // The interval between status requests for a file.
        bench.clock.skip(Duration::from_millis(500));
        Self {
            bench,
            hosts,
            dir: tempfile::tempdir().expect("a directory"),
        }
    }

    fn begin(&self, name: &str, size: usize) -> Uploading {
        let path = self.dir.path().join(name);
        fs::write(&path, sound(size)).expect("a file");
        self.bench.api.upload(Upload {
            path,
            tags: FileTags {
                title: "Title".into(),
                artist: "Artist".into(),
                album: "".into(),
                duration: Duration::from_secs(60),
            },
            bitrate: 320_400,
        })
    }

    fn upload(&self, name: &str, size: usize) -> (Vec<UploadStep>, Option<Error>) {
        let mut stream = self.begin(name, size);
        let mut steps = Vec::new();
        while let Some(step) = block_on(stream.next()) {
            match step {
                Ok(step) => steps.push(step),
                Err(error) => {
                    assert!(
                        block_on(stream.next()).is_none(),
                        "an error is the last item"
                    );
                    return (steps, Some(error));
                }
            }
        }
        (steps, None)
    }

    /// The decrypted parameters of the latest request.
    fn asked(&self, path: &str) -> Value {
        let body = self.hosts.last(path).body;
        let (inner, params) = open_body(str::from_utf8(&body).expect("text"));
        assert!(path.ends_with(&inner.replacen("/api/", "/eapi/", 1)));
        params
    }
}

#[test]
fn a_file_goes_there_piece_by_piece() {
    let uploads = Uploads::start(|request| storage(request, 1));
    let size = MIB + MIB / 2;
    let (steps, error) = uploads.upload("a b&c.MP3", size);
    assert_eq!(error, None);
    let sent = |bytes: usize| UploadStep::Sent(bytes as u64);
    let [
        start,
        first,
        last @ ..,
        UploadStep::Processing,
        UploadStep::Done(file),
    ] = &steps[..]
    else {
        panic!("{steps:?}");
    };
    assert_eq!((start, first), (&sent(0), &sent(MIB)));
    assert!(last.iter().all(|step| *step == sent(size)) && !last.is_empty());
    assert_eq!((file.song.id, &*file.name), (SongId(44), "a b&c.MP3"));
    assert_eq!((file.size, file.bitrate), (size as u64, 320_000));

    let md5 = "b3f06da4651d215aab53a33384cc94d1";
    let check = uploads.asked(CHECK);
    assert_eq!(
        (&check["md5"], &check["length"]),
        (&json!(md5), &json!(size))
    );
    // Forms are encoded differently than parameters.
    let leave = String::from_utf8(uploads.hosts.last(LEAVE).body).expect("text");
    let form = format!("&filename=a%20b%26c.mp3&md5={md5}&type=audio&");
    assert!(leave.ends_with(&form), "{leave}");

    let pieces: Vec<Seen> = uploads.hosts.seen();
    let pieces: Vec<&Seen> = pieces.iter().filter(|seen| seen.path == PIECES).collect();
    let queries: Vec<&str> = pieces
        .iter()
        .filter_map(|piece| piece.target.split_once('?').map(|(_, query)| query))
        .collect();
    assert_eq!(
        queries,
        [
            "offset=0&complete=false&version=1.0",
            "offset=1048576&complete=true&context=con%2Ftext&version=1.0"
        ]
    );
    let bytes: Vec<u8> = pieces.iter().flat_map(|piece| piece.body.clone()).collect();
    assert!(bytes == sound(size), "the file arrived unchanged");
    for piece in pieces {
        assert_eq!(piece.header("x-nos-token"), "S3CRET-token");
        assert!(
            piece.cookie().is_empty(),
            "the storage must not get any cookies"
        );
    }

    let entry = uploads.asked(ENTER);
    assert_eq!(entry["objectKey"], "bucket/dir/key");
    assert_eq!(
        (&entry["resourceId"], &entry["songid"]),
        (&json!("77"), &json!("33"))
    );
    assert_eq!(
        (&entry["filename"], &entry["song"]),
        (&json!("a b&c.MP3"), &json!("Title"))
    );
    let published = uploads.bench.service.last(PUBLISH).business();
    assert_eq!(published, json!({"songid": "44"}));

    let log = LOG.lock().expect("the log");
    assert!(!log.contains("S3CRET") && !log.contains(SECRET) && !log.contains("a b&c"));
}

#[test]
fn a_file_the_service_has_is_not_sent() {
    let uploads = Uploads::start(|request| match request.path.as_str() {
        CHECK => Say::Bytes(br#"{"code":200,"songId":"33","needUpload":false}"#.to_vec()),
        _ => storage(request, 1),
    });
    assert_eq!(uploads.upload("a.mp3", 100).1, None);
    let entry = uploads.asked(ENTER);
    assert!(entry.get("resourceId").is_none() && entry.get("objectKey").is_none());
    assert_eq!(uploads.hosts.seen().len(), 2);
}

#[test]
fn an_upload_goes_on_where_it_broke_off() {
    let failures = AtomicUsize::new(1);
    let uploads = Uploads::start(move |request| {
        if request.target.contains("?uploadContext&context=con%2Ftext") {
            return Say::Bytes(br#"{"offset":1048576}"#.to_vec());
        }
        let is_second = request.path == PIECES && number(request, "offset") > 0;
        if is_second && failures.swap(0, Relaxed) > 0 {
            return Say::Status(403);
        }
        storage(request, 1)
    });
    let size = MIB + 100;
    let (steps, error) = uploads.upload("a.mp3", size);
    assert_eq!(error.expect("interrupted").kind, ErrorKind::Server);
    assert_eq!(steps.last(), Some(&UploadStep::Sent(MIB as u64)));
    assert_eq!(uploads.hosts.count(ENTER), 0);

    let (steps, error) = uploads.upload("a.mp3", size);
    assert_eq!(error, None);
    assert_eq!(steps[1], UploadStep::Sent(MIB as u64));
    assert_eq!(uploads.hosts.last(PIECES).body.len(), 100);
    let seen = uploads.hosts.seen();
    let begun = seen
        .iter()
        .filter(|seen| seen.target.contains("?offset=0&"));
    assert_eq!(begun.count(), 1, "the first piece is sent only once");
}

#[test]
fn a_large_file_goes_there_in_parts() {
    let failures = AtomicUsize::new(1);
    let uploads = Uploads::start(move |request| {
        let is_second = request.path == PARTS && number(request, "partNumber") == 2;
        if is_second && failures.swap(0, Relaxed) > 0 {
            return Say::Status(503);
        }
        storage(request, 3)
    });
    let size = 2 * MIB + 100;
    let (steps, error) = uploads.upload("a.flac", size);
    assert_eq!(error, None);
    assert!(steps.contains(&UploadStep::Sent(size as u64)));

    let seen = uploads.hosts.seen();
    let mut parts: Vec<&Seen> = seen
        .iter()
        .filter(|request| request.path == PARTS && number(request, "partNumber") > 0)
        .collect();
    // One part was sent twice.
    assert_eq!(parts.len(), 4);
    parts.sort_by_key(|part| number(part, "partNumber"));
    parts.dedup_by_key(|part| number(part, "partNumber"));
    let bytes: Vec<u8> = parts.iter().flat_map(|part| part.body.clone()).collect();
    assert!(bytes == sound(size), "the file arrived unchanged");
    for part in parts {
        assert!(part.header("authorization").starts_with("OSS id:"));
        assert_eq!(part.header("x-oss-security-token"), "S3CRET-token");
        assert!(part.cookie().is_empty());
    }
    let end = uploads.hosts.last(PARTS);
    assert!(end.target.ends_with("?uploadId=UP"));
    let list = String::from_utf8(end.body).expect("text");
    assert!(list.contains("<Part><PartNumber>3</PartNumber><ETag>\"tag3\"</ETag></Part>"));
}

#[test]
fn parts_the_storage_has_are_not_sent_again() {
    let calls = Arc::new(AtomicUsize::new(0));
    let failing = calls.clone();
    let others_arrived = Arc::new(AtomicBool::new(false));
    let arrived = others_arrived.clone();
    let uploads = Uploads::start(move |request| {
        // Refuses the last part, and later no longer has the upload.
        let is_third = request.path == PARTS && number(request, "partNumber") == 3;
        if is_third {
            match failing.fetch_add(1, Relaxed) {
                0 => {
                    eventually("the other parts arrive", || arrived.load(Relaxed));
                    return Say::Status(403);
                }
                1 => return Say::Status(404),
                _ => {}
            }
        }
        storage(request, 3)
    });
    let size = 2 * MIB + 100;
    let parts = || {
        let seen = uploads.hosts.seen();
        let parts = seen.iter().filter(|request| request.path == PARTS);
        parts.filter(|part| number(part, "partNumber") > 0).count()
    };
    let mut stream = uploads.begin("a.flac", size);
    let mut is_refused = false;
    while let Some(step) = block_on(stream.next()) {
        match step {
            Ok(UploadStep::Sent(sent)) if sent >= 2 * MIB as u64 => {
                others_arrived.store(true, Relaxed);
                tell();
            }
            Ok(_) => {}
            Err(_) => is_refused = true,
        }
    }
    assert!(is_refused);
    assert_eq!(parts(), 3);

    // Resumes with the third part, finds the upload gone, and sends all three
    // again.
    assert_eq!(uploads.upload("a.flac", size).1, None);
    assert_eq!(parts(), 3 + 1 + 3);
}

#[test]
fn dropping_the_steps_stops_the_upload() {
    let uploads = Uploads::start(|request| {
        if request.path == PIECES {
            return Say::Nothing;
        }
        storage(request, 1)
    });
    let mut stream = uploads.begin("a.mp3", 100);
    assert!(matches!(
        block_on(stream.next()),
        Some(Ok(UploadStep::Sent(0)))
    ));
    eventually("the piece is being sent", || {
        uploads.hosts.count(PIECES) == 1
    });
    drop(stream);
    eventually("the transfer ends", || uploads.hosts.hung_up() == 1);
    assert_eq!(uploads.hosts.count(ENTER), 0);
}

#[test]
fn pictures_and_lyrics_go_along() {
    let uploads = Uploads::start(|request| storage(request, 3));
    fs::write(uploads.dir.path().join("a.jpg"), "picture").expect("a file");
    fs::write(uploads.dir.path().join("a.lrc"), "lyrics").expect("a file");
    assert_eq!(uploads.upload("a.mp3", 100).1, None);
    let entry = uploads.asked(ENTER);
    let small = json!("88");
    assert_eq!((&entry["coverid"], &entry["lyricid"]), (&small, &small));
    let seen = uploads.hosts.seen();
    for file in ["picture", "lyrics"] {
        assert!(seen.iter().any(|request| request.body == file.as_bytes()));
    }
}

#[test]
fn what_cannot_be_uploaded_is_told_early() {
    let uploads = Uploads::start(|request| storage(request, 1));
    let kind = |name, size| uploads.upload(name, size).1.expect("refused").kind;
    assert_eq!(kind("a.ncm", 100), ErrorKind::Unsupported);
    assert_eq!(kind("a.mp3", 0), ErrorKind::Unsupported);
    assert_eq!(kind("a.mp3", 8 * MIB + 1), ErrorKind::TooLarge);
    let full = json!({"code": 200, "size": 1000, "maxSize": 1050, "data": []});
    uploads.bench.service.say(LIST, Say::json(full));
    assert_eq!(kind("a.mp3", 51), ErrorKind::Limit);
    assert!(uploads.hosts.seen().is_empty());
}

#[test]
fn a_file_is_not_published_before_the_service_can_use_it() {
    let uploads = Uploads::start(|request| storage(request, 1));
    let service = &uploads.bench.service;
    let asked = AtomicUsize::new(0);
    service.on(STATUS, move |_| {
        // Still being processed at first.
        let status = match asked.fetch_add(1, Relaxed) {
            0 => json!({"status": 1}),
            _ => json!({"status": -1, "errorMessage": "not music"}),
        };
        Say::json(json!({"code": 200, "statuses": {"44": status}}))
    });
    let error = uploads.upload("a.mp3", 100).1.expect("refused");
    assert_eq!(error.notice.as_deref(), Some("not music"));
    assert_eq!((service.count(STATUS), service.count(PUBLISH)), (2, 0));
}
