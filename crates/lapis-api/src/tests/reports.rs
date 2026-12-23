//! Telling the service what was played.

use std::{
    io::Write,
    sync::{Arc, Mutex},
    thread::sleep,
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use lapis_model::{
    Accounts, Origin, PlayEvent, PlayMode, PlayReport, PlaylistId, Quality, Reporting, Scene,
    SongId, Sound, Track,
};
use serde_json::{Value, json};

use super::{
    Bench, PATIENCE, STILL, block_on, eventually,
    server::{Say, Seen, Service},
};
use crate::{ReportsStatus, SignerConfig, playback::ncbl::server::open as open_file};

const PATH: &str = "/api/clientlog/encrypt/upload";
/// Several rounds.
const A_WHILE: Duration = Duration::from_millis(150);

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
fn a_report_looks_like_those_of_the_original() {
    let bench = Bench::reporting();
    // Its fee becomes known on the way.
    let song = json!({"code": 200, "songs": [{"id": 1}], "privileges": [{"id": 1, "fee": 8}]});
    bench.service.say("/api/v3/song/detail", Say::json(song));
    bench.report(started(1));
    let files = bench.wait_for_uploads(1);
    let (what, report) = &files[0].reports[0];
    assert_eq!((&**what, &report["fee"]), ("_plv", &json!(8)));

    let request = bench.service.last(PATH);
    assert_eq!(request.target, format!("{PATH}?multiupload=true"));
    let names: Vec<_> = request.headers.iter().map(|(name, _)| &**name).collect();
    let order = "host connection content-length content-type cookie user-agent referer \
        accept-encoding accept-language";
    assert_eq!(names.join(" "), order);
    let mut cookies = String::new();
    let sent = files[0].cookies.as_object().expect("an object");
    for (name, value) in sent {
        cookies += &format!("{name}={};", value.as_str().expect("text"));
    }
    assert_eq!(request.cookie(), cookies, "sorted, and the same in both");
    assert!(sent.contains_key("MUSIC_U"));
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
    bench.wait_for_uploads(count + 1);
    let files = uploads(&bench.service.last(PATH));
    assert_eq!((files.len(), files[0].first), (1, 1));
    assert_eq!(files[0].reports[0].1["id"], "2");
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
    let mut bench = Bench::tuned(|tuning| tuning.report_pause = PATIENCE);
    bench.sign_in();
    block_on(bench.api.set_reporting(true)).expect("on");
    bench.report(started(1));
    assert_eq!(bench.api.reports_status().waiting, 1);
    let raw = std::fs::read(bench.dir.path().join("reports.dat")).expect("the file");
    assert!(!raw.windows(7).any(|part| part == b"Started"));

    bench.reopen(SignerConfig::default(), STILL);
    block_on(bench.api.set_reporting(true)).expect("on");
    let files = bench.wait_for_uploads(1);
    assert_eq!((files[0].first, files[0].reports.len()), (0, 1));
}

#[test]
fn reports_go_out_as_those_of_who_listened() {
    let bench = Bench::tuned(|tuning| tuning.report_pause = A_WHILE / 2);
    bench.sign_in();
    block_on(bench.api.set_reporting(true)).expect("on");
    bench.service.say(PATH, Say::Goodbye);
    bench.report(started(1));
    eventually("an attempt", || bench.service.count(PATH) > 0);
    // One is in a file by now, the other is not.
    bench.report(started(2));
    block_on(bench.api.sign_out()).expect("signed out");
    let count = bench.settled();
    bench.service.usual(PATH);
    bench.report(started(3));

    bench.wait_for_uploads(count + 1);
    let files = uploads(&bench.service.last(PATH));
    assert_eq!((files.len(), files[0].reports.len()), (1, 1));
    let report = &files[0].reports[0].1;
    assert_eq!(
        (&report["id"], &report["vipType"]),
        (&json!("3"), &json!("-1"))
    );
    assert!(files[0].cookies.get("MUSIC_U").is_none());

    let sent = bench.uploaded().len();
    bench.sign_in();
    eventually("what was heard before", || {
        let files = bench.uploaded();
        let songs = files[sent..].iter().flat_map(|file| &file.reports);
        let songs: Vec<_> = songs.map(|(_, report)| &report["id"]).collect();
        songs == ["1", "2"]
    });
}

#[test]
fn a_service_that_wants_no_reports_is_left_alone() {
    let mut bench = Bench::reporting();
    let count = |bench: &Bench, least| {
        eventually("the attempts", || bench.service.count(PATH) >= least);
        bench.settled()
    };
    bench.service.say(PATH, Say::Status(500));
    bench.report(started(1));
    assert_eq!(count(&bench, 3), 3);
    // Written down for later all the same.
    bench.report(started(2));

    // From then on one attempt a run.
    let again = |bench: &mut Bench| {
        bench.reopen(SignerConfig::default(), STILL);
        block_on(bench.api.set_reporting(true)).expect("on");
    };
    again(&mut bench);
    assert_eq!(count(&bench, 4), 4);

    bench.service.usual(PATH);
    again(&mut bench);
    eventually("everything", || bench.api.reports_status().taken == 2);
}

#[test]
fn what_was_chosen_counts_where_the_file_is_the_lossless_one() {
    let bench = Bench::reporting();
    let item = json!({"code": 200, "url": "http://m/a.flac", "level": "lossless", "md5": "0"});
    let media = json!({"code": 200, "data": [item]});
    let path = "/api/song/enhance/player/url/v1";
    bench.service.say(path, Say::json(media));
    // The usual song with a quality the service's own client makes itself.
    let wanted = super::sound(6, Quality::JyEffect, Scene::Elsewhere);
    let media = block_on(bench.api.media(wanted)).expect("an address");
    assert_eq!(media.quality, Quality::Lossless);
    bench.report(PlayReport {
        quality: Quality::Lossless,
        ..started(6)
    });
    let files = bench.wait_for_uploads(1);
    assert_eq!(files[0].reports[0].1["bitrate_level"], "jyeffect");
}
