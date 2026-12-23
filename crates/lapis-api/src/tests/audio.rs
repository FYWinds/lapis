//! Fetching files from pretend hosts.

use std::{
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use futures_util::StreamExt;
use lapis_model::{
    AudioRequest, AudioStream, Container, ErrorKind, Media, Purpose, Quality, SongId, Sound, Track,
};

use super::{
    LOG, PATIENCE, block_on, config, eventually,
    server::{Listener, Say, Seen},
    tuning,
};
use crate::Api;

const SIZE: u64 = 1000;

pub fn file(range: Range<u64>) -> Vec<u8> {
    range.map(|at| (at % 251) as u8).collect()
}

pub fn media(size: u64) -> Media {
    Media {
        track: Track::Song(SongId(1)),
        url: "http://m7.music.126.net/20260101/S3CRET-PATH/x.m4a?vuutv=S3CRET".into(),
        quality: Quality::ExHigh,
        container: Some(Container::M4a),
        size,
        bitrate: 256_000,
        gain: None,
        peak: None,
        md5: None,
        valid_for: Duration::from_secs(1200),
        duration: None,
        trial: None,
    }
}

pub fn request(size: u64, range: Range<u64>) -> AudioRequest {
    AudioRequest {
        media: media(size),
        range,
        duration: Duration::from_millis(61_500),
        purpose: Purpose::Play,
    }
}

/// A well-behaved answer with `range` of a file of `size` bytes.
pub fn part(range: Range<u64>, size: u64) -> Say {
    Say::Part {
        range: format!("bytes {}-{}/{size}", range.start, range.end - 1),
        length: (range.end - range.start) as usize,
        pieces: vec![file(range)],
        pause: Duration::ZERO,
    }
}

struct Hosts {
    api: Api,
    listener: Arc<Listener>,
    _dir: tempfile::TempDir,
}

impl Hosts {
    fn start(handler: impl Fn(&Seen) -> Say + Send + Sync + 'static) -> Self {
        Self::with_silence(PATIENCE, handler)
    }

    /// Given up after so much silence.
    fn with_silence(
        silence: Duration,
        handler: impl Fn(&Seen) -> Say + Send + Sync + 'static,
    ) -> Self {
        let listener = Arc::new(Listener::start(handler));
        let port = listener.base.rsplit(':').next().expect("a port");
        let mut tuning = tuning("http://127.0.0.1:1");
        tuning.files = Some(port.parse().expect("a number"));
        tuning.silence = silence;
        let dir = tempfile::tempdir().expect("a directory");
        Self {
            api: Api::with_tuning(config(dir.path()), tuning).expect("an API"),
            listener,
            _dir: dir,
        }
    }

    /// The names of the hosts asked, in order.
    fn asked(&self) -> Vec<String> {
        self.listener
            .seen()
            .iter()
            .map(|request| {
                let host = request.header("host");
                host.split('.').next().unwrap_or_default().to_owned()
            })
            .collect()
    }
}

/// Everything up to the end or the first error.
pub fn read(stream: &mut AudioStream) -> (Vec<u8>, Option<ErrorKind>) {
    let mut bytes = Vec::new();
    while let Some(piece) = block_on(stream.next()) {
        match piece {
            Ok(piece) => bytes.extend_from_slice(&piece),
            Err(error) => {
                assert!(block_on(stream.next()).is_none(), "an error is the end");
                return (bytes, Some(error.kind));
            }
        }
    }
    (bytes, None)
}

#[test]
fn a_part_comes_as_asked_for() {
    let hosts = Hosts::start(|_| part(100..300, SIZE));
    let mut stream = block_on(hosts.api.audio(request(SIZE, 100..300))).expect("a stream");
    assert_eq!(read(&mut stream), (file(100..300), None));

    let seen = hosts.listener.seen();
    let [request] = &seen[..] else {
        panic!("{} requests", seen.len());
    };
    // Nothing that tells who is listening.
    let names: Vec<&str> = request.headers.iter().map(|(name, _)| &**name).collect();
    let order = "range user-agent accept x-song-info x-cdn-trace-tag host";
    assert_eq!(names.join(" "), order);
    assert_eq!(request.header("range"), "bytes=100-299");

    let log = LOG.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    assert!(log.contains("m7.music.126.net: HTTP 206"));
    assert!(!log.contains("S3CRET"));
}

#[test]
fn another_host_takes_over_until_the_first_byte() {
    let hosts = Hosts::start(|request| match request.header("host") {
        host if host.starts_with("m7.") => Say::Status(502),
        // Promises the bytes and brings none.
        host if host.starts_with("m8.") => Say::Part {
            range: "bytes 0-9/1000".to_owned(),
            length: 10,
            pieces: Vec::new(),
            pause: Duration::ZERO,
        },
        _ => part(0..10, SIZE),
    });
    let mut stream = block_on(hosts.api.audio(request(SIZE, 0..10))).expect("a stream");
    assert_eq!(read(&mut stream), (file(0..10), None));
    assert_eq!(hosts.asked(), ["m7", "m8", "m9"]);
}

#[test]
fn some_answers_are_final() {
    for (say, kind) in [
        (Say::Status(403), ErrorKind::Expired),
        (Say::Bytes(file(0..10)), ErrorKind::Protocol),
        (part(1..10, SIZE), ErrorKind::Protocol),
    ] {
        let hosts = Hosts::start(move |_| say.clone());
        let answer = block_on(hosts.api.audio(request(SIZE, 0..10)));
        assert_eq!(answer.err().expect("no stream").kind, kind);
        assert_eq!(hosts.asked(), ["m7"]);
    }
}

#[test]
fn less_and_more_than_promised_are_errors() {
    let send = |length, pieces: Range<u64>| Say::Part {
        range: "bytes 0-99/1000".to_owned(),
        length,
        pieces: vec![file(pieces)],
        pause: Duration::ZERO,
    };
    for (say, good, kind) in [
        // The connection breaks. Going on is up to the player.
        (send(100, 0..40), Some(40), ErrorKind::Offline),
        // All of what the host wanted to send, which is not all.
        (part(0..40, SIZE), Some(40), ErrorKind::Offline),
        (send(150, 0..150), None, ErrorKind::Protocol),
    ] {
        let hosts = Hosts::start(move |_| say.clone());
        let mut stream = block_on(hosts.api.audio(request(SIZE, 0..100))).expect("a stream");
        let (bytes, error) = read(&mut stream);
        assert_eq!(error, Some(kind));
        assert!(bytes.len() <= 100 && good.is_none_or(|good| bytes == file(0..good)));
        assert_eq!(hosts.asked(), ["m7"]);
    }
}

const BIG: u64 = 16 << 20;
/// Longer than a busy machine keeps still.
const SILENCE: Duration = Duration::from_millis(800);

#[test]
fn a_slow_reader_is_not_a_slow_network() {
    let hosts = Hosts::with_silence(SILENCE, |_| part(0..BIG, BIG));
    let mut stream = block_on(hosts.api.audio(request(BIG, 0..BIG))).expect("a stream");
    let mut bytes = 0;
    let mut paused = false;
    while let Some(piece) = block_on(stream.next()) {
        bytes += piece.expect("no error").len() as u64;
        // Longer than a network may take.
        if bytes > BIG / 5 && !paused {
            paused = true;
            std::thread::sleep(SILENCE + SILENCE / 2);
        }
    }
    assert_eq!((bytes, paused), (BIG, true));
}

#[test]
fn silence_is_given_up() {
    let hosts = Hosts::with_silence(SILENCE, |_| Say::Part {
        range: "bytes 0-9/1000".to_owned(),
        length: 10,
        pieces: vec![file(0..1)],
        pause: PATIENCE,
    });
    let mut stream = block_on(hosts.api.audio(request(SIZE, 0..10))).expect("a stream");
    let start = Instant::now();
    assert_eq!(read(&mut stream), (file(0..1), Some(ErrorKind::Offline)));
    assert!(start.elapsed() < PATIENCE / 2, "the host had to end it");
}

#[test]
fn a_dropped_stream_ends_the_transfer() {
    let hosts = Hosts::start(|_| Say::Part {
        range: format!("bytes 0-{}/{BIG}", BIG - 1),
        length: BIG as usize,
        pieces: file(0..BIG).chunks(1 << 16).map(<[u8]>::to_vec).collect(),
        pause: Duration::from_millis(1),
    });
    let mut stream = block_on(hosts.api.audio(request(BIG, 0..BIG))).expect("a stream");
    block_on(stream.next()).expect("a piece").expect("no error");
    drop(stream);
    eventually("the connection is closed", || hosts.listener.hung_up() == 1);
}
