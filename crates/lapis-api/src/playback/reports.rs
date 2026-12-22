//! Telling the service what was played, for the account's history.
//!
//! A report is written down here first. Every few seconds what is new goes out
//! as one file, together with the files that did not arrive before.

use std::{
    borrow::Cow,
    collections::BTreeMap,
    io::{self, Read},
    mem,
    path::{Path, PathBuf},
    process,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use bytes::Bytes;
use flate2::read::GzDecoder;
use lapis_model::{
    Error, ErrorKind, Membership, PlayReport, PlaylistId, PlaylistKind, Result, SongId, Track,
    UserId,
};
use reqwest::header::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONNECTION, CONTENT_TYPE, COOKIE, HOST, HeaderMap,
    HeaderValue, REFERER, USER_AGENT,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::Notify,
    task::{AbortHandle, block_in_place},
    time::sleep,
};

use super::{
    Terms,
    line::{Context, line, with_fee},
    ncbl::{self, Secrets},
};
use crate::{
    client::{Client, Engine, State, Tuning},
    cookies,
    params::Params,
    records::json::{Code, List, loose},
    refusal, store,
    transport::{Request, describe, header},
};

const JOURNAL: &str = "reports.dat";
const PATH: &str = "/api/clientlog/encrypt/upload";
const BOUNDARY: &str = "0xKhTmLbOuNdArY-0EACC579-4631-4F5D-AC62-21DF87C1674B";
/// Goes with business requests only.
const NOT_FOR_LOGS: &str = "ntes_kaola_ad";

/// Weeks of listening without a connection. The oldest go first.
const REPORTS_KEPT: usize = 5000;
const REPORTS_PER_FILE: usize = 100;
/// Longer than any report should be, and less than the format can hold.
const REPORT_LENGTH: usize = 60_000;
/// Files sent at once, until the service says otherwise.
const FILES_AT_ONCE: usize = 5;
/// The service answered this often without taking the file; it never will.
const REFUSALS: u32 = 10;
/// The service asks for no shorter pause than this, in milliseconds.
const SHORTEST_PAUSE: u64 = 5000;
/// Rounds that may fail before the pauses get longer, and how often those
/// double.
const PATIENCE: u32 = 3;
const DOUBLINGS: u32 = 6;

pub struct Reports {
    path: PathBuf,
    http: reqwest::Client,
    desk: Mutex<Desk>,
    news: Notify,
}

#[derive(Default)]
struct Desk {
    /// Only there while reporting is on.
    sender: Option<AbortHandle>,
    journal: Journal,
    /// Files made by this process.
    files: u32,
}

/// What is not sent yet. Kept on the disk.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Journal {
    /// The number of the next report to go into a file. Goes on forever.
    next: u32,
    fresh: Vec<Report>,
    files: Vec<File>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Report {
    /// Who listened, if anybody was signed in. It goes out as theirs or not at
    /// all.
    owner: Option<UserId>,
    line: String,
    /// Set when the line lacks what has to be paid for the song.
    song: Option<SongId>,
}

/// Reports that go out together, the same ones each time.
#[derive(Clone, Serialize, Deserialize)]
struct File {
    name: String,
    /// The number of its first report. The others follow without a gap.
    first: u32,
    refusals: u32,
    owner: Option<UserId>,
    reports: Vec<Report>,
}

impl Journal {
    fn has_any(&self, owner: Option<UserId>) -> bool {
        self.fresh.iter().any(|report| report.owner == owner)
            || self.files.iter().any(|file| file.owner == owner)
    }

    fn drop_oldest(&mut self) {
        let in_files: usize = self.files.iter().map(|file| file.reports.len()).sum();
        if in_files + self.fresh.len() > REPORTS_KEPT {
            log::warn!("too many reports wait to be sent; the oldest are dropped");
            if self.files.is_empty() {
                self.fresh.remove(0);
            } else {
                self.files.remove(0);
            }
        }
    }

    /// Puts what is new into files.
    fn pack(
        &mut self,
        owner: Option<UserId>,
        mut name: impl FnMut() -> Result<String>,
    ) -> Result<()> {
        let (own, others) = mem::take(&mut self.fresh)
            .into_iter()
            .partition::<Vec<_>, _>(|report| report.owner == owner);
        self.fresh = others;
        for reports in own.chunks(REPORTS_PER_FILE) {
            self.files.push(File {
                name: name()?,
                first: self.next,
                refusals: 0,
                owner,
                reports: reports.to_vec(),
            });
            self.next = self.next.wrapping_add(reports.len() as u32);
        }
        Ok(())
    }

