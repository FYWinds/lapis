//! All outgoing requests use the same proxy.

use std::{
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    thread,
    time::Duration,
};

use lapis_model::{Catalog, EpisodeId, ErrorKind, PlayReport, Reporting, SongId, Sound, Track};

use super::{Bench, PAUSE, audio, block_on, eventually, reports::started, server::Listener, tell};
use crate::{
    Connection, Proxy, ProxyProtocol, ProxyServer, client::Client, params::Params,
    transport::Request,
};

const USER: &str = "somebody";
const PASSWORD: &str = "p:@/ss";

/// A proxy for both protocols. It finds every host on this machine.
struct Relay {
    port: u16,
    /// The targets it was asked to connect to.
    seen: Arc<Mutex<Vec<String>>>,
    /// Number of connections it has left unanswered.
    hanging: Arc<AtomicUsize>,
}

impl Relay {
    fn start() -> Self {
        Self::after_silence(0)
    }

    /// Accepts the first `silent` connections and never answers them.
    fn after_silence(silent: usize) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = socket.local_addr().expect("an address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let hanging = Arc::new(AtomicUsize::new(0));
        let (log, taken) = (seen.clone(), hanging.clone());
        thread::spawn(move || {
            let mut connections = socket.incoming().flatten();
            let mut hanging = Vec::new();
            for stream in connections.by_ref().take(silent) {
                hanging.push(stream);
                taken.store(hanging.len(), Relaxed);
                tell();
            }
            for stream in connections {
                let log = log.clone();
                thread::spawn(move || relay(stream, &log));
            }
        });
        Self {
            port,
            seen,
            hanging,
        }
    }

    fn proxy(&self, protocol: ProxyProtocol, password: &str) -> Proxy {
        let server = ProxyServer::new(protocol, "127.0.0.1", self.port, Some(USER), Some(password));
        Proxy::Custom(server.expect("a proxy"))
    }

    /// Returns the targets requested since the last call.
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().expect("no panic"))
    }
}

/// Reads up to the empty line, or to the end if there is none.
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
        assert_eq!(methods, [1, 2], "only authentication with a password");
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
            let rest = target.strip_prefix("http://").expect("an absolute URL");
            let host = rest.split('/').next().expect("a host");
            // One request per connection, so that all of them are seen here.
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
        // By name, because the proxy looks up the host and not this machine.
        let host = relay.asked().remove(0);
        assert!(
            host.ends_with(&format!(".music.126.net:{file_port}")),
            "{host}"
        );

        let sent = reports();
        block_on(bench.api.report(started(1))).expect("saved");
        bench.round();
        assert_eq!(reports(), sent + 1);
        assert!(relay.asked().contains(&service));

        // Without the right login, requests fail and do not bypass the proxy.
        assert!(set("wrong").is_err());
        let wrong = relay.proxy(protocol, "wrong");
        bench.api.set_proxy(wrong).expect("set");
        let seen = bench.service.seen().len();
        songs().expect_err("refused by the proxy");
        assert_eq!(bench.service.seen().len(), seen);
        assert!(relay.asked().is_empty());
    }

    bench.api.set_proxy(Proxy::None).expect("set");
    songs().expect("songs");
    assert!(relay.asked().is_empty());
}

#[test]
fn a_report_gets_through_when_the_first_connections_hang() {
    // Connecting hangs after the first step, where TLS would start.
    let limit = Duration::from_secs(5);
    for protocol in [ProxyProtocol::Http, ProxyProtocol::Socks5] {
        let bench = Bench::tuned(|tuning| tuning.logs_connect = limit);
        block_on(bench.api.set_reporting(true)).expect("on");
        // Registers the device now, so that this does not use up the
        // connections that hang.
        block_on(bench.api.songs(vec![SongId(1)])).expect("songs");
        let relay = Relay::after_silence(3);
        let proxy = relay.proxy(protocol, PASSWORD);
        bench.api.set_proxy(proxy).expect("set");
        bench.report(PlayReport {
            track: Track::Episode(EpisodeId(1)),
            ..started(1)
        });
        bench.clock.pass(PAUSE);
        for connection in 1..=3 {
            let hangs = || relay.hanging.load(Relaxed) == connection;
            eventually("a connection hangs", hangs);
            bench.clock.pass(limit);
        }
        bench.round_ends();
        assert_eq!(bench.service.count("/api/clientlog/encrypt/upload"), 1);
        let status = bench.api.reports_status();
        assert_eq!((status.taken, status.failures), (1, 0));
    }
}

#[test]
fn encryption_that_does_not_start_is_no_connection() {
    let socket = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = socket.local_addr().expect("an address");
    let taken = Arc::new(AtomicUsize::new(0));
    let count = taken.clone();
    // Closes every connection before any data is exchanged.
    thread::spawn(move || {
        for stream in socket.incoming().flatten() {
            count.fetch_add(1, Relaxed);
            drop(stream);
        }
    });
    let bench = Bench::tuned(|tuning| tuning.base = format!("https://{address}"));
    // In this case, even a change can be retried.
    let request = Request::new("/api/thing", Params::default()).once();
    let answer = bench.api.run(async move |client: Arc<Client>| {
        let engine = client.start().await;
        client.send(&engine, &request).await.map(drop)
    });
    let error = block_on(answer).expect_err("no answer");
    assert_eq!(error.kind, ErrorKind::Offline);
    assert_eq!(taken.load(Relaxed), 3);
}
