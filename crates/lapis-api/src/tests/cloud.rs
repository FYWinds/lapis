//! The user's own files.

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
    Cloud, CloudFile, Container, Error, ErrorKind, FileTags, Label, Lyrics, Quality, SongId,
    Upload, UploadStep, Uploading,
};
use serde_json::{Value, json};

use super::{
    Bench, LOG, SECRET, block_on, eventually,
    server::{Listener, Say, Seen, Service},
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
fn files_are_read_with_what_they_say_about_themselves() {
    let bench = Bench::signed_in();
    let files = block_on(bench.api.cloud_files(None)).expect("files");
    let expected = json!({"offset": "0", "limit": "200"});
    assert_eq!(bench.service.last(LIST).business(), expected);
    assert_eq!(
        (files.space.used, files.space.capacity),
        (1000, 100_000_000)
    );
    assert_eq!(files.page.total, Some(5));

    let [first, second, third] = &files.page.items[..] else {
        panic!("{} files", files.page.items.len());
    };
    assert!(first.matched && first.song.in_cloud);
    assert_eq!((&*first.song.title, first.bitrate), ("Song", 900_000));
    assert_eq!(&*first.song.artists[0].name, "Artist");
    assert!(!second.matched);
    assert_eq!(
        (&*second.song.title, &*second.song.album.name),
        ("b.mp3", "mine")
    );
    assert_eq!(&*second.song.artists[0].name, "me");
    assert_eq!((third.song.id, &*third.song.title), (SongId(5), "alone"));

    let last = block_on(bench.api.cloud_files(files.page.next)).expect("files");
    assert_eq!(bench.service.last(LIST).params["offset"], "4");
    assert_eq!(last.page.next, None);

    let error = block_on(Bench::new().api.cloud_files(None)).expect_err("nobody");
    assert_eq!(error.kind, ErrorKind::SignedOut);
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
    assert_eq!(
        bench.service.last(path).business(),
        json!({"songIds": "[1,2]"})
    );

    bench.service.say(path, Say::json(json!({"code": 200})));
    assert_eq!(delete(vec![1]), Ok(Vec::new()));

    // Some went, some did not: that is an answer. Nothing went: that is none.
    bench.service.usual(path);
    bench.service.on(path, |request| {
        let is_first = request.params["songIds"]
            .as_str()
            .is_some_and(|ids| ids.starts_with("[0,"));
        Say::json(json!({"code": if is_first { 200 } else { 512 }}))
    });
    assert_eq!(delete((0..1001).collect()), Ok(vec![SongId(1000)]));
    assert_eq!(
        delete(vec![1]).expect_err("refused").kind,
        ErrorKind::Refused
    );
}

#[test]
fn lyrics_of_files_are_plain_text() {
    let bench = Bench::signed_in();
    let path = "/api/cloud/lyric/get";
    let ask = |lyric: Value| {
        let reply = json!({"code": 200, "lrc": lyric, "krc": ""});
        bench.service.say(path, Say::json(reply));
        block_on(bench.api.cloud_lyrics(SongId(4))).expect("an answer")
    };
    let Lyrics::Written(sheet) = ask(json!("[00:01.00]one\n[00:02.00]two")) else {
        panic!("not lyrics");
    };
    assert_eq!((sheet.lines.len(), &*sheet.lines[1].text), (2, "two"));
    let expected = json!({"songId": "4", "userId": "7", "lv": "-1", "kv": "-1"});
    assert_eq!(bench.service.last(path).business(), expected);
    assert_eq!(ask(json!("")), Lyrics::Missing);
}

#[test]
fn a_file_has_an_address() {
    let bench = Bench::signed_in();
    let files = block_on(bench.api.cloud_files(None)).expect("files");
    let file: &CloudFile = &files.page.items[0];
    let path = "/api/cloud/dowonload";
    let reply = json!({"code": 200, "name": "a.FLAC", "size": 11, "url": "http://m7.example/a"});
    bench.service.say(path, Say::json(reply));
    let detail = "/api/v3/song/detail";
    let song = json!({"id": 1, "alia": ["a"], "mv": 3, "fee": 1, "al": {"id": 3, "pic": 9}});
    let songs = json!({"code": 200, "songs": [song]});
    bench.service.say(detail, Say::json(songs));
    let found = block_on(bench.api.cloud_download(file)).expect("an address");
    let (media, label) = (found.media, found.label);
    assert_eq!((label.artwork, label.video, label.fee), (9, 3, 1));
    assert!(label.aliases.len() == 1 && !label.sealed && found.episode.is_none());
    assert_eq!(bench.service.last(path).business(), json!({"songId": "1"}));
    assert_eq!((&*media.url, media.size), ("https://m7.example/a", 11));
    assert_eq!(media.container, Some(Container::Flac));
    assert_eq!((media.quality, media.bitrate), (Quality::Lossless, 900_000));

    // The file can be had all the same, and has a name in the list.
    bench.service.say(detail, Say::json(json!({"code": 500})));
    let reply = json!({"code": 200, "name": "", "size": 11, "url": "http://m7.example/a"});
    bench.service.say(path, Say::json(reply));
    let found = block_on(bench.api.cloud_download(file)).expect("an address");
    assert_eq!(found.label, Label::default());
    assert_eq!(found.media.container, Some(Container::Flac));

    // The catalogue has never heard of this one.
    let asked = bench.service.count(detail);
    let found = block_on(bench.api.cloud_download(&files.page.items[1])).expect("an address");
    assert_eq!(found.label, Label::default());
    assert_eq!(bench.service.count(detail), asked);

    bench
        .service
        .say(path, Say::json(json!({"code": 200, "url": null})));
    let error = block_on(bench.api.cloud_download(file)).expect_err("none");
    assert_eq!(error.kind, ErrorKind::Denied);
}

/// Everything the hosts for uploads usually answer.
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
        other => panic!("nobody should ask {other}"),
    };
    Say::Bytes(reply.to_string().into_bytes())
}