    fn settle(&mut self, sent: &[File], taken: &[String]) {
        for file in sent {
            let Some(at) = self.files.iter().position(|kept| kept.name == file.name) else {
                continue;
            };
            let mut kept = self.files.remove(at);
            if taken.contains(&kept.name) {
                continue;
            }
            kept.refusals += 1;
            if kept.refusals < REFUSALS {
                // Behind the others, so that it does not keep them waiting.
                self.files.push(kept);
            } else {
                log::warn!("the service does not take {} reports", kept.reports.len());
            }
        }
    }
}

impl Reports {
    pub fn new(dir: &Path, tuning: &Tuning) -> io::Result<Self> {
        let http = reqwest::Client::builder()
            .http1_only()
            .http1_title_case_headers()
            .connect_timeout(tuning.connect_timeout)
            .read_timeout(tuning.read_timeout)
            .redirect(reqwest::redirect::Policy::none());
        let http = if tuning.proxy { http } else { http.no_proxy() };
        Ok(Self {
            path: dir.join(JOURNAL),
            http: http.build().map_err(io::Error::other)?,
            desk: Mutex::default(),
            news: Notify::new(),
        })
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_on(&self) -> bool {
        self.desk().sender.is_some()
    }

    fn load(&self) -> Result<Journal> {
        block_in_place(|| store::read(&self.path))
            .map(Option::unwrap_or_default)
            .map_err(|error| not_kept(&error))
    }

    fn save(&self, journal: &Journal) -> Result<()> {
        block_in_place(|| store::write(&self.path, journal)).map_err(|error| not_kept(&error))
    }
}

fn not_kept(error: &io::Error) -> Error {
    Error::new(ErrorKind::Storage, format!("reports: {error}"))
}

fn unsent(kind: ErrorKind, detail: &str) -> Error {
    Error::new(kind, format!("{PATH}: {detail}"))
}

#[derive(Deserialize)]
struct UploadReply {
    #[serde(default)]
    code: Code,
    #[serde(default, deserialize_with = "loose")]
    data: UploadRecord,
}

#[derive(Default, Deserialize)]
struct UploadRecord {
    /// The names of the files that were taken.
    #[serde(default, deserialize_with = "loose")]
    successfiles: List<String>,
    /// Milliseconds to the next round.
    #[serde(default, deserialize_with = "loose")]
    rate: u64,
    #[serde(default, deserialize_with = "loose", rename = "maxUploadCount")]
    files_at_once: usize,
}

enum Round {
    /// There was nothing to send.
    Idle,
    Done(UploadRecord),
}

impl Client {
    pub fn set_reporting(self: &Arc<Self>, on: bool) -> Result<()> {
        let reports = &self.playback.reports;
        let mut desk = reports.desk();
        if on {
            if desk.sender.is_none() {
                desk.journal = reports.load()?;
                let sender = tokio::spawn(self.clone().send_reports());
                desk.sender = Some(sender.abort_handle());
            }
            return Ok(());
        }
        match desk.sender.take() {
            Some(sender) => sender.abort(),
            // Something can be left from when it was on.
            None => desk.journal = reports.load()?,
        }
        let journal = &mut desk.journal;
        if journal.fresh.is_empty() && journal.files.is_empty() {
            return Ok(());
        }
        journal.fresh.clear();
        journal.files.clear();
        reports.save(journal)
    }

    /// Writes a report down. It goes out by itself.
    pub fn report(self: &Arc<Self>, report: &PlayReport) -> Result<()> {
        let reports = &self.playback.reports;
        if !reports.is_on() {
            return Ok(());
        }
        let (owner, membership, liked) = {
            let state = self.state();
            let account = state.account();
            let owner = account.map(|account| account.user.id);
            let membership = account.map_or(Membership::None, |account| account.membership);
            (owner, membership, known_liked(&state))
        };
        let (song, terms) = match report.track {
            Track::Song(song) => (Some(song), self.playback.notes().terms.get(&song).copied()),
            // Paying for these works in another way.
            Track::Episode(_) => (None, Some(Terms::default())),
        };
        let context = Context {
            at: cookies::now() / 1000,
            membership,
            liked,
            terms,
        };
        let line = line(report, &context);
        if line.len() > REPORT_LENGTH {
            return Err(unsent(ErrorKind::Protocol, "a report is too long"));
        }

        let mut desk = reports.desk();
        if desk.sender.is_none() {
            return Ok(());
        }
        desk.journal.fresh.push(Report {
            owner,
            line,
            song: song.filter(|_| terms.is_none()),
        });
        desk.journal.drop_oldest();
        reports.news.notify_one();
        reports.save(&desk.journal)
    }

