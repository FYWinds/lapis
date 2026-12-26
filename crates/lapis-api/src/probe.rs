//! Tools for examining undocumented answers: calls an endpoint directly and
//! shows the structure of the answer without its content.
//!
//! Only compiled with the `probe` feature.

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
    /// Returns the whole answer, whatever its code. Fails for paths that
    /// [`is_read`] rejects, and if there is no readable answer.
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
            client.send(&engine, &request).await?.read()
        })
    }

    /// From now on, sends requests one at a time, each at least `pause` after
    /// the previous answer. After an [`alarm`] or an answer with a status other
    /// than 200, nothing is sent until this is called again.
    pub fn careful(&self, pause: Duration) {
        lock(&self.client.transport.care.pace).alarm = None;
        *lock(&self.client.transport.care.pause) = Some(pause);
    }

    /// Statistics since the first call of [`careful`](Self::careful).
    pub fn pace(&self) -> Pace {
        lock(&self.client.transport.care.pace).clone()
    }
}

#[derive(Clone, Default)]
pub struct Pace {
    pub requests: usize,
    /// Time spent on the pauses between requests.
    pub waited: Duration,
    /// Why no more requests are sent.
    pub alarm: Option<String>,
}

#[derive(Default)]
pub(crate) struct Care {
    pause: Mutex<Option<Duration>>,
    pace: Mutex<Pace>,
    /// When the previous request ended. Locked during a request.
    last: tokio::sync::Mutex<Option<Instant>>,
}

pub(crate) struct Turn<'a> {
    care: &'a Care,
    last: tokio::sync::MutexGuard<'a, Option<Instant>>,
}

impl Care {
    /// Waits until a request may be sent. Returns `None` if
    /// [`careful`](Api::careful) was not called.
    pub async fn turn(&self) -> Result<Option<Turn<'_>>> {
        let Some(pause) = *lock(&self.pause) else {
            return Ok(None);
        };
        let mut last = self.last.lock().await;
        if let Some(alarm) = &lock(&self.pace).alarm {
            let detail = format!("no more requests are sent after {alarm}");
            return Err(Error::new(ErrorKind::Refused, detail));
        }
        if let Some(last) = *last {
            let wait = pause.saturating_sub(last.elapsed());
            sleep(wait).await;
            lock(&self.pace).waited += wait;
        }
        lock(&self.pace).requests += 1;
        // In case the request is canceled before it ends.
        *last = Some(Instant::now());
        Ok(Some(Turn { care: self, last }))
    }
}

impl Turn<'_> {
    /// `answer` is `None` if the connection broke.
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

/// Endpoints that are not known to change anything. An entry that ends in a
/// slash matches names directly below it that contain a digit; plain words
/// could be other endpoints. Check what an endpoint does before adding it,
/// because names can be misleading.
const READS: [&str; 80] = [
    "/api/album/detail/dynamic",
    "/api/album/privilege",
    "/api/album/sublist",
    "/api/album/v3/detail",
    "/api/artist/albums/",
    "/api/artist/detail/dynamic",
    "/api/artist/v3/detail",
    "/api/charts/voice",
    "/api/charts/voicelist",
    "/api/cloud/dowonload",
    "/api/cloud/lyric/get",
    "/api/common/resource/dislike/reason",
    "/api/discovery/recommend/songs/history/detail",
    "/api/discovery/recommend/songs/history/recent",
    "/api/discovery/simiArtist",
    "/api/dj/play/url/check",
    "/api/dj/program/batch/detail",
    "/api/dj/program/detail",
    "/api/dj/radio/category/list",
    "/api/dj/radio/category/radio/list",
    "/api/dj/radio/program/search",
    "/api/djradio/get/subed",
    "/api/djradio/v3/get",
    "/api/homepage/block/page",
    "/api/homepage/category/daily/song/list",
    "/api/homepage/daily/song/config/get",
    "/api/middle/user/device/list",
    "/api/msg/private/users",
    "/api/music-vip-membership/client/vip/info",
    "/api/pc/daily/rcmd/block",
    "/api/pc/version",
    "/api/pc/voicelist/rcmd/list",
    "/api/pl/count",
    "/api/play-record/album/list",
    "/api/play-record/djradio/list",
    "/api/play-record/playlist/list",
    "/api/play-record/song/list",
    "/api/play-record/voice/list",
    "/api/playlist/category/list",
    "/api/playlist/tags",
    "/api/playlist/v4/detail",
    "/api/playmode/intelligence/list",
    "/api/podcast/ranklist/square/ranklist/get/v2",
    "/api/resource/commentInfo/list",
    "/api/search/match/new",
    "/api/search/pc/chart/list",
    "/api/search/pc/complex/page/v3",
    "/api/search/pc/suggest/keyword/get",
    "/api/search/resource/lyric",
    "/api/search/song/list/page",
    "/api/search/voice/get",
    "/api/search/voicelist/get",
    "/api/social/my/recent/update/voice/list/v1",
    "/api/song/enhance/player/url/v1",
    "/api/song/enhance/privilege",
    "/api/song/lyric/v1",
    "/api/star/song/filter/tag/list",
    "/api/toplist/detail/v2",
    "/api/user/follow/users/mixed/get/v2",
    "/api/user/getfollows/",
    "/api/user/playlist",
    "/api/v1/cloud/get",
    "/api/v1/cloud/music/status",
    "/api/v1/discovery/simiSong",
    "/api/v1/dj/program/tracks",
    "/api/v1/play/record",
    "/api/v1/radio/get",
    "/api/v1/resource/comments/",
    "/api/v1/resource/hotcomments/",
    "/api/v1/search/album/get",
    "/api/v1/search/artist/get",
    "/api/v1/search/playlist/get",
    "/api/v1/search/user/get",
    "/api/v2/artist/songs",
    "/api/v3/discovery/recommend/songs",
    "/api/v3/song/detail",
    "/api/v6/dj/program/byradio",
    "/api/v6/playlist/detail",
    "/api/w/nuser/account/get",
    "/api/w/v1/user/detail/",
];

