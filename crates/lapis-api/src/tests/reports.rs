//! Reporting playback to the service.

use std::{
    io::Write,
    sync::{Arc, Mutex},
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use lapis_model::{
    Accounts, Origin, PlayEvent, PlayMode, PlayReport, PlaylistId, Quality, Reporting, Scene,
    SongId, Sound, Track,
};
use serde_json::{Value, json};

use super::{
    Bench, PAUSE, STILL, block_on, eventually, poll_until,
    server::{Say, Seen, Service},
};
use crate::{ReportsStatus, SignerConfig, playback::ncbl::server::open as open_file};

const PATH: &str = "/api/clientlog/encrypt/upload";

/// A file as the service sees it.
struct Upload {
    name: String,
    cookies: Value,
    first: u32,
    /// Without the time: the event and the other fields.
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
        picked: None,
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

    pub fn report(&self, report: PlayReport) {
        block_on(self.api.report(report)).expect("saved");
    }

    fn uploaded(&self) -> Vec<Upload> {
        let seen = self.service.seen();
        let requests = seen.iter().filter(|request| request.path == PATH);
        requests.flat_map(uploads).collect()
    }

    /// Runs one round of sending.
    pub fn round(&self) {
        self.clock.pass(PAUSE);
        self.round_ends();
    }

    pub fn round_ends(&self) {
        let is_waiting = || self.clock.is_asleep(PAUSE);
        eventually("the next pause", is_waiting);
    }

    /// Turns reporting off, which discards the unsent reports.
    fn stop_reporting(&self) {
        block_on(self.api.set_reporting(false)).expect("off");
        eventually("sending stops", || !self.clock.is_asleep(PAUSE));
    }

    fn attempts(&self) -> usize {
        self.service.count(PATH)
    }
}

#[test]
fn a_report_looks_like_those_of_the_original() {
    let bench = Bench::reporting();
    // Its fee is loaded before the report is sent.
    let song = json!({"code": 200, "songs": [{"id": 1}], "privileges": [{"id": 1, "fee": 8}]});
    bench.service.say("/api/v3/song/detail", Say::json(song));
    bench.report(started(1));
    bench.round();
    let files = bench.uploaded();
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
    assert_eq!(request.cookie(), cookies, "sorted and the same in both");
    assert!(sent.contains_key("MUSIC_U"));
}

#[test]
fn nothing_is_told_while_it_is_off() {
    let bench = Bench::signed_in();
    let sent = bench.service.seen().len();
    bench.report(started(1));
    block_on(bench.api.count_playlist_play(PlaylistId(12))).expect("nothing");
    assert_eq!(bench.service.seen().len(), sent);

    // Unsent reports are discarded, but the numbers continue.
    bench.service.say(PATH, Say::Goodbye);
    block_on(bench.api.set_reporting(true)).expect("on");
    bench.report(started(2));
    bench.round();
    bench.stop_reporting();
    bench.service.usual(PATH);
    block_on(bench.api.set_reporting(true)).expect("on again");
    bench.report(started(3));
    bench.round();
    let files = bench.uploaded();
    let told = files
        .iter()
        .map(|file| (file.first, &file.reports[0].1["id"]));
    // The first report was not even saved.
    let told: Vec<_> = told.collect();
    assert_eq!(told, [(0, &json!("2")), (1, &json!("3"))]);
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
            // Answered, but not accepted.
            2 => answer(&[]),
            _ => answer(&files.into_iter().map(|file| file.name).collect::<Vec<_>>()),
        }
    });
    bench.report(started(1));
    // The last round has nothing left to send.
    for _ in 0..4 {
        bench.round();
    }
    assert_eq!(bench.attempts(), 3);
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
    bench.report(started(1));
    assert_eq!(bench.api.reports_status().waiting, 1);
    let raw = std::fs::read(bench.dir.path().join("reports.dat")).expect("the file");
    assert!(!raw.windows(7).any(|part| part == b"Started"));

    bench.reopen(SignerConfig::default(), STILL);
    block_on(bench.api.set_reporting(true)).expect("on");
    bench.round();
    let files = bench.uploaded();
    assert_eq!((files[0].first, files[0].reports.len()), (0, 1));
}