    pub async fn count_playlist_play(self: Arc<Self>, id: PlaylistId) -> Result<()> {
        if !self.playback.reports.is_on() {
            return Ok(());
        }
        let request = Request::new(
            "/api/playlist/update/playcount",
            Params::default().with("id", id.to_string()),
        );
        self.change(request, &[]).await.map(drop)
    }

    async fn send_reports(self: Arc<Self>) {
        let mut pause = self.tuning.report_pause;
        let mut at_once = FILES_AT_ONCE;
        let mut failures = 0_u32;
        loop {
            let doublings = failures.saturating_sub(PATIENCE).min(DOUBLINGS);
            sleep(pause * (1 << doublings)).await;
            match self.send_round(at_once).await {
                Ok(Round::Idle) => {
                    failures = 0;
                    self.playback.reports.news.notified().await;
                }
                Ok(Round::Done(answer)) => {
                    failures = 0;
                    if answer.rate > SHORTEST_PAUSE {
                        pause = Duration::from_millis(answer.rate);
                    }
                    if answer.files_at_once > 0 {
                        at_once = answer.files_at_once;
                    }
                }
                Err(error) => {
                    failures = failures.saturating_add(1);
                    log::debug!("reports have to wait: {error}");
                }
            }
        }
    }

    async fn send_round(self: &Arc<Self>, at_once: usize) -> Result<Round> {
        let whose = || {
            let state = self.state();
            (state.account().map(|account| account.user.id), state.epoch)
        };
        let reports = &self.playback.reports;
        let (owner, _) = whose();
        if !reports.desk().journal.has_any(owner) {
            return Ok(Round::Idle);
        }
        let engine = self.prepare().await?;

        let (owner, epoch) = whose();
        let files: Vec<File> = {
            let mut desk = reports.desk();
            let Desk { journal, files, .. } = &mut *desk;
            journal.pack(owner, || {
                *files += 1;
                file_name(*files)
            })?;
            // The numbers must not be given out again.
            reports.save(journal)?;
            let own = journal.files.iter().filter(|file| file.owner == owner);
            own.take(at_once).cloned().collect()
        };
        if files.is_empty() {
            return Ok(Round::Idle);
        }
        self.learn_fees(&files).await;

        let jar = self.cookie_line(&engine.version, None, PATH);
        let jar = LogCookies::from_line(&jar);
        let body = self.report_body(&files, &jar)?;
        let headers = self.report_headers(engine, &jar)?;
        if whose() != (owner, epoch) {
            return Err(unsent(ErrorKind::SignedOut, "somebody else is signed in"));
        }
        let answer = self.send_files(headers, body).await?;
        if answer.code.0 != Some(refusal::OK) {
            return Err(unsent(ErrorKind::Server, "not a success"));
        }
        let taken = &answer.data.successfiles.items;
        let all = files.iter().all(|file| taken.contains(&file.name));
        {
            let mut desk = reports.desk();
            if desk.sender.is_some() {
                desk.journal.settle(&files, taken);
                reports.save(&desk.journal)?;
            }
        }
        if all {
            Ok(Round::Done(answer.data))
        } else {
            Err(unsent(ErrorKind::Refused, "not all files were taken"))
        }
    }

    /// Asks for what the lines lack. They can go without.
    async fn learn_fees(self: &Arc<Self>, files: &[File]) {
        let wanted: Vec<SongId> = {
            let notes = self.playback.notes();
            let songs = files.iter().flat_map(|file| &file.reports);
            songs
                .filter_map(|report| report.song)
                .filter(|song| !notes.terms.contains_key(song))
                .collect()
        };
        if !wanted.is_empty()
            && let Err(error) = self.clone().songs(wanted).await
        {
            log::debug!("reports go without the fees of their songs: {error}");
        }
    }

