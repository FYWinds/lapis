//! A pretend service: just enough HTTP, and canned answers.

use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    ops::Deref,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use percent_encoding::percent_decode_str;
use serde_json::{Map, Value, json};

use super::SECRET;
use crate::crypto::server::{open_body, seal_answer};

/// What to do with a request.
#[derive(Clone)]
pub enum Say {
    /// Leave it hanging until the other side has enough.
    Nothing,
    /// Close the connection.
    Goodbye,
    Status(u16),
    Bytes(Vec<u8>),
    Full {
        headers: Vec<(&'static str, String)>,
        body: Vec<u8>,
    },
    /// Part of a file, piece by piece with a pause behind each; then the
    /// connection is closed, whether or not that was all of `length`.
    Part {
        range: String,
        length: usize,
        pieces: Vec<Vec<u8>>,
        pause: Duration,
    },
}

impl Say {
    /// The way the service answers.
    pub fn json(value: Value) -> Self {
        Self::Bytes(seal_answer(&value.to_string(), true))
    }
}

#[derive(Clone, Default)]
pub struct Seen {
    /// As on the request line.
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// The logical path; the rest only for requests to the service.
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

    /// The parameters without those every request has.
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
        if address.starts_with("/eapi/") {
            (self.path, self.params) = open_body(&self.body);
            assert_eq!(address.replacen("/eapi/", "/api/", 1), self.path);
        } else if address.starts_with("/xeapi/") {
            self.path = address.replacen("/xeapi/", "/api/", 1);
            let (session, query) = self.body.split_once('|').expect("a sealed body");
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

    /// How many unanswered requests were given up.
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
            request.headers.push((name.to_owned(), value.to_owned()));
        }
        let mut body = vec![0; request.header("content-length").parse().unwrap_or(0)];
        input.read_exact(&mut body)?;
        request.body = String::from_utf8(body).expect("text");
        request.understand();
        lock(log).push(request.clone());

        let (status, headers, body) = match handler(&request) {
            Say::Nothing => {
                let _ = input.read(&mut [0]);
                *lock(hangs) += 1;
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
                pause,
            } => {
                let head = format!(
                    "HTTP/1.1 206 x\r\ncontent-length: {length}\r\ncontent-range: {range}\r\n\r\n"
                );
                out.write_all(head.as_bytes())?;
                for piece in pieces {
                    if let Err(error) = out.write_all(&piece) {
                        *lock(hangs) += 1;
                        return Err(error);
                    }
                    thread::sleep(pause);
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
    login: VecDeque<i64>,
    says: HashMap<String, Say>,
    signature_status: Option<i64>,
    /// Requests to this path wait for the lock.
    held: Option<(String, Arc<Mutex<()>>)>,
}

/// Lets the answers go when dropped.
pub struct Held(#[allow(dead_code)] std::sync::mpsc::Sender<()>);

/// The pretend music service.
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
            answer(&mut lock(&shared), request)
        });
        Self { listener, script }
    }

    /// What the next questions about a login code get.
    pub fn login(&self, codes: impl IntoIterator<Item = i64>) {
        lock(&self.script).login = codes.into_iter().collect();
    }

    /// Replaces the usual answer of an endpoint.
    pub fn say(&self, path: &str, say: Say) {
        lock(&self.script).says.insert(path.to_owned(), say);
    }

    pub fn usual(&self, path: &str) {
        lock(&self.script).says.remove(path);
    }

    /// Keeps answers of an endpoint back until the result is dropped.
    pub fn hold(&self, path: &str) -> Held {
        let gate = Arc::new(Mutex::new(()));
        let (ready, wait) = std::sync::mpsc::channel();
        let (release, released) = std::sync::mpsc::channel();
        let theirs = gate.clone();
        thread::spawn(move || {
            let _closed = lock(&theirs);
            let _ = ready.send(());
            // Ends with the sender.
            let _: Result<(), _> = released.recv();
        });
        wait.recv().expect("the gate is closed");
        lock(&self.script).held = Some((path.to_owned(), gate));
        Held(release)
    }