/// Zero when it is not in the address.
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
                    assert!(block_on(stream.next()).is_none(), "an error is the end");
                    return (steps, Some(error));
                }
            }
        }
        (steps, None)
    }

    /// The parameters of the latest request in the usual encryption.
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

    let version = uploads.bench.service.last("/api/pc/version").business();
    let native = r#"{"version":"","bitArchitecture":64}"#;
    assert_eq!(version["native"], native);

    let check = uploads.asked(CHECK);
    assert_eq!(check["header"]["os"], "pc");
    assert_eq!(check["header"]["requestId"].as_str().map(str::len), Some(8));
    let md5 = "b3f06da4651d215aab53a33384cc94d1";
    assert_eq!(check["md5"], md5);
    assert_eq!(
        (&check["length"], &check["bitrate"], &check["ext"]),
        (&json!(size), &json!(320), &json!(".mp3"))
    );
    assert_eq!(
        (&check["songId"], &check["checkToken"]),
        (&json!("0"), &json!(""))
    );

    let leave = uploads.hosts.last(LEAVE);
    let expected = format!(
        "bizKey=9af6516d&bucket=jd-musicrep-privatecloud-audio-public&channel=3&\
         filename=a%20b%26c.mp3&md5={md5}&type=audio&"
    );
    assert_eq!(leave.body, expected.into_bytes());
    assert!(leave.cookie().contains("MUSIC_U="));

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
    assert!(bytes == sound(size), "the file arrived changed");
    for piece in pieces {
        assert_eq!(piece.header("x-nos-token"), "S3CRET-token");
        assert!(
            piece.cookie().is_empty(),
            "the storage is no place for them"
        );
    }

    let entry = uploads.asked(ENTER);
    assert_eq!(entry["objectKey"], "bucket/dir/key");
    assert_eq!(
        (&entry["resourceId"], &entry["songid"]),
        (&json!("77"), &json!("33"))
    );
    assert_eq!(entry["filename"], "a b&c.MP3");
    assert_eq!(
        (&entry["song"], &entry["artist"]),
        (&json!("Title"), &json!("Artist"))
    );
    assert!(entry.get("album").is_none() && entry.get("coverid").is_none());
    let service = &uploads.bench.service;
    assert_eq!(service.last(STATUS).business(), json!({"songIds": "[44]"}));
    assert_eq!(service.last(PUBLISH).business(), json!({"songid": "44"}));

    let log = LOG.lock().expect("the log");
    assert!(!log.contains("S3CRET") && !log.contains(SECRET) && !log.contains("a b&c"));
}