    fn report_body(&self, files: &[File], jar: &LogCookies<'_>) -> Result<Vec<u8>> {
        let cookies = jar.json();
        let mut body = Vec::new();
        for file in files {
            let lines: Vec<Cow<'_, str>> = {
                let notes = self.playback.notes();
                let terms = |song| notes.terms.get(&song).copied();
                file.reports
                    .iter()
                    .map(|report| with_fee(&report.line, report.song.and_then(terms)))
                    .collect()
            };
            let sealed = ncbl::compress(lines.iter().map(|line| &**line))
                .and_then(|blocks| ncbl::file(&Secrets::random()?, &cookies, file.first, blocks))
                .map_err(|error| not_kept(&error))?;
            let head = format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data;name=\"file\";filename=\"{}\"\r\n\r\n",
                file.name
            );
            body.extend(head.into_bytes());
            body.extend(sealed);
            body.extend(b"\r\n");
        }
        body.extend(format!("--{BOUNDARY}--\r\n").into_bytes());
        Ok(body)
    }

    async fn send_files(&self, headers: HeaderMap, body: Vec<u8>) -> Result<UploadReply> {
        let broken = |error: reqwest::Error| unsent(ErrorKind::Offline, describe(&error));
        let response = self
            .playback
            .reports
            .http
            .post(format!("{}{PATH}?multiupload=true", self.tuning.logs))
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(broken)?;
        let status = response.status().as_u16();
        let body = response.bytes().await.map_err(broken)?;
        log::debug!("{PATH}: HTTP {status}, {} bytes", body.len());
        if status != 200 {
            return Err(unsent(ErrorKind::Server, &format!("HTTP {status}")));
        }
        read_answer(&body).ok_or_else(|| unsent(ErrorKind::Protocol, "unexpected answer"))
    }
}

/// The same every time only for one device and one process; the random number
/// tells the others apart.
fn file_name(count: u32) -> Result<String> {
    let mut random = [0; 4];
    getrandom::fill(&mut random).map_err(|error| not_kept(&io::Error::other(error)))?;
    let random = u32::from_le_bytes(random);
    Ok(format!("op_{}_{count}_{random}", process::id()))
}

/// The cookies of a request, sorted. Files repeat those they are sent with.
struct LogCookies<'a>(BTreeMap<&'a str, &'a str>);

impl<'a> LogCookies<'a> {
    fn from_line(line: &'a str) -> Self {
        let pairs = line.split("; ").filter_map(|pair| pair.split_once('='));
        Self(pairs.filter(|(name, _)| *name != NOT_FOR_LOGS).collect())
    }

    fn json(&self) -> String {
        serde_json::to_string(&self.0).expect("text under text keys always serializes")
    }

    fn line(&self) -> String {
        let mut line = String::new();
        for (name, value) in &self.0 {
            line.extend([*name, "=", *value, ";"]);
        }
        line
    }
}

fn read_answer(body: &Bytes) -> Option<UploadReply> {
    if !body.starts_with(&[0x1F, 0x8B]) {
        return serde_json::from_slice(body).ok();
    }
    let mut plain = Vec::new();
    GzDecoder::new(&**body).read_to_end(&mut plain).ok()?;
    serde_json::from_slice(&plain).ok()
}

fn known_liked(state: &State) -> Option<PlaylistId> {
    let mut lists = state.lists.as_ref()?.iter();
    lists
        .find(|(_, kind)| **kind == PlaylistKind::Liked)
        .map(|(id, _)| *id)
}

impl Client {
    /// In the order the service's own client sends them.
    fn report_headers(&self, engine: &Engine, jar: &LogCookies<'_>) -> Result<HeaderMap> {
        let logs = &self.tuning.logs;
        let host = logs.split_once("://").map_or(&**logs, |(_, host)| host);
        let mut cookie = header(jar.line())?;
        cookie.set_sensitive(true);
        let content = format!("multipart/form-data;boundary={BOUNDARY}");

        let mut headers = HeaderMap::with_capacity(8);
        headers.insert(HOST, header(host.to_owned())?);
        headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
        headers.insert(CONTENT_TYPE, header(content)?);
        headers.insert(COOKIE, cookie);
        headers.insert(USER_AGENT, header(engine.version.user_agent.clone())?);
        headers.insert(
            REFERER,
            HeaderValue::from_static("https://music.163.com/di"),
        );
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip,deflate"));
        headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("zh-CN,zh;q=0.8"));
        Ok(headers)
    }
}