#[test]
fn reports_go_out_as_those_of_who_listened() {
    let bench = Bench::reporting();
    bench.service.say(PATH, Say::Goodbye);
    bench.report(started(1));
    bench.round();
    // The first report is already in a file, the second is not.
    bench.report(started(2));
    block_on(bench.api.sign_out()).expect("signed out");
    bench.service.usual(PATH);
    bench.report(started(3));
    let sent = bench.uploaded().len();
    bench.round();
    assert_eq!(bench.uploaded().len(), sent + 1);
    let files = uploads(&bench.service.last(PATH));
    assert_eq!((files.len(), files[0].reports.len()), (1, 1));
    let report = &files[0].reports[0].1;
    assert_eq!(
        (&report["id"], &report["vipType"]),
        (&json!("3"), &json!("-1"))
    );
    assert!(files[0].cookies.get("MUSIC_U").is_none());

    // The earlier reports are sent once their user is signed in again.
    bench.sign_in();
    bench.round();
    let files = bench.uploaded();
    let songs = files[sent + 1..].iter().flat_map(|file| &file.reports);
    let songs: Vec<_> = songs.map(|(_, report)| &report["id"]).collect();
    assert_eq!(songs, ["1", "2"]);
}

#[test]
fn a_service_that_wants_no_reports_is_left_alone() {
    let mut bench = Bench::signed_in();
    // Runs what should be the last round.
    let last_round = |bench: &Bench, with_sender: usize| {
        bench.clock.pass(PAUSE);
        // Nothing reports that the sender has ended, but it drops the client
        // then.
        let has_ended = || Arc::strong_count(&bench.api.client) < with_sender;
        let goes_on = || bench.clock.is_asleep(PAUSE);
        poll_until("the round ends", || has_ended() || goes_on());
        assert!(!goes_on());
    };
    let begin = |bench: &Bench| {
        block_on(bench.api.set_reporting(true)).expect("on");
        eventually("the sender waits", || bench.clock.is_asleep(PAUSE));
        Arc::strong_count(&bench.api.client)
    };
    let sender = begin(&bench);
    bench.service.say(PATH, Say::Status(500));
    bench.report(started(1));
    bench.round();
    bench.round();
    last_round(&bench, sender);
    assert_eq!(bench.attempts(), 3);
    // Still saved for later.
    bench.report(started(2));

    // From then on, there is one attempt per run.
    bench.reopen(SignerConfig::default(), STILL);
    let sender = begin(&bench);
    last_round(&bench, sender);
    assert_eq!(bench.attempts(), 4);

    bench.service.usual(PATH);
    bench.reopen(SignerConfig::default(), STILL);
    begin(&bench);
    bench.round();
    assert_eq!(bench.api.reports_status().taken, 2);
}

#[test]
fn what_was_chosen_counts_where_the_file_is_the_lossless_one() {
    let bench = Bench::reporting();
    let item = json!({"code": 200, "url": "http://m/a.flac", "level": "lossless", "md5": "0"});
    let media = json!({"code": 200, "data": [item]});
    let path = "/api/song/enhance/player/url/v1";
    bench.service.say(path, Say::json(media));
    // The usual song, with a quality that the official client creates itself.
    let wanted = super::sound(6, Quality::JyEffect, Scene::Elsewhere);
    let media = block_on(bench.api.media(wanted)).expect("a URL");
    assert_eq!(media.quality, Quality::Lossless);
    bench.report(PlayReport {
        quality: Quality::Lossless,
        ..started(6)
    });
    bench.round();
    let files = bench.uploaded();
    assert_eq!(files[0].reports[0].1["bitrate_level"], "jyeffect");
}
