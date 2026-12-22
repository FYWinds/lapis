//! For looking at answers nobody has described yet: asks an endpoint as it is,
//! and draws what comes back without what it says.
//!
//! Only compiled with the feature `probe`.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use lapis_model::{Answer, Error, ErrorKind, Result};
use reqwest::StatusCode;
use serde_json::{Map, Value};
use tokio::time::{Instant, sleep};

use crate::{Api, client::Client, crypto, params::Params, transport::Request};

impl Api {
    /// The whole answer, whatever its code. Fails for paths that
    /// [`is_read`] turns down, and when there is no answer to read.
    pub fn probe(&self, path: String, params: Vec<(String, String)>) -> Answer<Value> {
        self.run(async move |client: Arc<Client>| {
            if !is_read(&path) {
                return Err(Error::new(
                    ErrorKind::Refused,
                    "the path may change something",
                ));
            }
            let params = params
                .into_iter()
                .fold(Params::default(), |params, (name, value)| {
                    params.with(name, value)
                });
            let engine = client.prepare().await?;
            let request = Request::to(path.into(), "probe", params);
            client.send(engine, &request).await?.read()
        })
    }

    /// From here on requests go out one at a time, each at least `pause` after
    /// the answer to the one before. After an [`alarm`], or an answer with
    /// another status than 200, nothing is sent any more.
    pub fn careful(&self, pause: Duration) {
        *lock(&self.client.transport.care.pause) = Some(pause);
    }

    /// How it went since [`careful`](Self::careful).
    pub fn pace(&self) -> Pace {
        lock(&self.client.transport.care.pace).clone()
    }
}

#[derive(Clone, Default)]
pub struct Pace {
    pub requests: usize,
    /// Spent on nothing but keeping requests apart.
    pub waited: Duration,
    /// Why nothing is sent any more.
    pub alarm: Option<String>,
}

#[derive(Default)]
pub(crate) struct Care {
    pause: Mutex<Option<Duration>>,
    pace: Mutex<Pace>,
    /// Held during a request. When the one before ended.
    last: tokio::sync::Mutex<Option<Instant>>,
}

pub(crate) struct Turn<'a> {
    care: &'a Care,
    last: tokio::sync::MutexGuard<'a, Option<Instant>>,
}

impl Care {
    /// Waits until a request may go out. `None` when nobody asked for care.
    pub async fn turn(&self) -> Result<Option<Turn<'_>>> {
        let Some(pause) = *lock(&self.pause) else {
            return Ok(None);
        };
        let mut last = self.last.lock().await;
        if let Some(alarm) = &lock(&self.pace).alarm {
            let detail = format!("nothing is sent any more after {alarm}");
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        if let Some(last) = *last {
            let wait = pause.saturating_sub(last.elapsed());
            sleep(wait).await;
            lock(&self.pace).waited += wait;
        }
        lock(&self.pace).requests += 1;
        // Should nobody wait for the end of this one.
        *last = Some(Instant::now());
        Ok(Some(Turn { care: self, last }))
    }
}

