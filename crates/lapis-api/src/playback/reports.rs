//! Telling the service what was played, for the account's history.
//!
//! A report is written down here first. Every few seconds what is new goes out
//! as one file, together with the files that did not arrive before.

use std::{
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
    Error, ErrorKind, Membership, PlayReport, PlaylistId, Quality, Result, SongId, Track, UserId,
};
use reqwest::header::{
    ACCEPT_ENCODING, ACCEPT_LANGUAGE, CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST,
    HeaderMap, HeaderValue, REFERER, USER_AGENT,
};
use serde::{Deserialize, Serialize};
use tokio::{
    sync::Notify,
    task::{AbortHandle, block_in_place},
};

use super::{
    line::{Context, line},
    ncbl::{self, Secrets},
};
use crate::{
    client::{Client, Engine},
    cookies, crypto,
    known::{Catalogue, Terms},
    params::Params,
    records::json::{Code, List, loose},
    refusal, store,
    transport::{Request, header},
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
/// Rounds in a row the service may turn down before nothing is sent any more in
/// this run. The next run gets one round to see whether that has changed.
const REFUSED_ROUNDS: u32 = 3;
const DOUBLINGS: u32 = 6;

pub struct Reports {
    path: PathBuf,
    desk: Mutex<Desk>,
    news: Notify,
}

/// How the reports of what was played are doing, in numbers of reports. Apart
/// from those that wait, everything counts from the start of this run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReportsStatus {
    /// Of the account that is signed in now, and not taken yet. Zero while
    /// reporting is off.
    pub waiting: usize,
    /// The service has confirmed them.
    pub taken: usize,
    /// The service answered without taking them. Counts again each time.
    pub refused: usize,
    /// Attempts to send some that got no answer, or did not get that far.
    pub failures: usize,
}

#[derive(Default)]
struct Desk {
    /// Only there while reporting is on.
    sender: Option<AbortHandle>,
    journal: Journal,
    /// Files made by this process.
    files: u32,
    /// Without those that wait.
    status: ReportsStatus,
}

/// What is not sent yet. Kept on the disk.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Journal {
    /// The number of the next report to go into a file. Goes on forever.
    next: u32,
    fresh: Vec<Report>,
    files: Vec<File>,
    /// The service has turned down everything lately.
    unwelcome: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Report {
    /// Who listened, if anybody was signed in. It goes out as theirs or not at
    /// all.
    owner: Option<UserId>,
    play: PlayReport,
    context: Context,
    /// Missing for a song of which they are not known yet.
    terms: Option<Terms>,
}

impl Report {
    /// The song whose terms are missing.
    fn unpriced(&self) -> Option<SongId> {
        match (self.terms, self.play.track) {
            (None, Track::Song(song)) => Some(song),
            _ => None,
        }
    }

    /// The latest word on the terms counts when there was none at the time.
    fn line(&self, catalogue: &Catalogue) -> Result<String> {
        let later = || catalogue.songs.get(&self.unpriced()?)?.terms;
        let terms = self.terms.or_else(later).unwrap_or_default();
        line(&self.play, &self.context, terms)
    }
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

    fn count(&self, owner: Option<UserId>) -> usize {
        let files = self.files.iter().filter(|file| file.owner == owner);
        let fresh = self.fresh.iter().filter(|report| report.owner == owner);
        files.map(|file| file.reports.len()).sum::<usize>() + fresh.count()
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
    fn pack(&mut self, owner: Option<UserId>, mut name: impl FnMut() -> String) {
        let (own, others) = mem::take(&mut self.fresh)
            .into_iter()
            .partition::<Vec<_>, _>(|report| report.owner == owner);
        self.fresh = others;
        for reports in own.chunks(REPORTS_PER_FILE) {
            self.files.push(File {
                name: name(),
                first: self.next,
                refusals: 0,
                owner,
                reports: reports.to_vec(),
            });
            self.next = self.next.wrapping_add(reports.len() as u32);
        }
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
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(JOURNAL),
            desk: Mutex::default(),
            news: Notify::new(),
        }
    }

