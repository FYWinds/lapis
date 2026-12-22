//! Everything that leaves the machine takes the same way.

use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    path::Path,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use lapis_model::{Catalog, EpisodeId, ErrorKind, PlayReport, Reporting, SongId, Sound, Track};

use super::{
    Bench, audio, block_on, config, eventually,
    reports::started,
    server::{Listener, Service},
    tuning,
};
use crate::{Api, Connection, Proxy, ProxyProtocol, ProxyServer, client::Tuning};

const USER: &str = "somebody";
const PASSWORD: &str = "p:@/ss";

/// A proxy of both kinds. Whatever it is asked for, it finds on this machine.
struct Relay {
    port: u16,
    /// Where it was asked to go.
    seen: Arc<Mutex<Vec<String>>>,
}

impl Relay {
    fn start() -> Self {
        Self::after_silence(0)
    }

    /// Takes the first `silent` connections and says nothing on them.
    fn after_silence(silent: usize) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = socket.local_addr().expect("an address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        thread::spawn(move || {
            let mut connections = socket.incoming().flatten();
            let _silent: Vec<_> = connections.by_ref().take(silent).collect();
            for stream in connections {
                let log = log.clone();
                thread::spawn(move || relay(stream, &log));
            }
        });
        Self { port, seen }
    }

    fn proxy(&self, protocol: ProxyProtocol, password: &str) -> Proxy {
        let server = ProxyServer::new(protocol, "127.0.0.1", self.port, Some(USER), Some(password));
        Proxy::Custom(server.expect("a proxy"))
    }

    /// What it was asked for since the last time.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().expect("no panic"))
    }
}

/// Reads until the empty line, or what there is of it.
fn head(stream: &mut TcpStream, mut start: Vec<u8>) -> std::io::Result<String> {
    let mut byte = [0];
    while !start.ends_with(b"\r\n\r\n") && stream.read(&mut byte)? > 0 {
        start.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&start).into_owned())
}

fn relay(mut from: TcpStream, log: &Mutex<Vec<String>>) -> std::io::Result<()> {
    let mut first = [0];
    from.read_exact(&mut first)?;
    let (target, start) = if first == [5] {
        let mut methods = [0; 2];
        from.read_exact(&mut methods)?;
        assert_eq!(methods, [1, 2], "with a password, and nothing else");
        from.write_all(&[5, 2])?;
        let field = |from: &mut TcpStream| -> std::io::Result<String> {
            let mut length = [0];
            from.read_exact(&mut length)?;
            let mut text = vec![0; length[0].into()];
            from.read_exact(&mut text)?;
            Ok(String::from_utf8(text).expect("text"))
        };
        from.read_exact(&mut first)?;
        let login = (field(&mut from)?, field(&mut from)?);
        let is_right = login.0 == USER && login.1 == PASSWORD;
        from.write_all(&[1, u8::from(!is_right)])?;
        if !is_right {
            return Ok(());
        }
        let mut request = [0; 4];
        from.read_exact(&mut request)?;
        let host = match request[3] {
            1 => {
                let mut address = [0; 4];
                from.read_exact(&mut address)?;
                address.map(|part| part.to_string()).join(".")
            }
            3 => field(&mut from)?,
            other => panic!("an address of kind {other}"),
        };
        let mut port = [0; 2];
        from.read_exact(&mut port)?;
        from.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
        (
            format!("{host}:{}", u16::from_be_bytes(port)),
            String::new(),
        )
    } else {
        let head = head(&mut from, first.to_vec())?;
        // "somebody:p:@/ss"
        if !head.contains("Basic c29tZWJvZHk6cDpAL3Nz") {
            from.write_all(b"HTTP/1.1 407 x\r\ncontent-length: 0\r\n\r\n")?;
            return Ok(());
        }
        let mut words = head.split(' ');
        let (method, target) = (words.next(), words.next().expect("a target"));
        if method == Some("CONNECT") {
            from.write_all(b"HTTP/1.1 200 x\r\n\r\n")?;
            (target.to_owned(), String::new())
        } else {
            let rest = target.strip_prefix("http://").expect("a whole address");
            let host = rest.split('/').next().expect("a host");
            // One request, so that all are seen here.
            let start = head.replacen(&format!("http://{host}"), "", 1);
            (
                host.to_owned(),
                start.replacen("\r\n", "\r\nconnection: close\r\n", 1),
            )
        }
    };
    log.lock().expect("no panic").push(target.clone());
    let (_, port) = target.rsplit_once(':').expect("a port");
    let mut to = TcpStream::connect(format!("127.0.0.1:{port}"))?;
    to.write_all(start.as_bytes())?;
    let (mut back, mut answer) = (from.try_clone()?, to.try_clone()?);
    thread::spawn(move || {
        let _ = std::io::copy(&mut answer, &mut back);
        let _ = back.shutdown(Shutdown::Both);
    });
    std::io::copy(&mut from, &mut to)?;
    Ok(())
}