impl Turn<'_> {
    /// `answer` is missing when the connection broke.
    pub fn look(mut self, label: &str, answer: Option<(StatusCode, &[u8])>) {
        *self.last = Some(Instant::now());
        let alarm = answer.and_then(|(status, body)| {
            if status != StatusCode::OK {
                return Some(format!("HTTP {}", status.as_u16()));
            }
            let text = crypto::open_answer(body.to_vec()).ok()?;
            let code = alarm(&serde_json::from_str(&text).ok()?)?;
            Some(format!("code {code}"))
        });
        if let Some(alarm) = alarm {
            lock(&self.care.pace).alarm = Some(format!("{label}: {alarm}"));
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Parts of paths that change something, sign somebody in or out, or use up a
/// quota. Requests in a batch hide their paths, so it counts, too.
const WRITES: [&str; 58] = [
    "add",
    "batch",
    "black",
    "buy",
    "captcha",
    "clear",
    "clientlog",
    "close",
    "collect",
    "consume",
    "create",
    "del",
    "download/url",
    "edit",
    "exchange",
    "feedback",
    "follow",
    "forward",
    "hug",
    "import",
    "join",
    "key/get",
    "kickoff",
    "like",
    "log/",
    "login",
    "logout",
    "manipulate",
    "modify",
    "move",
    "order",
    "pay/",
    "privacy",
    "publish",
    "punch",
    "receive",
    "refresh",
    "register",
    "relay",
    "remove",
    "rename",
    "reply",
    "report",
    "save",
    "scrobble",
    "send",
    "sent",
    "set/",
    "share",
    "sign",
    "skip",
    "sms",
    "sub",
    "trash",
    "update",
    "upload",
    "vote",
    "weblog",
];

/// Reads that contain one of them all the same. An entry that ends in a slash
/// stands for everything below it.
const READS: [&str; 10] = [
    "/api/album/sublist",
    "/api/common/resource/dislike/reason",
    "/api/dj/program/batch/detail",
    "/api/djradio/get/subed",
    "/api/music/dislike/get",
    "/api/social/my/recent/update/voice/list/v1",
    "/api/user/follow/users/mixed/get/v2",
    "/api/user/getfollows/",
    "/api/playlist/subscribers",
    "/api/artist/sublist",
];

/// Whether asking this path leaves everything as it is, as far as its name
/// tells.
pub fn is_read(path: &str) -> bool {
    let is_plain = path.starts_with("/api/")
        && !path.contains("//")
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"/-_".contains(&byte));
    let is_known = READS.iter().any(|read| {
        path == *read
            || path
                .strip_prefix(read)
                .is_some_and(|last| read.ends_with('/') && !last.is_empty() && !last.contains('/'))
    });
    let path = path.to_ascii_lowercase();
    // A slash behind the end, for the entries that have one.
    let path = path.trim_end_matches('/').to_owned() + "/";
    is_plain && (is_known || !WRITES.iter().any(|write| path.contains(write)))
}

/// The answers so far, by the name of what was asked.
pub type Answers = HashMap<String, Value>;

/// Puts values from earlier answers in: `${lists:/playlist/0/id}` is the number
/// of the first playlist in the answer called `lists`, found by JSON Pointer.
pub fn fill(text: &str, answers: &Answers) -> Result<String, String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, reference, after)) = next_reference(rest)? {
        out.push_str(before);
        let (name, pointer) = reference;
        let value = answers
            .get(name)
            .ok_or_else(|| format!("there is no answer called `{name}`"))?
            .pointer(pointer)
            .filter(|value| !value.is_null())
            .ok_or_else(|| format!("the answer called `{name}` has nothing at {pointer}"))?;
        match value {
            Value::String(text) => out.push_str(text),
            other => out.push_str(&other.to_string()),
        }
        rest = after;
    }
    out.push_str(rest);
    Ok(out)
}

/// The names of the answers a text refers to.
pub fn references(text: &str) -> Result<Vec<&str>, String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some((_, (name, _), after)) = next_reference(rest)? {
        names.push(name);
        rest = after;
    }
    Ok(names)
}

type Reference<'a> = (&'a str, (&'a str, &'a str), &'a str);

fn next_reference(text: &str) -> Result<Option<Reference<'_>>, String> {
    let Some((before, rest)) = text.split_once("${") else {
        return Ok(None);
    };
    let parts = rest.split_once('}').and_then(|(reference, after)| {
        let (name, pointer) = reference.split_once(':')?;
        (pointer.starts_with('/')).then_some((before, (name, pointer), after))
    });
    parts
        .map(Some)
        .ok_or_else(|| format!("`${{{rest}` is not of the form ${{name:/path/to/value}}"))
}

/// The code of an answer, 200 when it has none.
pub fn code(answer: &Value) -> i64 {
    own_code(answer).unwrap_or(200)
}

fn own_code(value: &Value) -> Option<i64> {
    match value.get("code")? {
        Value::Number(code) => code.as_i64(),
        Value::String(code) => code.trim().parse().ok(),
        _ => None,
    }
    .filter(|&code| code != 0)
}

/// The code after which nothing more should be asked: the session is not
/// accepted, or the service has become suspicious. It can be on the answer or
/// on a single record.
pub fn alarm(answer: &Value) -> Option<i64> {
    let data = answer.get("data");
    let records = data.and_then(Value::as_array).into_iter().flatten();
    [Some(answer), data]
        .into_iter()
        .flatten()
        .chain(records)
        .filter_map(own_code)
        .find(|code| matches!(code, 301 | 8821 | -460 | -462))
}

/// How many records of a list are drawn. The rest is counted.
const DRAWN: usize = 20;

/// What an answer looks like, without what it says: names of fields, types,
/// lengths, plain numbers and flags. Text gives only its length unless it is
/// one of a fixed set of words; numbers that name somebody or something, and
/// points in time, are not shown either.
pub fn shape(answer: &Value) -> Value {
    draw("", answer)
}