#[test]
fn a_file_the_service_has_is_not_sent() {
    let uploads = Uploads::start(|request| match request.path.as_str() {
        CHECK => Say::Bytes(br#"{"code":200,"songId":"33","needUpload":false}"#.to_vec()),
        ENTER => Say::Bytes(
            br#"{"code":200,"exists":true,"privateCloud":{"simpleSong":{"id":44}}}"#.to_vec(),
        ),
        _ => storage(request, 1),
    });
    let (steps, error) = uploads.upload("a.mp3", 100);
    assert_eq!(error, None);
    assert!(matches!(
        &steps[..],
        [
            UploadStep::Sent(0),
            UploadStep::Processing,
            UploadStep::Done(_)
        ]
    ));
    let entry = uploads.asked(ENTER);
    assert!(entry.get("resourceId").is_none() && entry.get("objectKey").is_none());
    assert_eq!(uploads.hosts.seen().len(), 2);
    assert_eq!(uploads.bench.service.count(STATUS), 0);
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
    assert_eq!(error.expect("broken off").kind, ErrorKind::Server);
    assert_eq!(steps.last(), Some(&UploadStep::Sent(MIB as u64)));
    assert_eq!(uploads.hosts.count(ENTER), 0);

    let (steps, error) = uploads.upload("a.mp3", size);
    assert_eq!(error, None);
    assert_eq!(steps[1], UploadStep::Sent(MIB as u64));
    let last = uploads.hosts.last(PIECES);
    assert_eq!(last.body.len(), 100);
    // First try, broken one, the question, and the rest.
    assert_eq!(uploads.hosts.count(PIECES), 4);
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
    // One came twice.
    assert_eq!(parts.len(), 4);
    parts.sort_by_key(|part| number(part, "partNumber"));
    parts.dedup_by_key(|part| number(part, "partNumber"));
    let bytes: Vec<u8> = parts.iter().flat_map(|part| part.body.clone()).collect();
    assert!(bytes == sound(size), "the file arrived changed");
    for part in parts {
        assert!(part.header("authorization").starts_with("OSS id:"));
        assert_eq!(part.header("x-oss-security-token"), "S3CRET-token");
        assert!(part.cookie().is_empty());
    }
    let end = uploads.hosts.last(PARTS);
    assert!(end.target.ends_with("?uploadId=UP"));
    let list = String::from_utf8(end.body).expect("text");
    assert!(list.contains("<Part><PartNumber>3</PartNumber><ETag>\"tag3\"</ETag></Part>"));

    // A small one is not worth taking apart.
    let before = uploads.hosts.count(PARTS);
    assert_eq!(uploads.upload("b.flac", 100).1, None);
    assert_eq!(uploads.hosts.count(PARTS), before + 1);
    assert!(uploads.hosts.last(PARTS).target.ends_with("/dir/key"));
}

#[test]
fn parts_the_storage_has_are_not_sent_again() {
    let calls = Arc::new(AtomicUsize::new(0));
    let failing = calls.clone();
    let others_arrived = Arc::new(AtomicBool::new(false));
    let arrived = others_arrived.clone();
    let uploads = Uploads::start(move |request| {
        // Refuses the last part, and later has forgotten the whole upload.
        let is_third = request.path == PARTS && number(request, "partNumber") == 3;
        if is_third {
            match failing.fetch_add(1, Relaxed) {
                0 => {
                    eventually("the others arrive", || arrived.load(Relaxed));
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
            }
            Ok(_) => {}
            Err(_) => is_refused = true,
        }
    }
    assert!(is_refused);
    assert_eq!(parts(), 3);

    // Goes on with the third, hears that all is lost, and sends three again.
    assert_eq!(uploads.upload("a.flac", size).1, None);
    assert_eq!(parts(), 3 + 1 + 3);
}

#[cfg(feature = "probe")]
#[test]
fn an_alarm_from_a_host_for_uploads_ends_everything() {
    let uploads = Uploads::start(|request| match request.path.as_str() {
        CHECK => Say::Bytes(br#"{"code":405}"#.to_vec()),
        _ => storage(request, 1),
    });
    let api = &uploads.bench.api;
    api.careful(Duration::from_millis(1));
    let (_, error) = uploads.upload("a.mp3", 10);
    assert!(error.is_some());
    let alarm = api.pace().alarm.expect("an alarm");
    assert!(alarm.contains("405"), "{alarm}");
    let sent = uploads.bench.service.seen().len();
    block_on(api.cloud_files(None)).expect_err("nothing goes out");
    assert_eq!(uploads.bench.service.seen().len(), sent);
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
    eventually("the piece is on its way", || {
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
    assert_eq!(
        (&entry["coverid"], &entry["lyricid"]),
        (&json!("88"), &json!("88"))
    );
    assert_eq!(entry["lyrictype"], "lrc");
    let seen = uploads.hosts.seen();
    let picture = seen.iter().find(|request| request.body == b"picture");
    let picture = picture.expect("the picture");
    assert_eq!(picture.header("content-type"), "image/jpeg");
    assert_eq!(uploads.asked(SMALL_LEAVE)["type"], "txt");
}

#[test]
fn what_cannot_be_uploaded_is_told_early() {
    let uploads = Uploads::start(|request| storage(request, 1));
    let kind = |name, size| {
        let (steps, error) = uploads.upload(name, size);
        assert!(steps.is_empty());
        error.expect("refused").kind
    };
    assert_eq!(kind("a.ncm", 100), ErrorKind::Unsupported);
    assert_eq!(kind("a.mp3", 0), ErrorKind::Unsupported);
    assert_eq!(kind("a.mp3", 8 * MIB + 1), ErrorKind::TooLarge);
    let full = json!({"code": 200, "size": 1000, "maxSize": 1050, "data": []});
    uploads.bench.service.say(LIST, Say::json(full));
    assert_eq!(kind("a.mp3", 51), ErrorKind::Limit);
    assert!(uploads.hosts.seen().is_empty());

    let mut gone = uploads.bench.api.upload(Upload {
        path: uploads.dir.path().join("gone.mp3"),
        tags: FileTags {
            title: "".into(),
            artist: "".into(),
            album: "".into(),
            duration: Duration::ZERO,
        },
        bitrate: 0,
    });
    let error = block_on(gone.next()).expect("an answer").expect_err("gone");
    assert_eq!(error.kind, ErrorKind::Storage);
    assert!(!error.detail.contains("gone"));
}

#[test]
fn the_service_says_why_it_does_not_want_a_file() {
    let uploads = Uploads::start(|request| match request.path.as_str() {
        ENTER => {
            Say::Bytes(br#"{"code":409,"msg":"m","privateCloud":{"msg":"the reason"}}"#.to_vec())
        }
        _ => storage(request, 1),
    });
    let error = uploads.upload("a.mp3", 100).1.expect("refused");
    assert_eq!(error.kind, ErrorKind::Refused);
    assert_eq!(error.notice.as_deref(), Some("the reason"));

    let uploads = Uploads::start(|request| storage(request, 1));
    let status = |status, message| {
        let status = json!({"status": status, "waitTime": 0, "errorMessage": message});
        let reply = json!({"code": 200, "statuses": {"44": status}});
        uploads.bench.service.say(STATUS, Say::json(reply));
    };
    status(-1, "not music");
    let error = uploads.upload("a.mp3", 100).1.expect("refused");
    assert_eq!(error.notice.as_deref(), Some("not music"));
    assert_eq!(uploads.bench.service.count(PUBLISH), 0);

    uploads.bench.service.usual(STATUS);
    let full = json!({"code": 506, "currSize": 5});
    uploads.bench.service.say(PUBLISH, Say::json(full));
    let error = uploads.upload("a.mp3", 100).1.expect("refused");
    assert_eq!(error.kind, ErrorKind::Limit);
}

#[test]
fn the_service_may_take_its_time() {
    let uploads = Uploads::start(|request| storage(request, 1));
    let asked = AtomicUsize::new(0);
    uploads.bench.service.on(STATUS, move |_| {
        let status = if asked.fetch_add(1, Relaxed) == 0 {
            1
        } else {
            9
        };
        Say::json(json!({"code": 200, "statuses": {"44": {"status": status}}}))
    });
    assert_eq!(uploads.upload("a.mp3", 100).1, None);
    assert_eq!(uploads.bench.service.count(STATUS), 2);
}