/// Whether requests to this path are known not to change anything.
pub fn is_read(path: &str) -> bool {
    READS.iter().any(|read| match path.strip_prefix(read) {
        Some("") => !read.ends_with('/'),
        Some(last) => {
            let is_name = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
            read.ends_with('/')
                && last.bytes().all(is_name)
                && last.bytes().any(|byte| byte.is_ascii_digit())
        }
        None => false,
    })
}

/// The answers so far, by name.
pub type Answers = HashMap<String, Value>;

/// Inserts values from earlier answers: `${lists:/playlist/0/id}` is the ID of
/// the first playlist in the answer called `lists`, given as a JSON Pointer.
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

/// The code of an answer, or 200 if it has none.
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

/// The code after which no more requests should be sent: the session is not
/// accepted, or the service has become suspicious. It can be in the answer
/// itself or in a single record.
pub fn alarm(answer: &Value) -> Option<i64> {
    let data = answer.get("data");
    let records = data.and_then(Value::as_array).into_iter().flatten();
    [Some(answer), data]
        .into_iter()
        .flatten()
        .chain(records)
        .filter_map(own_code)
        .find(|code| matches!(code, 301 | 405 | 406 | 8821 | -460 | -462))
}

/// How many items of a list are shown. The others are only counted.
const DRAWN: usize = 20;

/// Returns the structure of an answer without its content: field names, types,
/// lengths, plain numbers and flags. Text is replaced by its length unless it
/// is one of a fixed set of words. IDs and timestamps are hidden as well.
pub fn shape(answer: &Value) -> Value {
    draw("", answer)
}

fn draw(field: &str, value: &Value) -> Value {
    match value {
        Value::Null | Value::Bool(_) => value.clone(),
        Value::Number(number) => {
            // Numbers above these ranges are always IDs.
            let long = match number.as_i64() {
                Some(1_000_000_000..2_100_000_000) => Some("time in s, or number (hidden)"),
                Some(1_000_000_000_000..2_100_000_000_000) => Some("time in ms"),
                Some(10_000_000_000_000..) => Some("number (hidden)"),
                None if number.is_u64() => Some("number (hidden)"),
                _ => None,
            };
            if names_something(field) {
                // Zero means that there is none.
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
                // In some objects the field names are data.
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

/// Whether a text can be part of the service's own vocabulary. Such words
/// rarely contain digits; text with more of them is an ID or a hash.
fn is_word(text: &str) -> bool {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    text.len() <= 40 && digits < 4 && digits < text.len() && is_identifier(text)
}

fn is_identifier(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte))
}

/// Splits a field name into lowercase words.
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
    /// These end in "id" but are not IDs.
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