fn draw(field: &str, value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) => value.clone(),
        Value::Number(number) => {
            // Beyond these there are only identifiers.
            let long = match number.as_i64() {
                Some(1_000_000_000..2_100_000_000) => Some("time in s, or number (hidden)"),
                Some(1_000_000_000_000..2_100_000_000_000) => Some("time in ms"),
                Some(10_000_000_000_000..) => Some("number (hidden)"),
                None if number.is_u64() => Some("number (hidden)"),
                _ => None,
            };
            if names_something(field) {
                // Zero says that there is none.
                if number.as_f64() == Some(0.0) {
                    value.clone()
                } else {
                    "number (hidden)".into()
                }
            } else {
                long.map_or_else(|| value.clone(), Value::from)
            }
        }
        Value::String(text) => draw_text(field, text),
        Value::Array(items) => {
            let drawn: Vec<Value> = items
                .iter()
                .take(DRAWN)
                .map(|item| draw(field, item))
                .collect();
            serde_json::json!({ "(list)": items.len(), "items": drawn })
        }
        Value::Object(fields) => {
            let mut drawn = Map::new();
            for (at, (name, value)) in fields.iter().enumerate() {
                // In some objects the names are data themselves.
                let shown = if is_word(name) || name.len() <= 2 {
                    name.clone()
                } else {
                    format!("(name of {} characters, {at})", name.chars().count())
                };
                drawn.insert(shown, draw(name, value));
            }
            Value::Object(drawn)
        }
    }
}

fn draw_text(field: &str, text: &str) -> Value {
    if text.is_empty() {
        return "".into();
    }
    if text.starts_with(['{', '['])
        && let Ok(inner) = serde_json::from_str::<Value>(text)
    {
        return serde_json::json!({ "(JSON in text)": draw(field, &inner) });
    }
    let length = text.chars().count();
    let is_number = text.bytes().all(|byte| byte.is_ascii_digit());
    let is_word = is_word(text);
    let is_constant = is_word && !text.bytes().any(|byte| byte.is_ascii_lowercase());
    if !names_something(field)
        && !is_written_by_people(field)
        && (is_constant || is_word && holds_one_of_a_set(field))
    {
        return text.into();
    }
    let kind = if is_number {
        ", digits"
    } else if text.starts_with("http://") || text.starts_with("https://") {
        ", address"
    } else {
        ""
    };
    format!("text ({length}{kind})").into()
}

/// Whether a text can be part of the service's own vocabulary. Digits are
/// rare there: more of them are an identifier or a hash.
fn is_word(text: &str) -> bool {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    text.len() <= 40 && digits < 4 && digits < text.len() && is_identifier(text)
}

fn is_identifier(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
}

/// The words a field's name is made of, in lower case.
fn words(field: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut was_lower = false;
    for c in field.chars() {
        if !c.is_ascii_alphanumeric() {
            words.push(String::new());
        } else if c.is_ascii_uppercase() && was_lower || words.is_empty() {
            words.push(c.to_ascii_lowercase().to_string());
        } else if let Some(word) = words.last_mut() {
            word.push(c.to_ascii_lowercase());
        }
        was_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    words
}

fn names_something(field: &str) -> bool {
    const NAMES: [&str; 28] = [
        "account",
        "age",
        "avatar",
        "birthday",
        "cellphone",
        "city",
        "cookie",
        "csrf",
        "device",
        "email",
        "gender",
        "ip",
        "key",
        "mail",
        "md5",
        "mobile",
        "music",
        "name",
        "nickname",
        "password",
        "phone",
        "province",
        "secret",
        "session",
        "sign",
        "sk",
        "token",
        "username",
    ];
    /// End like a number and are none.
    const OTHERS: [&str; 5] = ["android", "grid", "invalid", "paid", "valid"];
    field == "user"
        || words(field).iter().any(|word| {
            NAMES.contains(&word.as_str())
                || (word.ends_with("id") || word.ends_with("ids"))
                    && !OTHERS.contains(&word.as_str())
        })
}

fn is_written_by_people(field: &str) -> bool {
    const WRITTEN: [&str; 22] = [
        "album",
        "alias",
        "artist",
        "artists",
        "company",
        "content",
        "desc",
        "description",
        "keyword",
        "label",
        "lyric",
        "message",
        "msg",
        "place",
        "query",
        "reason",
        "signature",
        "song",
        "tag",
        "text",
        "title",
        "word",
    ];
    words(field)
        .iter()
        .any(|word| WRITTEN.contains(&word.as_str()))
}

fn holds_one_of_a_set(field: &str) -> bool {
    const SETS: [&str; 16] = [
        "action", "category", "channel", "code", "format", "kind", "level", "mode", "os",
        "platform", "scene", "source", "state", "status", "style", "type",
    ];
    words(field)
        .iter()
        .any(|word| SETS.contains(&word.as_str()))
}