#[test]
fn everything_goes_through_the_proxy_that_is_set() {
    let files = Listener::start(|_| audio::part(0..100, 100));
    let bench = Bench::with_files(&files);
    bench.sign_in();
    block_on(bench.api.set_reporting(true)).expect("on");
    let relay = Relay::start();
    let address = |listener: &Listener| listener.base.replace("http://", "");
    let service = address(&bench.service);
    let file_port = files.base.rsplit(':').next().expect("a port");
    let songs = || block_on(bench.api.songs(vec![SongId(1)]));
    let reports = || bench.service.count("/api/clientlog/encrypt/upload");

    for protocol in [ProxyProtocol::Http, ProxyProtocol::Socks5] {
        let set = |password| {
            let proxy = relay.proxy(protocol, password);
            block_on(bench.api.try_proxy(proxy.clone()))
                .map(|()| bench.api.set_proxy(proxy).expect("set"))
        };
        assert_eq!(set(PASSWORD), Ok(()));
        relay.asked();

        songs().expect("songs");
        assert_eq!(relay.asked().join(" "), service, "{protocol:?}");
        let mut stream = block_on(bench.api.audio(audio::request(100, 0..100))).expect("a stream");
        assert_eq!(audio::read(&mut stream).0.len(), 100);
        // By its name: the proxy finds it, not this machine.
        let host = relay.asked().remove(0);
        assert!(
            host.ends_with(&format!(".music.126.net:{file_port}")),
            "{host}"
        );

        let sent = reports();
        block_on(bench.api.report(started(1))).expect("written down");
        eventually("the report", || reports() > sent);
        assert!(relay.asked().contains(&service));

        // Without the right login there is no way out, and none around it.
        assert!(set("wrong").is_err());
        let wrong = relay.proxy(protocol, "wrong");
        bench.api.set_proxy(wrong).expect("set");
        let seen = bench.service.seen().len();
        songs().expect_err("no way out");
        assert_eq!(bench.service.seen().len(), seen);
        assert!(relay.asked().is_empty());
    }

    bench.api.set_proxy(Proxy::None).expect("set");
    songs().expect("songs");
    assert!(relay.asked().is_empty());
    let nobody = ProxyServer::new(ProxyProtocol::Socks5, "127.0.0.1", 1, None, None);
    let nobody = Proxy::Custom(nobody.expect("a proxy"));
    let error = block_on(bench.api.try_proxy(nobody)).expect_err("nobody there");
    assert_eq!(error.kind, ErrorKind::Offline);
}

/// Enough for a connection on a busy machine.
const CONNECT: Duration = Duration::from_secs(1);

/// With little time for connections.
fn impatient(tuning: Tuning, dir: &Path) -> Api {
    let tuning = Tuning {
        connect_timeout: CONNECT,
        logs_connect: CONNECT,
        ..tuning
    };
    let api = Api::with_tuning(config(dir), tuning).expect("an API");
    block_on(api.set_reporting(true)).expect("on");
    api
}

#[test]
fn a_report_gets_through_when_the_first_connections_hang() {
    // It hangs behind the first step of connecting, where the encryption would.
    let gets_through = |protocol| {
        let dir = tempfile::tempdir().expect("a directory");
        let service = Service::start();
        let api = impatient(tuning(&service.base), dir.path());
        // The device registers now, so that this does not use up the
        // connections that hang.
        block_on(api.songs(vec![SongId(1)])).expect("songs");
        let relay = Relay::after_silence(3);
        api.set_proxy(relay.proxy(protocol, PASSWORD)).expect("set");
        block_on(api.report(PlayReport {
            track: Track::Episode(EpisodeId(1)),
            ..started(1)
        }))
        .expect("written down");
        eventually("the report", || api.reports_status().taken == 1);
        assert_eq!(service.count("/api/clientlog/encrypt/upload"), 1);
        assert_eq!(api.reports_status().failures, 0);
    };
    thread::scope(|both| {
        for protocol in [ProxyProtocol::Http, ProxyProtocol::Socks5] {
            both.spawn(move || gets_through(protocol));
        }
    });
}

/// Takes connections and never says a word.
struct Mute {
    base: String,
    taken: Arc<Mutex<Vec<TcpStream>>>,
}

impl Mute {
    fn start() -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").expect("a port");
        let base = format!("https://{}", socket.local_addr().expect("an address"));
        let taken = Arc::new(Mutex::new(Vec::new()));
        let held = taken.clone();
        thread::spawn(move || {
            for stream in socket.incoming().flatten() {
                held.lock().expect("no panic").push(stream);
            }
        });
        Self { base, taken }
    }

    fn assert_taken(&self, count: usize) {
        let taken = || self.taken.lock().expect("no panic").len();
        eventually("the connections", || taken() >= count);
        assert_eq!(taken(), count);
    }
}

#[test]
fn reports_try_encryption_that_never_starts_as_no_connection() {
    let mute = Mute::start();
    let dir = tempfile::tempdir().expect("a directory");
    let service = Service::start();
    let tuning = Tuning {
        logs: mute.base.clone(),
        // One round is enough.
        report_pause: 2 * CONNECT,
        ..tuning(&service.base)
    };
    let api = impatient(tuning, dir.path());
    block_on(api.report(started(1))).expect("written down");
    eventually("the end of the round", || {
        api.reports_status().failures == 1
    });
    mute.assert_taken(4);
}

#[test]
fn encryption_that_never_starts_is_no_connection() {
    // Also a change can be tried again then.
    let mute = Mute::start();
    let dir = tempfile::tempdir().expect("a directory");
    let api = impatient(tuning(&mute.base), dir.path());
    let error = block_on(api.songs(vec![SongId(1)])).expect_err("nobody answers");
    assert_eq!(error.kind, ErrorKind::Offline);
    mute.assert_taken(3);
}
