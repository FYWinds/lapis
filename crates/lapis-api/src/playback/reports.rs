//! Reports playback to the service, for the account's history.
//!
//! A report is first saved locally. Every few seconds, new reports are sent as
//! one file, together with earlier files that did not arrive.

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
/// Only sent with API requests.
const NOT_FOR_LOGS: &str = "ntes_kaola_ad";

/// Enough for weeks of listening offline. The oldest are dropped first.
const REPORTS_KEPT: usize = 5000;
const REPORTS_PER_FILE: usize = 100;
/// More than any report should need, and less than the format can hold.
const REPORT_LENGTH: usize = 60_000;
/// Number of files sent at once, until the service specifies another one.
const FILES_AT_ONCE: usize = 5;
/// If the service has answered this often without accepting a file, it never
/// will.
const REFUSALS: u32 = 10;
/// The service does not request shorter pauses than this, in milliseconds.
const SHORTEST_PAUSE: u64 = 5000;
/// Number of failed rounds before the pause starts to double. [`DOUBLINGS`]
/// limits how often it does.
const PATIENCE: u32 = 3;
/// Number of consecutive rounds the service may refuse before sending stops for
/// this run. The next run tries a single round to see whether that has changed.
const REFUSED_ROUNDS: u32 = 3;
const DOUBLINGS: u32 = 6;

pub struct Reports {
    path: PathBuf,
    desk: Mutex<Desk>,
    news: Notify,
}

/// Statistics about playback reports, in numbers of reports. Everything except
/// `waiting` is counted from the start of this run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReportsStatus {
    /// Reports of the current account that have not been accepted yet. Zero
    /// while reporting is off.
    pub waiting: usize,
    /// Reports that the service has confirmed.
    pub taken: usize,
    /// Reports that the service answered without accepting, counted each time.
    pub refused: usize,
    /// Attempts to send reports that got no answer or failed before sending.
    pub failures: usize,
}

#[derive(Default)]
struct Desk {
    /// `None` while reporting is off.
    sender: Option<AbortHandle>,
    journal: Journal,
    /// Number of files created by this process.
    files: u32,
    /// `waiting` is not set here.
    status: ReportsStatus,
}

/// Reports that have not been accepted yet. Saved to disk.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Journal {
    /// The number of the next report to be put into a file. Never reset.
    next: u32,
    fresh: Vec<Report>,
    files: Vec<File>,
    /// The service refused everything in the last round.
    unwelcome: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Report {
    /// The user who listened, or `None` if nobody was signed in. The report is
    /// only sent with the session of the same user.
    owner: Option<UserId>,
    play: PlayReport,
    context: Context,
    /// Missing for a song whose terms were not known yet.
    terms: Option<Terms>,
}

impl Report {
    /// Returns the song if its terms are missing.
    fn unpriced(&self) -> Option<SongId> {
        match (self.terms, self.play.track) {
            (None, Track::Song(song)) => Some(song),
            _ => None,
        }
    }

    /// If the terms were missing at the time, the latest known ones are used.
    fn line(&self, catalogue: &Catalogue) -> Result<String> {
        let later = || catalogue.songs.get(&self.unpriced()?)?.terms;
        let terms = self.terms.or_else(later).unwrap_or_default();
        line(&self.play, &self.context, terms)
    }
}

/// Reports that are sent together. The same ones are sent together each time.
#[derive(Clone, Serialize, Deserialize)]
struct File {
    name: String,
    /// The number of its first report. The others follow consecutively.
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
            log::warn!("too many unsent reports; dropping the oldest");
            if self.files.is_empty() {
                self.fresh.remove(0);
            } else {
                self.files.remove(0);
            }
        }
    }

    /// Packs the new reports into files.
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
                // Moved to the end so that it does not delay the others.
                self.files.push(kept);
            } else {
                log::warn!("the service does not accept {} reports", kept.reports.len());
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

    /// To be called after a sign-in: that account may have unsent reports.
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
    /// The names of the files that were accepted.
    #[serde(default, deserialize_with = "loose")]
    successfiles: List<String>,
    /// Milliseconds until the next round.
    #[serde(default, deserialize_with = "loose")]
    rate: u64,
    #[serde(default, deserialize_with = "loose", rename = "maxUploadCount")]
    files_at_once: usize,
}

enum Round {
    /// There was nothing to send.
    Idle,
    /// Some files were accepted.
    Done(UploadRecord),
    /// The service answered but did not accept anything.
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
            // Some reports may be left from when it was on.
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

    /// Saves a report. It is sent automatically.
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
                    // Other tracks are paid for differently.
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
                        log::warn!("the service refuses reports; none are sent for this run");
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
                    log::debug!("could not send reports, retrying later: {error}");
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
            // Saved, because the numbers must not be used again.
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
            return Err(unsent(ErrorKind::SignedOut, "the session has changed"));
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

    /// Loads the missing terms of songs. Reports can also be sent without them.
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
            log::debug!("sending reports without the fees of their songs: {error}");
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

    /// If the answer is not a success, no files count as accepted.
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

/// The process ID and the counter are not unique across devices and runs, so
/// the name also contains a random number.
fn file_name(count: u32) -> String {
    let random = u32::from_le_bytes(crypto::random());
    format!("op_{}_{count}_{random}", process::id())
}

/// The cookies of a request, sorted. Each file repeats those it is sent with.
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
    /// Returns the headers in the order in which the official client sends
    /// them.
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