    pub fn turn_down_signatures(&self, status: i64) {
        lock(&self.script).signature_status = Some(status);
    }
}

fn answer(script: &mut Script, request: &Seen) -> Say {
    let signed = request.target.starts_with("/xeapi/");
    if signed && let Some(status) = script.signature_status {
        return Say::Full {
            headers: vec![("x-ud-sts", status.to_string())],
            body: Vec::new(),
        };
    }
    if let Some(say) = script.says.get(&request.path) {
        return say.clone();
    }

    let cookie = |name: &str, value: &str, path: &str| {
        let line = format!("{name}={value}; Max-Age=15552000; Path={path}; Domain=.music.163.com");
        ("Set-Cookie", line)
    };
    let sign_in = |mark: &str| {
        let token = "/eapi/login/token/refresh";
        vec![
            cookie("MUSIC_U", &format!("{SECRET}-{mark}"), "/"),
            cookie("__csrf", SECRET, "/"),
            cookie("MUSIC_R_U", &format!("{SECRET}-{mark}"), token),
            ("Set-Cookie", "MUSIC_SNS=; Max-Age=0; Path=/".to_owned()),
        ]
    };
    let mut headers = Vec::new();
    let text = |name: &str| request.params[name].as_str().unwrap_or_default();

    let body = match request.path.as_str() {
        "/api/register/anonimous" => {
            headers = vec![cookie("MUSIC_A", SECRET, "/"), cookie("NMTID", SECRET, "/")];
            json!({"code": 200, "userId": 1, "createTime": 1})
        }
        "/api/login/qrcode/unikey" => {
            json!({"code": 200, "unikey": "00000000-0000-4000-8000-000000000000"})
        }
        "/api/login/qrcode/client/login" => {
            let code = script.login.pop_front().unwrap_or(800);
            if code == 803 {
                headers = sign_in("first");
            }
            json!({"code": code, "message": "m", "nickname": "Somebody", "avatarUrl": ""})
        }
        "/api/w/nuser/account/get" => json!({
            "code": 200,
            "account": {"id": 7, "vipType": 11},
            "profile": {"userId": 7, "nickname": "Somebody", "avatarUrl": "https://p/a.jpg", "vipType": 11},
        }),
        "/api/login/token/refresh" => {
            headers = sign_in("refreshed");
            json!({"code": 200, "bizCode": "200"})
        }
        "/api/key" => {
            json!({"code": 200, "data": {"code": 200, "sealed": "material"}, "message": ""})
        }
        "/api/user/playlist" => json!({"code": 200, "more": false, "playlist": [
            {"id": 12, "name": "Theirs", "userId": 8, "creator": {"userId": 8, "nickname": "o"},
             "subscribed": true, "trackCount": 2, "specialType": 5, "tracks": null},
            {"id": 10, "name": "Liked", "userId": 7, "creator": null, "subscribed": false,
             "trackCount": 3, "cloudTrackCount": 1, "specialType": 5, "privacy": 0},
            {"id": 11, "name": "Mine", "userId": 7, "subscribed": null, "privacy": 10},
        ]}),
        "/api/v6/playlist/detail" => json!({
            "code": 200,
            "playlist": {
                "id": 10, "name": "Liked", "userId": 7, "description": "", "tags": null,
                "createTime": 1, "updateTime": 2, "trackCount": 3, "cloudTrackCount": 1,
                "tracks": [
                    {"id": 1, "name": "First", "tns": ["Erstes"], "alia": ["1st"], "dt": 61000,
                     "ar": [{"id": 5, "name": "A"}],
                     "al": {"id": 6, "name": "B", "picUrl": "https://p/1.jpg"}},
                    {"id": 2, "name": "Second", "ar": [], "al": {"id": 0, "name": null}, "dt": 1},
                    {"id": 3, "name": {"unexpected": true}},
                ],
                "trackIds": [
                    {"id": 1, "at": 1000}, {"id": 2, "at": 900}, {"id": 3}, {"id": 4, "at": 700},
                ],
            },
            "privileges": [
                {"id": 2, "st": -200, "pl": 0},
                {"id": 1, "fee": 1, "payed": 1, "pl": 320000, "maxBrLevel": "hires",
                 "freeTrialPrivilege": null},
            ],
        }),
        "/api/playlist/v4/detail" => json!({"code": 200, "playlist": {
            "id": 12, "name": "Theirs", "userId": 8, "subscribed": null, "tracks": [],
            "trackIds": [{"id": 1, "at": 1}, {"id": 2, "at": 1}],
        }}),
        "/api/v3/song/detail" => songs(text("c")),
        "/api/song/enhance/privilege" => {
            let ids: Vec<String> = serde_json::from_str(text("ids")).expect("a list");
            let id: u64 = ids[0].parse().expect("a number");
            let flag = if id == 6 { 1 << 17 } else { 0 };
            json!({"code": 200, "data": [{"id": id, "flag": flag}]})
        }
        "/api/song/enhance/player/url/v1" => json!({"code": 200, "data": [{
            "id": 1, "code": 200, "url": "http://m7.music.126.net/x/abc.mp3?vuutv=1",
            "br": 320000, "size": 1234, "md5": "ABCDEF", "type": "mp3", "level": "exhigh",
            "gain": -9.5, "peak": 0.75, "expi": 1200, "freeTrialInfo": {"start": 30, "end": 60},
        }]}),
        other => panic!("nobody should ask for {other}"),
    };
    if signed {
        headers.push(("x-ud-sts", "200".to_owned()));
        if request.session.as_deref() == Some("none") {
            headers.push(("x-encr-sskey", "key".to_owned()));
            headers.push(("x-encr-ssid", "session-1".to_owned()));
        }
    }
    Say::Full {
        headers,
        body: seal_answer(&body.to_string(), true),
    }
}

/// Songs from 1000 on exist unless their number ends in two zeros; the fourth
/// is a file the catalogue does not know.
fn songs(wanted: &str) -> Value {
    let wanted: Vec<Value> = serde_json::from_str(wanted).expect("a list");
    let ids: Vec<u64> = wanted
        .iter()
        .map(|song| {
            song["id"]
                .as_str()
                .expect("text")
                .parse()
                .expect("a number")
        })
        .collect();
    let songs: Vec<Value> = ids
        .iter()
        .filter(|id| *id % 100 != 0)
        .map(|id| match id {
            4 => json!({"id": 4, "name": null, "ar": [{"id": 0, "name": null}], "al": null,
                        "pc": {"sn": "uploaded", "ar": "me", "fn": "uploaded.mp3"}}),
            _ => json!({"id": id, "name": id.to_string(), "ar": [], "dt": 1}),
        })
        .collect();
    let privileges: Vec<Value> = ids.iter().map(|id| json!({"id": id, "pl": 1})).collect();
    json!({"code": 200, "songs": songs, "privileges": privileges})
}