    /// Somebody else is signed in, who may have left some.
    pub fn look_again(&self) {
        self.news.notify_one();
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
    /// Some of it was taken.
    Done(UploadRecord),
    /// There was an answer, and nothing was taken.
    Refused,
}

impl Client {
    pub fn set_reporting(self: &Arc<Self>, on: bool) -> Result<()> {
        let reports = &self.reports;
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

    pub fn reports_status(&self) -> ReportsStatus {
        let owner = self.state().account().map(|account| account.user.id);
        let desk = self.reports.desk();
        ReportsStatus {
            waiting: desk
                .sender
                .as_ref()
                .map_or(0, |_| desk.journal.count(owner)),
            ..desk.status
        }
    }

    /// Writes a report down. It goes out by itself.
    pub fn report(self: &Arc<Self>, play: PlayReport) -> Result<()> {
        let reports = &self.reports;
        if !reports.is_on() {
            return Ok(());
        }
        let song = match play.track {
            Track::Song(song) => Some(song),
            _ => None,
        };
        let entry = {
            let state = self.state();
            let account = state.account();
            let known = song.and_then(|song| state.catalogue.songs.get(&song));
            let entry = Report {
                owner: account.map(|account| account.user.id),
                context: Context {
                    at: cookies::now() / 1000,
                    membership: account.map_or(Membership::None, |account| account.membership),
                    liked: state.known().lists.as_ref().and_then(|lists| lists.liked()),
                    quality: match known.and_then(|song| song.asked) {
                        Some(asked) if play.quality == Quality::Lossless => asked,
                        _ => play.quality,
                    },
                },
                terms: match song {
                    Some(_) => known.and_then(|song| song.terms),
                    // Paying for the others works in another way.
                    None => Some(Terms::default()),
                },
                play,
            };
            if entry.line(&state.catalogue)?.len() > REPORT_LENGTH {
                return Err(unsent(ErrorKind::Protocol, "a report is too long"));
            }
            entry
        };

        let mut desk = reports.desk();
        if desk.sender.is_none() {
            return Ok(());
        }
        desk.journal.fresh.push(entry);
        desk.journal.drop_oldest();
        reports.news.notify_one();
        reports.save(&desk.journal)
    }

    pub async fn count_playlist_play(self: Arc<Self>, id: PlaylistId) -> Result<()> {
        if !self.reports.is_on() {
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
        let mut refused = if self.reports.desk().journal.unwelcome {
            REFUSED_ROUNDS - 1
        } else {
            0
        };
        loop {
            let doublings = failures.saturating_sub(PATIENCE).min(DOUBLINGS);
            self.tuning.clock.sleep(pause * (1 << doublings)).await;
            match self.send_round(at_once).await {
                Ok(Round::Idle) => {
                    self.reports.news.notified().await;
                }
                Ok(Round::Refused) => {
                    failures = failures.saturating_add(1);
                    refused += 1;
                    if refused == REFUSED_ROUNDS {
                        log::warn!("the service takes no reports; no more are sent in this run");
                        return;
                    }
                }
                Ok(Round::Done(answer)) => {
                    failures = 0;
                    refused = 0;
                    if answer.rate > SHORTEST_PAUSE {
                        pause = Duration::from_millis(answer.rate);
                    }
                    if answer.files_at_once > 0 {
                        at_once = answer.files_at_once;
                    }
                }
                Err(error) => {
                    failures = failures.saturating_add(1);
                    self.reports.desk().status.failures += 1;
                    log::debug!("reports have to wait: {error}");
                }
            }
        }
    }

    async fn send_round(self: &Arc<Self>, at_once: usize) -> Result<Round> {
        let whose = || {
            let state = self.state();
            (
                state.account().map(|account| account.user.id),
                state.epoch(),
            )
        };
        let reports = &self.reports;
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
            });
            // The numbers must not be given out again.
            reports.save(journal)?;
            let own = journal.files.iter().filter(|file| file.owner == owner);
            own.take(at_once).cloned().collect()
        };
        if files.is_empty() {
            return Ok(Round::Idle);
        }
        self.learn_fees(&files).await;

