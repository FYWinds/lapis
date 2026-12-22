//! Telling the service what was played.

use std::{
    io::Write,
    sync::{Arc, Mutex},
    thread::sleep,
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use lapis_model::{
    Accounts, Origin, PlayEnd, PlayEvent, PlayMode, PlayReport, PlaylistId, Quality, RankingSpan,
    Reporting, Scene, SongId, Sound, Track, Trial,
};
use serde_json::{Value, json};

use super::{
    Bench, STILL, block_on, eventually,
    server::{Say, Seen, Service},
};
use crate::{ReportsStatus, SignerConfig, playback::ncbl::server::open as open_file};

const PATH: &str = "/api/clientlog/encrypt/upload";
/// Several rounds.
const A_WHILE: Duration = Duration::from_millis(300);

/// A file as the service sees it.
struct Upload {
    name: String,
    cookies: Value,
    first: u32,
    /// Without the time: what happened, and the rest.
    reports: Vec<(String, Value)>,
}

fn uploads(request: &Seen) -> Vec<Upload> {
    let content = request.header("content-type");
    let boundary = content
        .strip_prefix("multipart/form-data;boundary=")
        .expect("a boundary");
    let find = |from: usize, what: &[u8]| {
        let rest = &request.body[from..];
        let at = rest.windows(what.len()).position(|part| part == what);
        from + at.expect("another part")
    };
    let line = format!("--{boundary}");
    let mut uploads = Vec::new();
    let mut at = 0;
    loop {
        assert!(request.body[at..].starts_with(line.as_bytes()));
        at += line.len();
        if request.body[at..] == *b"--\r\n" {
            return uploads;
        }
        let end = find(at, b"\r\n\r\n");
        let head = str::from_utf8(&request.body[at + 2..end]).expect("text");
        let name = head
            .strip_prefix("Content-Disposition: form-data;name=\"file\";filename=\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .expect("the name of a file");
        let next = find(end, format!("\r\n{line}").as_bytes());
        let file = open_file(&request.body[end + 4..next]);
        let reports = file.records.iter().map(|record| {
            let parts: Vec<&str> = record.split('\u{1}').collect();
            let [time, what, json] = parts[..] else {
                panic!("not three parts");
            };
            assert_eq!(time.len(), 10);
            (what.to_owned(), serde_json::from_str(json).expect("JSON"))
        });
        uploads.push(Upload {
            name: name.to_owned(),
            cookies: serde_json::from_str(&file.cookies).expect("JSON"),
            first: file.first,
            reports: reports.collect(),
        });
        at = next + 2;
    }
}

fn answer(taken: &[String]) -> Say {
    let answer = json!({"code": 200, "data": {
        "successfiles": taken, "xinfo": null, "rate": 20, "maxUploadCount": 5,
    }, "message": ""});
    let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
    packed
        .write_all(answer.to_string().as_bytes())
        .expect("written");
    Say::Bytes(packed.finish().expect("packed"))
}

pub fn serve(service: &Service) {
    service.on(PATH, |request| {
        let names: Vec<_> = uploads(request).into_iter().map(|file| file.name).collect();
        answer(&names)
    });
}

pub fn started(song: u64) -> PlayReport {
    PlayReport {
        event: PlayEvent::Started,
        track: Track::Song(SongId(song)),
        origin: Origin::Playlist(PlaylistId(12)),
        scene: Scene::Elsewhere,
        whole_list: false,
        mode: PlayMode::LoopAll,
        alg: None,
        quality: Quality::ExHigh,
        duration: Duration::from_millis(61_900),
        trial: None,
        from_file: false,
        focused: true,
        mini: false,
    }
}

fn ended(song: u64, why: PlayEnd) -> PlayReport {
    let listened = Duration::from_millis(12_600);
    PlayReport {
        event: PlayEvent::Ended { why, listened },
        ..started(song)
    }
}

impl Bench {
    pub fn reporting() -> Self {
        let bench = Self::signed_in();
        block_on(bench.api.set_reporting(true)).expect("on");
        bench
    }

    fn report(&self, report: PlayReport) {
        block_on(self.api.report(report)).expect("written down");
    }

    fn uploaded(&self) -> Vec<Upload> {
        let seen = self.service.seen();
        let requests = seen.iter().filter(|request| request.path == PATH);
        requests.flat_map(uploads).collect()
    }

    /// How many attempts there were once they have ended.
    fn settled(&self) -> usize {
        loop {
            let count = self.service.count(PATH);
            sleep(A_WHILE);
            if self.service.count(PATH) == count {
                return count;
            }
        }
    }

    fn wait_for_uploads(&self, count: usize) -> Vec<Upload> {
        eventually("the upload", || self.service.count(PATH) >= count);
        // Nothing more than that.
        sleep(A_WHILE);
        assert_eq!(self.service.count(PATH), count);
        self.uploaded()
    }
}

#[test]
fn a_start_and_an_end_look_like_those_of_the_reference() {
    let bench = Bench::reporting();
    // Its fee becomes known on the way.
    let song = json!({"code": 200, "songs": [{"id": 1}], "privileges": [{"id": 1, "fee": 8}]});
    bench.service.say("/api/v3/song/detail", Say::json(song));
    bench.report(started(1));
    bench.report(ended(1, PlayEnd::Skipped));

    // They may go out in one file or in two.
    let count = |files: &[Upload]| files.iter().map(|file| file.reports.len()).sum::<usize>();
    eventually("both of them", || count(&bench.uploaded()) == 2);
    let files = bench.uploaded();
    let file = files.last().expect("a file");
    assert_eq!(files[0].first, 0);
    let reports: Vec<_> = files.iter().flat_map(|file| &file.reports).collect();
    let [(first, start), (second, end)] = reports[..] else {
        panic!("two reports");
    };
    assert_eq!((&**first, &**second), ("_plv", "_pld"));
    let common = json!({
        "mode": "circulation", "download": 0, "alg": "", "status": "front", "id": "1",
        "bitrate": 320, "type": "song", "is_listentogether": 0, "source": "playlist",
        "is_heart": 0, "resource_ratio": "", "resource_time": 61, "musiceffect_id": "",
        "app_mode": 2, "bitrate_level": "exhigh", "vipType": "100", "fee": 8, "file": 4,
        "rightSource": 0, "sourceId": "12", "sourcetype": "track", "channel": "netease",
        "curStartChannel": "",
    });
    assert_eq!(*start, common);
    let mut expected = common;
    for (name, value) in [
        ("app_mode", json!(1)),
        ("time", json!(13)),
        ("realtime", json!(13)),
        ("lyriceffect", json!("default")),
        ("displayMode", json!("classic")),
        ("disableSystemSleep", json!(0)),
        ("end", json!("ui")),
    ] {
        expected[name] = value;
    }
    assert_eq!(*end, expected);

    let request = bench.service.last(PATH);
    assert_eq!(request.target, format!("{PATH}?multiupload=true"));
    let names: Vec<_> = request.headers.iter().map(|(name, _)| &**name).collect();
    let order = "host connection content-length content-type cookie user-agent referer \
        accept-encoding accept-language";
    assert_eq!(names.join(" "), order);
    assert_eq!(request.header("referer"), "https://music.163.com/di");
    let mut cookies = String::new();
    let sent = file.cookies.as_object().expect("an object");
    for (name, value) in sent {
        cookies += &format!("{name}={};", value.as_str().expect("text"));
    }
    assert_eq!(request.cookie(), cookies, "sorted, and the same in both");
    for name in [
        "MUSIC_U",
        "WNMCID",
        "appver",
        "clientSign",
        "deviceId",
        "osver",
    ] {
        assert!(sent.contains_key(name), "{name}");
    }
}

#[test]
fn nothing_is_told_while_it_is_off() {
    let bench = Bench::signed_in();
    let sent = bench.service.seen().len();
    bench.report(started(1));
    block_on(bench.api.count_playlist_play(PlaylistId(12))).expect("nothing");
    sleep(A_WHILE);
    assert_eq!(bench.service.seen().len(), sent);

    // What waits is thrown away, and the numbers go on.
    bench.service.say(PATH, Say::Goodbye);
    block_on(bench.api.set_reporting(true)).expect("on");
    bench.report(started(1));
    eventually("an attempt", || bench.service.count(PATH) > 0);
    block_on(bench.api.set_reporting(false)).expect("off");
    let count = bench.settled();
    bench.service.usual(PATH);
    block_on(bench.api.set_reporting(true)).expect("on again");
    bench.report(started(2));
    let files = bench.wait_for_uploads(count + 1);
    let last = files.last().expect("a file");
    assert_eq!((last.first, last.reports.len()), (1, 1));
    assert_eq!(last.reports[0].1["id"], "2");

    let path = "/api/playlist/update/playcount";
    bench.service.say(path, Say::json(json!({"code": 200})));
    block_on(bench.api.count_playlist_play(PlaylistId(12))).expect("counted");
    assert_eq!(
        bench.service.last(path).business(),
        json!({"id": "12", "checkToken": ""})
    );
}

#[test]
fn a_file_is_sent_until_it_is_taken() {
    let bench = Bench::reporting();
    let names = Arc::new(Mutex::new(Vec::new()));
    let seen = names.clone();
    bench.service.on(PATH, move |request| {
        let files = uploads(request);
        let mut names = seen.lock().expect("no panic");
        names.extend(files.iter().map(|file| (file.name.clone(), file.first)));
        match names.len() {
            1 => Say::Goodbye,
            // Understood, and not taken.
            2 => answer(&[]),
            _ => answer(&files.into_iter().map(|file| file.name).collect::<Vec<_>>()),
        }
    });
    bench.report(started(1));
    bench.wait_for_uploads(3);
    let names = names.lock().expect("no panic");
    assert!(names[0] == names[1] && names[1] == names[2]);
    let status = ReportsStatus {
        waiting: 0,
        taken: 1,
        refused: 1,
        failures: 1,
    };
    assert_eq!(bench.api.reports_status(), status);
}

#[test]
fn what_was_not_sent_waits_for_the_next_run() {
    let mut bench = Bench::reporting();
    bench.service.say(PATH, Say::Goodbye);
    bench.report(started(1));
    let status = || bench.api.reports_status();
    eventually("a failed attempt", || status().failures > 0);
    assert_eq!((status().waiting, status().taken), (1, 0));
    bench.reopen(SignerConfig::default(), STILL);
    let raw = std::fs::read(bench.dir.path().join("reports.dat")).expect("the file");
    assert!(!raw.windows(4).any(|part| part == b"_plv"));

    let count = bench.settled();
    bench.service.usual(PATH);
    block_on(bench.api.set_reporting(true)).expect("on");
    let files = bench.wait_for_uploads(count + 1);
    let last = files.last().expect("a file");
    assert_eq!((last.first, last.reports.len()), (0, 1));
}

#[test]
fn reports_go_out_as_those_of_who_listened() {
    let bench = Bench::reporting();
    bench.service.say(PATH, Say::Goodbye);
    bench.report(started(1));
    block_on(bench.api.sign_out()).expect("signed out");
    let count = bench.settled();
    bench.service.usual(PATH);
    bench.report(started(2));

    let files = bench.wait_for_uploads(count + 1);
    let last = files.last().expect("a file");
    assert_eq!(last.reports.len(), 1);
    let report = &last.reports[0].1;
    assert_eq!(
        (&report["id"], &report["vipType"]),
        (&json!("2"), &json!("-1"))
    );
    assert!(last.cookies.get("MUSIC_U").is_none() && last.cookies.get("MUSIC_A").is_some());

    bench.sign_in();
    bench.report(started(3));
    eventually("the others", || {
        let files = bench.uploaded();
        let songs = files[count + 1..].iter().flat_map(|file| &file.reports);
        let mut songs: Vec<_> = songs.map(|(_, report)| report["id"].clone()).collect();
        songs.sort_by_key(Value::to_string);
        songs == [json!("1"), json!("3")]
    });
}

#[test]
fn every_place_has_its_name() {
    let bench = Bench::reporting();
    // By now it is known which list the liked songs are in.
    block_on(lapis_model::Library::my_playlists(&bench.api)).expect("playlists");
    let from = |scene, origin| PlayReport {
        scene,
        origin,
        ..started(1)
    };
    let liked = Origin::Playlist(PlaylistId(10));
    let rows = [
        (
            from(Scene::Liked, liked),
            ["circulation", "likeMusic", "10", "track"],
        ),
        (
            PlayReport {
                whole_list: true,
                mode: PlayMode::Shuffle,
                ..from(Scene::Elsewhere, liked)
            },
            ["random", "likeMusic", "10", "list"],
        ),
        (
            PlayReport {
                mode: PlayMode::Heartbeat,
                ..from(Scene::Heartbeat, liked)
            },
            ["ai", "likeMusic", "10", "list"],
        ),
        (
            PlayReport {
                mode: PlayMode::Heartbeat,
                alg: Some("x".into()),
                ..from(Scene::Heartbeat, liked)
            },
            ["ai", "aiMode", "10", "track"],
        ),
        (
            from(Scene::Roam, Origin::Other),
            ["playFm", "userfm", "1", "track"],
        ),
        (
            from(Scene::Elsewhere, Origin::Search),
            ["circulation", "search", "", "track"],
        ),
        (
            from(Scene::Elsewhere, Origin::Recent),
            ["circulation", "", "", "track"],
        ),
        (
            from(
                Scene::Elsewhere,
                Origin::Ranking(lapis_model::UserId(7), RankingSpan::Week),
            ),
            ["circulation", "", "", "track"],
        ),
        (
            from(Scene::Daily, Origin::Daily),
            ["circulation", "dailySongRecommend", "", "track"],
        ),
        (
            from(Scene::Elsewhere, Origin::Album(lapis_model::AlbumId(6))),
            ["circulation", "album", "6", "track"],
        ),
    ];
    for (report, _) in &rows {
        bench.report(report.clone());
    }
    eventually("all of them", || {
        let files = bench.uploaded();
        files.iter().map(|file| file.reports.len()).sum::<usize>() == rows.len()
    });
    let files = bench.uploaded();
    let reports = files.iter().flat_map(|file| &file.reports);
    for ((_, report), (_, expected)) in reports.zip(&rows) {
        let read = ["mode", "source", "sourceId", "sourcetype"].map(|name| &report[name]);
        assert_eq!(read, *expected);
    }
}

#[test]
fn an_excerpt_is_told_from_the_whole_song() {
    let bench = Bench::reporting();
    let second = Duration::from_secs;
    bench.report(PlayReport {
        trial: Some(Trial {
            start: second(30),
            end: second(60),
        }),
        from_file: true,
        focused: false,
        mini: true,
        ..started(1)
    });
    let files = bench.wait_for_uploads(1);
    let report = &files[0].reports[0].1;
    for (name, value) in [
        ("is_audition", json!(1)),
        ("audition_start", json!(30)),
        ("audition_end", json!(60)),
        ("download", json!(1)),
        ("file", json!(1)),
        ("status", json!("back")),
        ("app_mode", json!(1)),
    ] {
        assert_eq!(report[name], value, "{name}");
    }
}

#[test]
fn a_service_that_wants_no_reports_is_left_alone() {
    let mut bench = Bench::reporting();
    let failure = Say::Bytes(br#"{"code":400,"data":null}"#.to_vec());
    for (say, rounds) in [
        (Say::Status(500), 3),
        // From then on one attempt a run.
        (failure, 1),
        (answer(&[]), 1),
    ] {
        bench.service.say(PATH, say);
        let count = bench.service.count(PATH);
        bench.report(started(1));
        eventually("the attempts", || {
            bench.service.count(PATH) >= count + rounds
        });
        sleep(A_WHILE);
        assert_eq!(bench.service.count(PATH), count + rounds);
        // Written down for later all the same.
        bench.report(started(2));
        bench.reopen(SignerConfig::default(), STILL);
        block_on(bench.api.set_reporting(true)).expect("on");
    }

    bench.service.usual(PATH);
    eventually("everything", || {
        let files = bench.uploaded();
        let taken = files.last().is_some_and(|file| file.reports.len() == 1);
        taken && bench.service.count(PATH) > 5
    });
    // It is welcome again: the next refusal is only the first one.
    let count = bench.settled();
    bench.service.say(PATH, Say::Status(500));
    bench.report(started(3));
    eventually("three attempts", || bench.service.count(PATH) == count + 3);
}

#[test]
fn what_was_chosen_counts_where_the_file_is_the_lossless_one() {
    let bench = Bench::reporting();
    let path = "/api/song/enhance/player/url/v1";
    let song = json!({"id": 1, "code": 200, "url": "http://m/a.flac", "br": 900_000, "size": 9,
        "type": "flac", "level": "lossless", "md5": "0", "time": 1000});
    bench
        .service
        .say(path, Say::json(json!({"code": 200, "data": [song]})));
    let flags = json!({"code": 200, "data": [{"id": 1, "flag": 1 << 17}]});
    bench
        .service
        .say("/api/song/enhance/privilege", Say::json(flags));
    let play = |quality| {
        let media = block_on(bench.api.media(super::sound(1, quality, Scene::Elsewhere)));
        assert_eq!(media.expect("an address").quality, Quality::Lossless);
        bench.report(PlayReport {
            quality: Quality::Lossless,
            ..started(1)
        });
    };
    play(Quality::JyEffect);
    play(Quality::Lossless);
    let reports = || -> Vec<_> {
        let files = bench.uploaded();
        let reports = files.into_iter().flat_map(|file| file.reports);
        reports.map(|(_, report)| report).collect()
    };
    eventually("both", || reports().len() == 2);
    let read = reports();
    let read = read
        .iter()
        .map(|report| (&report["bitrate"], &report["bitrate_level"]));
    let (effect, lossless) = (json!("jyeffect"), json!("lossless"));
    let (much, less) = (json!(3999), json!(999));
    assert!(read.eq([(&much, &effect), (&less, &lossless)]));
}
