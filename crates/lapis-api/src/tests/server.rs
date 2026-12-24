//! A mock service: a minimal HTTP server with fixed answers.

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
};

use percent_encoding::percent_decode_str;
use serde_json::{Map, Value};

use super::{
    accounts, catalog, cloud, discovery, library, playback, reports, signing, social, tell,
};
use crate::crypto::server::{open_body, seal_answer};

/// What to do with a request.
#[derive(Clone)]
pub enum Say {
    /// Leave it unanswered until the client disconnects.
    Nothing,
    /// Close the connection.
    Goodbye,
    Status(u16),
    Bytes(Vec<u8>),
    Full {
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    },
    /// Send part of a file in pieces, then close the connection, whether or not
    /// that was all of `length`.
    Part {
        range: String,
        length: usize,
        pieces: Vec<Vec<u8>>,
    },
}

impl Say {
    /// Answers in the same form as the service.
    pub fn json(value: Value) -> Self {
        Self::json_with(Vec::new(), value)
    }

    /// For JSON that [`Value`] cannot represent.
    pub fn text(text: &str) -> Self {
        Self::Bytes(seal_answer(text, true))
    }

    pub fn json_with(headers: Vec<(&'static str, String)>, value: Value) -> Self {
        Self::Full {
            headers,
            body: seal_answer(&value.to_string(), true),
        }
    }
}

#[derive(Clone, Default)]
pub struct Seen {
    /// As in the request line.
    pub target: String,
    /// With lowercase names.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The logical path. The fields after it are only set for requests to the
    /// service.
    pub path: String,
    pub params: Value,
    pub session: Option<String>,
}

impl Seen {
    pub fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(known, _)| known == name)
            .map_or("", |(_, value)| value)
    }

    pub fn cookie(&self) -> &str {
        self.header("cookie")
    }

    /// The parameters without those that every request has.
    pub fn business(&self) -> Value {
        let mut params = self.params.clone();
        if let Some(params) = params.as_object_mut() {
            params.remove("e_r");
            params.remove("header");
        }
        params
    }

    fn understand(&mut self) {
        let address = self.target.split('?').next().unwrap_or_default();
        let body = str::from_utf8(&self.body).unwrap_or_default();
        if address.starts_with("/eapi/") {
            (self.path, self.params) = open_body(body);
            assert_eq!(address.replacen("/eapi/", "/api/", 1), self.path);
        } else if address.starts_with("/xeapi/") {
            self.path = address.replacen("/xeapi/", "/api/", 1);
            let (session, query) = body.split_once('|').expect("a sealed body");
            self.session = Some(session.to_owned());
            let text = |part: &str| {
                Value::String(percent_decode_str(part).decode_utf8_lossy().into_owned())
            };
            let params: Map<String, Value> = query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .map(|(name, value)| (name.to_owned(), text(value)))
                .collect();
            self.params = Value::Object(params);
        } else {
            self.path = address.to_owned();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Handler = dyn Fn(&Seen) -> Say + Send + Sync;

pub struct Listener {
    pub base: String,
    seen: Arc<Mutex<Vec<Seen>>>,
    hung_up: Arc<Mutex<usize>>,
}

impl Listener {
    pub fn start(handler: impl Fn(&Seen) -> Say + Send + Sync + 'static) -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").expect("a port");
        let base = format!("http://{}", socket.local_addr().expect("an address"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let hung_up = Arc::new(Mutex::new(0));
        let handler: Arc<Handler> = Arc::new(handler);
        let (log, hangs) = (seen.clone(), hung_up.clone());
        thread::spawn(move || {
            for stream in socket.incoming().flatten() {
                let (handler, log, hangs) = (handler.clone(), log.clone(), hangs.clone());
                thread::spawn(move || {
                    let _ = converse(stream, &*handler, &log, &hangs);
                });
            }
        });
        Self {
            base,
            seen,
            hung_up,
        }
    }

    pub fn seen(&self) -> Vec<Seen> {
        lock(&self.seen).clone()
    }

    pub fn count(&self, path: &str) -> usize {
        lock(&self.seen)
            .iter()
            .filter(|request| request.path == path)
            .count()
    }

    /// The latest request to an endpoint.
    pub fn last(&self, path: &str) -> Seen {
        lock(&self.seen)
            .iter()
            .rfind(|request| request.path == path)
            .unwrap_or_else(|| panic!("no request to {path}"))
            .clone()
    }

    /// The number of unanswered requests that were canceled.
    pub fn hung_up(&self) -> usize {
        *lock(&self.hung_up)
    }
}

fn converse(
    stream: TcpStream,
    handler: &Handler,
    log: &Mutex<Vec<Seen>>,
    hangs: &Mutex<usize>,
) -> std::io::Result<()> {
    let mut out = stream.try_clone()?;
    let mut input = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut request = Seen {
            target: line.split(' ').nth(1).unwrap_or_default().to_owned(),
            ..Seen::default()
        };
        loop {
            line.clear();
            input.read_line(&mut line)?;
            let Some((name, value)) = line.trim_end().split_once(": ") else {
                break;
            };
            let name = name.to_ascii_lowercase();
            request.headers.push((name, value.to_owned()));
        }
        let mut body = vec![0; request.header("content-length").parse().unwrap_or(0)];
        input.read_exact(&mut body)?;
        request.body = body;
        request.understand();
        lock(log).push(request.clone());
        tell();

        let (status, headers, body) = match handler(&request) {
            Say::Nothing => {
                let _ = input.read(&mut [0]);
                *lock(hangs) += 1;
                tell();
                return Ok(());
            }
            Say::Goodbye => return Ok(()),
            Say::Status(status) => (status, Vec::new(), Vec::new()),
            Say::Bytes(body) => (200, Vec::new(), body),
            Say::Full { headers, body } => (200, headers, body),
            Say::Part {
                range,
                length,
                pieces,
            } => {
                let head = format!(
                    "HTTP/1.1 206 x\r\ncontent-length: {length}\r\ncontent-range: {range}\r\n\r\n"
                );
                out.write_all(head.as_bytes())?;
                for piece in pieces {
                    if let Err(error) = out.write_all(&piece) {
                        *lock(hangs) += 1;
                        tell();
                        return Err(error);
                    }
                }
                return Ok(());
            }
        };
        let mut head = format!("HTTP/1.1 {status} x\r\ncontent-length: {}\r\n", body.len());
        for (name, value) in headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        out.write_all(head.as_bytes())?;
        out.write_all(&body)?;
    }
}

#[derive(Default)]
struct Script {
    usual: HashMap<String, Arc<Handler>>,
    says: HashMap<String, Say>,
    /// Sent instead of an answer to any signed request.
    turned_down: Option<(i64, Vec<u8>)>,
    /// Requests to this path wait for the lock.
    held: Option<(String, Arc<Mutex<()>>)>,
}

/// Releases the answers when dropped.
pub struct Held {
    _gate: std::sync::mpsc::Sender<()>,
}

/// The mock music service.
pub struct Service {
    listener: Listener,
    script: Arc<Mutex<Script>>,
}

impl Deref for Service {
    type Target = Listener;

    fn deref(&self) -> &Listener {
        &self.listener
    }
}

impl Service {
    /// Starts the service with the usual answers of every domain.
    pub fn start() -> Self {
        let script = Arc::new(Mutex::new(Script::default()));
        let shared = script.clone();
        let listener = Listener::start(move |request| {
            let held = lock(&shared).held.clone();
            if let Some((path, gate)) = held
                && path == request.path
            {
                drop(lock(&gate));
            }
            answer(&shared, request)
        });
        let service = Self { listener, script };
        for serve in [
            accounts::serve,
            catalog::serve,
            cloud::serve,
            discovery::serve,
            library::serve,
            playback::serve,
            reports::serve,
            signing::serve,
            social::serve,
        ] {
            serve(&service);
        }
        service
    }

    /// Sets the usual answer of an endpoint. A path that ends in a slash
    /// matches everything below it that has no answer of its own.
    pub fn on(&self, path: &str, handler: impl Fn(&Seen) -> Say + Send + Sync + 'static) {
        lock(&self.script)
            .usual
            .insert(path.to_owned(), Arc::new(handler));
    }

    /// Replaces the answer of an endpoint until [`usual`](Self::usual) is
    /// called.
    pub fn say(&self, path: &str, say: Say) {
        lock(&self.script).says.insert(path.to_owned(), say);
    }

    pub fn usual(&self, path: &str) {
        lock(&self.script).says.remove(path);
    }

    /// Holds back the answers of an endpoint until the result is dropped.
    pub fn hold(&self, path: &str) -> Held {
        let gate = Arc::new(Mutex::new(()));
        let (ready, wait) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let theirs = gate.clone();
        thread::spawn(move || {
            let _closed = lock(&theirs);
            let _ = ready.send(());
            // Returns when the sender is dropped.
            let _: Result<(), _> = released.recv();
        });
        wait.recv().expect("the gate is closed");
        lock(&self.script).held = Some((path.to_owned(), gate));
        Held { _gate: release }
    }

    /// Rejects signed requests. The service normally sends an empty `body`
    /// then.
    pub fn turn_down_signatures(&self, status: i64, body: Vec<u8>) {
        lock(&self.script).turned_down = Some((status, body));
    }
}

fn answer(script: &Mutex<Script>, request: &Seen) -> Say {
    let signed = request.target.starts_with("/xeapi/");
    let handler = {
        let script = lock(script);
        if signed && let Some((status, body)) = &script.turned_down {
            return Say::Full {
                headers: vec![("x-ud-sts", status.to_string())],
                body: body.clone(),
            };
        }
        if let Some(say) = script.says.get(&request.path) {
            return say.clone();
        }
        let above = request.path.rfind('/').map_or(0, |at| at + 1);
        script
            .usual
            .get(&request.path)
            .or_else(|| script.usual.get(&request.path[..above]))
            .cloned()
    };
    // Called without the lock, because a handler may take a while or panic.
    let Some(handler) = handler else {
        eprintln!("the mock service has no answer for {}", request.path);
        return Say::Status(501);
    };
    let mut say = handler(request);
    if signed && let Say::Full { headers, .. } = &mut say {
        headers.push(("x-ud-sts", "200".to_owned()));
        if request.session.as_deref() == Some("none") {
            headers.push(("x-encr-sskey", "key".to_owned()));
            headers.push(("x-encr-ssid", "session-1".to_owned()));
        }
    }
    say
}