        let jar = self.cookies_of(&engine, Some(epoch), PATH)?;
        let jar = LogCookies::from_line(&jar);
        let body = self.report_body(&files, &jar)?;
        let headers = self.report_headers(&engine, &jar, body.len())?;
        if whose() != (owner, epoch) {
            return Err(unsent(ErrorKind::SignedOut, "somebody else is signed in"));
        }
        let answer = self.send_files(headers, body).await?;
        let taken = &answer.successfiles.items;
        let nothing = !files.iter().any(|file| taken.contains(&file.name));
        {
            let mut desk = reports.desk();
            for file in &files {
                if taken.contains(&file.name) {
                    desk.status.taken += file.reports.len();
                } else {
                    desk.status.refused += file.reports.len();
                }
            }
            if desk.sender.is_some() {
                desk.journal.settle(&files, taken);
                desk.journal.unwelcome = nothing;
                reports.save(&desk.journal)?;
            }
        }
        Ok(if nothing {
            Round::Refused
        } else {
            Round::Done(answer)
        })
    }

    /// Asks for what the lines lack. They can go without.
    async fn learn_fees(self: &Arc<Self>, files: &[File]) {
        let wanted: Vec<SongId> = {
            let state = self.state();
            let reports = files.iter().flat_map(|file| &file.reports);
            let songs = &state.catalogue.songs;
            reports
                .filter_map(Report::unpriced)
                .filter(|song| songs.get(song).is_none_or(|known| known.terms.is_none()))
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
            let lines: Vec<String> = {
                let state = self.state();
                let lines = file
                    .reports
                    .iter()
                    .map(|report| report.line(&state.catalogue));
                lines.collect::<Result<_>>()?
            };
            let sealed = ncbl::compress(lines.iter().map(String::as_str))
                .and_then(|blocks| ncbl::file(&Secrets::random(), &cookies, file.first, blocks))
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

    /// An answer that is no success is one that takes nothing.
    async fn send_files(&self, headers: HeaderMap, body: Vec<u8>) -> Result<UploadRecord> {
        let url = format!("{}{PATH}?multiupload=true", self.tuning.logs);
        let lines = self.lines();
        let (status, body) = lines
            .logs
            .send(&url, headers, body)
            .await
            .map_err(|why| unsent(ErrorKind::Offline, why))?;
        let reply = read_answer(&body).filter(|_| status == 200);
        let code = reply.as_ref().and_then(|reply| reply.code.0);
        log::debug!("{PATH}: HTTP {status}, {} bytes, code {code:?}", body.len());
        Ok(reply
            .filter(|_| code == Some(refusal::OK))
            .map(|reply| reply.data)
            .unwrap_or_default())
    }
}

/// The same every time only for one device and one process; the random number
/// tells the others apart.
fn file_name(count: u32) -> String {
    let random = u32::from_le_bytes(crypto::random());
    format!("op_{}_{count}_{random}", process::id())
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

impl Client {
    /// In the order the service's own client sends them.
    fn report_headers(
        &self,
        engine: &Engine,
        jar: &LogCookies<'_>,
        length: usize,
    ) -> Result<HeaderMap> {
        let logs = &self.tuning.logs;
        let host = logs.split_once("://").map_or(&**logs, |(_, host)| host);
        let mut cookie = header(jar.line())?;
        cookie.set_sensitive(true);
        let content = format!("multipart/form-data;boundary={BOUNDARY}");

        let mut headers = HeaderMap::with_capacity(9);
        headers.insert(HOST, header(host.to_owned())?);
        headers.insert(CONNECTION, HeaderValue::from_static("keep-alive"));
        headers.insert(CONTENT_LENGTH, length.into());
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
