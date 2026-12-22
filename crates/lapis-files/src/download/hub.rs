//! The list of downloads, on a thread of its own.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_channel::Receiver;
use async_executor::{LocalExecutor, Task};
use async_io::Timer;
use blocking::unblock;
use lapis_model::{Album, AlbumId, Download, Error, ErrorKind, Quality, Result};
use lapis_store::{Opened, Reply, rusqlite};
use serde::{Deserialize, Serialize};

use super::{
    Added, DownloadSettings, DownloadsConfig, DownloadsState,
    job::{DownloadId, Downloaded, Failure, FailureKind, Item, Job, JobId, JobState, Progress},
    transfer,
};
use crate::{paths, signal::Shown};

/// Written down this often in the middle of a file, in bytes: what comes after
/// is loaded again if the power fails.
const CHECKPOINT: u64 = 8 << 20;
/// Speed is that of these last seconds.
const SPEED_OVER: Duration = Duration::from_secs(4);
/// A file that cannot be reached this many times in a row is given up, so that
/// the others get their turn.
const OUTAGES: u32 = 3;

pub(super) type Work = Box<dyn FnOnce(&Rc<Hub>) + Send>;
pub(super) type ProgressMap = Arc<Mutex<HashMap<JobId, Progress>>>;

/// Waiting times, shorter in tests.
#[derive(Debug, Clone, Copy)]
pub(super) struct Pace {
    /// Before a broken transfer is taken up again, and longer every time.
    pub retry: Duration,
    /// Before the service is tried again after it could not be reached.
    pub outage: Duration,
}

/// What is written down about a download.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Row {
    pub item: Arc<Item>,
    pub quality: Quality,
    pub state: JobState,
    /// The first to come has the lowest.
    place: i64,
    /// The file as the service describes it.
    pub size: u64,
    pub md5: Option<Arc<str>>,
    /// Where the bytes are that came so far, and how many are safe there.
    pub part: Option<PathBuf>,
    pub done: u64,
    /// Noted before the file gets its final name. If it is there after a
    /// restart, the download was done.
    pub last_step: Option<Downloaded>,
    /// The file that this one is to take the place of.
    pub replaces: Option<DownloadId>,
}

pub(super) struct Entry {
    pub id: JobId,
    pub row: Row,
    /// Where to get it from, and since when that is known.
    pub address: Option<(Download, Instant)>,
    outages: u32,
    running: Option<Task<()>>,
    /// All of it is here and it gets its final form. That is not interrupted.
    pub finishing: bool,
    pub cancelled: bool,
    meter: Meter,
}

impl Entry {
    fn new(id: JobId, row: Row) -> Self {
        Self {
            id,
            row,
            address: None,
            outages: 0,
            running: None,
            finishing: false,
            cancelled: false,
            meter: Meter::default(),
        }
    }
}

#[derive(Default)]
struct Meter(VecDeque<(Instant, u64)>);

impl Meter {
    fn add(&mut self, bytes: u64) {
        let now = Instant::now();
        match self.0.back_mut() {
            Some((at, sum)) if now.duration_since(*at) < SPEED_OVER / 16 => *sum += bytes,
            _ => self.0.push_back((now, bytes)),
        }
        while self
            .0
            .front()
            .is_some_and(|(at, _)| now.duration_since(*at) > SPEED_OVER)
        {
            self.0.pop_front();
        }
    }

    fn speed(&self) -> u64 {
        let Some((first, _)) = self.0.front() else {
            return 0;
        };
        let sum: u64 = self.0.iter().map(|(_, bytes)| bytes).sum();
        // Not a wild guess from the first few bytes.
        let time = first.elapsed().max(SPEED_OVER / 8);
        (sum as f64 / time.as_secs_f64()) as u64
    }
}

#[derive(Default)]
pub(super) struct Lists {
    pub entries: Vec<Entry>,
    files: Vec<Arc<Downloaded>>,
    /// Taken off the lists, to be put back.
    cancelled: HashMap<JobId, Row>,
    removed: HashMap<DownloadId, Arc<Downloaded>>,
    last_id: u64,
    held: bool,
    stopped: Option<Failure>,
    pub albums: HashMap<AlbumId, Rc<Album>>,
    rewritten: bool,
    opened: Option<Opened>,
}

impl Lists {
    pub fn entry(&mut self, id: JobId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn next_id(&mut self) -> u64 {
        self.last_id = (self.last_id + 1).max(paths::now().max(0) as u64);
        self.last_id
    }
}

pub(super) struct Hub {
    pub config: DownloadsConfig,
    pub pace: Pace,
    settings: RefCell<DownloadSettings>,
    /// Never borrowed while something is waited for.
    lists: RefCell<Lists>,
    shown: Arc<Shown<DownloadsState>>,
    progress: ProgressMap,
    executor: Rc<LocalExecutor<'static>>,
}

type Loaded = (Vec<(u64, String)>, Vec<(u64, String)>);

fn load(file: &mut rusqlite::Connection) -> rusqlite::Result<Loaded> {
    let all = |table| {
        let mut statement = file.prepare(table)?;
        let rows =
            statement.query_map([], |row| Ok((row.get::<_, i64>(0)? as u64, row.get(1)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    };
    Ok((
        all("SELECT id, record FROM download_jobs")?,
        all("SELECT id, record FROM download_files")?,
    ))
}

impl Hub {
    pub fn new(
        config: DownloadsConfig,
        pace: Pace,
        shown: Arc<Shown<DownloadsState>>,
        progress: ProgressMap,
        executor: Rc<LocalExecutor<'static>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            settings: RefCell::new(config.settings.clone()),
            config,
            pace,
            lists: RefCell::default(),
            shown,
            progress,
            executor,
        })
    }

    /// Works until the other end of `inbox` is closed.
    pub async fn run(self: Rc<Self>, inbox: Receiver<Work>) {
        self.load().await;
        self.show();
        self.spawn(Self::check_files);
        while let Ok(work) = inbox.recv().await {
            work(&self);
        }
        let running: Vec<_> = {
            let mut lists = self.lists();
            let running = lists
                .entries
                .iter_mut()
                .filter(|entry| entry.running.is_some());
            running.map(|entry| entry.id).collect()
        };
        for id in running {
            self.stop(id, JobState::Paused);
        }
        // Everything handed to the database before is done after this.
        let _ = self.config.database.flush().await;
    }

    pub fn spawn<F: Future<Output = ()> + 'static>(
        self: &Rc<Self>,
        work: impl FnOnce(Rc<Self>) -> F,
    ) {
        self.executor.spawn(work(self.clone())).detach();
    }

    pub fn lists(&self) -> RefMut<'_, Lists> {
        self.lists.borrow_mut()
    }

    pub fn settings(&self) -> DownloadSettings {
        self.settings.borrow().clone()
    }

    // What is written down.

    async fn load(self: &Rc<Self>) {
        let database = &self.config.database;
        let mut loaded = database.run(load).await;
        if loaded.is_err() {
            // The first try may have found out that the file is damaged. There
            // is another one now.
            loaded = database.run(load).await;
        }
        let opened = database.opened().await.ok();
        let (jobs, files) = loaded.unwrap_or_default();
        let mut entries: Vec<_> = jobs
            .into_iter()
            .filter_map(|(id, record)| {
                let row = serde_json::from_str::<Row>(&record).ok()?;
                Some(Entry::new(JobId(id), row))
            })
            .collect();
        entries.sort_by_key(|entry| (entry.row.place, entry.id));
        let files: Vec<_> = files
            .into_iter()
            .filter_map(|(_, record)| serde_json::from_str::<Downloaded>(&record).ok())
            .collect();

        // The program may have been stopped in the last moment.
        let steps = entries.iter().map(|entry| entry.row.last_step.clone());
        let steps: Vec<_> = steps.collect();
        let done = unblock(move || {
            let there = |file: &Downloaded| {
                fs::metadata(&file.path).is_ok_and(|meta| meta.len() == file.size)
            };
            steps
                .into_iter()
                .map(|step| step.filter(there))
                .collect::<Vec<_>>()
        });
        let done = done.await;

        let mut lists = self.lists();
        lists.opened = opened;
        let ids = entries.iter().map(|entry| entry.id.0);
        lists.last_id = ids
            .chain(files.iter().map(|file| file.id.0))
            .max()
            .unwrap_or(0);
        lists.files = files.into_iter().map(Arc::new).collect();
        lists.files.sort_by_key(|file| (file.finished_at, file.id));
        let mut finished = Vec::new();
        for (mut entry, done) in entries.into_iter().zip(done) {
            if let Some(file) = done {
                finished.push((entry.id, entry.row, file));
                continue;
            }
            if matches!(entry.row.state, JobState::Waiting | JobState::Running) {
                entry.row.state = JobState::Paused;
            }
            lists.entries.push(entry);
        }
        drop(lists);
        for (id, row, file) in finished {
            self.keep(id, &row, file);
        }
    }

    fn write(
        self: &Rc<Self>,
        work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<()> + Send + 'static,
    ) {
        let reply = self.config.database.run(work);
        self.spawn(|hub| hub.watch_write(reply));
    }

    /// When writing fails, the records may have been damaged and started anew.
    async fn watch_write(self: Rc<Self>, reply: Reply<()>) {
        if reply.await.is_ok() || std::mem::replace(&mut self.lists().rewritten, true) {
            return;
        }
        let ids: Vec<_> = self.lists().entries.iter().map(|entry| entry.id).collect();
        ids.into_iter().for_each(|id| self.save(id));
        let files = self.lists().files.clone();
        files.iter().for_each(|file| self.save_file(file));
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    pub fn save(self: &Rc<Self>, id: JobId) {
        let record = match self.lists().entry(id) {
            Some(entry) => serde_json::to_string(&entry.row),
            None => return,
        };
        match record {
            Ok(record) => self.write(move |file| {
                let row = (id.0 as i64, record);
                file.execute("INSERT OR REPLACE INTO download_jobs VALUES (?, ?)", row)?;
                Ok(())
            }),
            Err(error) => log::error!("a download is not written down: {error}"),
        }
    }

    fn save_file(self: &Rc<Self>, downloaded: &Downloaded) {
        let id = downloaded.id.0 as i64;
        let Ok(record) = serde_json::to_string(downloaded) else {
            return;
        };
        self.write(move |file| {
            let row = (id, record);
            file.execute("INSERT OR REPLACE INTO download_files VALUES (?, ?)", row)?;
            Ok(())
        });
    }

    fn forget(self: &Rc<Self>, table: &'static str, id: u64) {
        self.write(move |file| {
            file.execute(&format!("DELETE FROM {table} WHERE id = ?"), [id as i64])?;
            Ok(())
        });
    }

    // What is shown.

    pub fn show(&self) {
        let mut lists = self.lists();
        lists
            .entries
            .sort_by_key(|entry| (entry.row.place, entry.id));
        let mut progress = HashMap::new();
        for entry in &lists.entries {
            let running = entry.row.state == JobState::Running;
            let now = Progress {
                done: entry.row.done,
                size: entry.row.size,
                speed: if running { entry.meter.speed() } else { 0 },
            };
            progress.insert(entry.id, now);
        }
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
        let jobs = lists.entries.iter().map(|entry| {
            Arc::new(Job {
                id: entry.id,
                item: entry.row.item.clone(),
                quality: entry.row.quality,
                state: entry.row.state.clone(),
            })
        });
        self.shown.set(DownloadsState {
            loaded: true,
            opened: lists.opened.clone().unwrap_or(Opened::AsLeft),
            jobs: jobs.collect(),
            files: lists.files.iter().cloned().collect(),
            stopped: lists.stopped.clone(),
            held: lists.held,
            folder: self.settings.borrow().folder.clone(),
        });
    }

    /// Bytes arrived and are in the file.
    pub fn advance(self: &Rc<Self>, id: JobId, bytes: u64) -> bool {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id) else {
            return false;
        };
        let before = entry.row.done;
        entry.row.done += bytes;
        entry.outages = 0;
        entry.meter.add(bytes);
        let now = Progress {
            done: entry.row.done,
            size: entry.row.size,
            speed: entry.meter.speed(),
        };
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.insert(id, now);
        before / CHECKPOINT != now.done / CHECKPOINT
    }

    // Going on.

    /// Starts what can be started.
    pub fn pump(self: &Rc<Self>) {
        let limit = self.settings.borrow().at_once.clamp(1, 5);
        loop {
            let mut lists = self.lists();
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            if lists.held || lists.stopped.is_some() || running.count() >= limit {
                break;
            }
            let waiting = lists
                .entries
                .iter_mut()
                .filter(|entry| entry.row.state == JobState::Waiting && entry.running.is_none());
            let Some(entry) = waiting.min_by_key(|entry| (entry.row.place, entry.id)) else {
                break;
            };
            let id = entry.id;
            entry.row.state = JobState::Running;
            entry.meter = Meter::default();
            let hub = self.clone();
            entry.running = Some(self.executor.spawn(async move {
                let result = transfer::run(&hub, id).await;
                hub.finish(id, result);
            }));
            drop(lists);
            self.save(id);
        }
        self.show();
    }

    fn finish(self: &Rc<Self>, id: JobId, result: Result<Downloaded, Failure>) {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id) else {
            return;
        };
        // This runs in it. It has nothing more to do.
        if let Some(task) = entry.running.take() {
            task.detach();
        }
        entry.finishing = false;
        if entry.cancelled {
            drop(lists);
            self.drop_job(id);
            self.pump();
            return;
        }
        match result {
            Ok(file) => {
                let row = entry.row.clone();
                drop(lists);
                self.keep(id, &row, file);
            }
            Err(failure) => {
                log::warn!("a download failed: {:?}: {}", failure.kind, failure.detail);
                let unreachable = failure.kind == FailureKind::Network && {
                    entry.outages += 1;
                    entry.outages <= OUTAGES
                };
                entry.row.state = match failure.kind {
                    _ if unreachable => JobState::Waiting,
                    FailureKind::SignedOut => JobState::Waiting,
                    _ => JobState::Failed(failure.clone()),
                };
                if unreachable || failure.kind.stops_all() {
                    lists.stopped = Some(failure);
                }
                drop(lists);
                self.save(id);
                if unreachable {
                    self.spawn(Self::try_again_later);
                }
            }
        }
        self.pump();
    }

    async fn try_again_later(self: Rc<Self>) {
        Timer::after(self.pace.outage).await;
        {
            let mut lists = self.lists();
            let network = |failure: &Failure| failure.kind == FailureKind::Network;
            if !lists.stopped.as_ref().is_some_and(network) {
                return;
            }
            lists.stopped = None;
        }
        self.pump();
    }

    /// A download is done.
    fn keep(self: &Rc<Self>, id: JobId, row: &Row, file: Downloaded) {
        self.lists().entries.retain(|entry| entry.id != id);
        self.forget("download_jobs", id.0);
        if let Some(old) = row.replaces {
            self.lists().files.retain(|file| file.id != old);
            self.forget("download_files", old.0);
        }
        self.save_file(&file);
        self.lists().files.push(Arc::new(file));
    }

    /// Ends the transfer of a download; what has come stays. False if it is
    /// too late for that.
    fn stop(self: &Rc<Self>, id: JobId, state: JobState) -> bool {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id).filter(|entry| !entry.finishing) else {
            return false;
        };
        let task = entry.running.take();
        entry.row.state = state;
        let part = entry.row.part.clone().filter(|_| task.is_some());
        drop(lists);
        drop(task);
        if let Some(part) = part {
            // Nobody writes to it any more, but not all may be on the disk.
            let synced = fs::File::options()
                .write(true)
                .open(part)
                .and_then(|file| file.sync_all());
            if let Err(error) = synced {
                log::warn!("a paused download may be lost: {error}");
            }
        }
        self.save(id);
        true
    }

    // What the user does.

    pub fn add(self: &Rc<Self>, items: Vec<Item>, quality: Quality) -> Added {
        let mut added = Added::default();
        for item in items {
            let mut lists = self.lists();
            let coming = lists
                .entries
                .iter()
                .any(|entry| entry.row.item.is_same(&item));
            let mut files = lists.files.iter();
            if coming || files.any(|file| !file.missing && file.item.is_same(&item)) {
                added.already += 1;
                continue;
            }
            // One whose file is gone is loaded again in its place.
            let gone = lists.files.iter().find(|file| file.item.is_same(&item));
            let replaces = gone.map(|file| file.id);
            added.jobs.push(insert(
                &mut lists,
                Arc::new(item.plain()),
                quality,
                replaces,
            ));
        }
        added.jobs.iter().for_each(|id| self.save(*id));
        self.pump();
        added
    }

    pub fn redo(self: &Rc<Self>, files: &[DownloadId], quality: Option<Quality>) -> Vec<JobId> {
        let mut lists = self.lists();
        let mut jobs = Vec::new();
        for id in files {
            let Some(file) = lists.files.iter().find(|file| file.id == *id).cloned() else {
                continue;
            };
            let coming = |entry: &Entry| entry.row.item.is_same(&file.item);
            if !lists.entries.iter().any(coming) {
                let quality = quality.unwrap_or(file.quality);
                jobs.push(insert(&mut lists, file.item.clone(), quality, Some(*id)));
            }
        }
        drop(lists);
        jobs.iter().for_each(|id| self.save(*id));
        self.pump();
        jobs
    }

    pub fn pause(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        for id in self.which(ids, |state| {
            matches!(state, JobState::Waiting | JobState::Running)
        }) {
            self.stop(id, JobState::Paused);
        }
        self.pump();
    }

    pub fn resume(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        let all = ids.is_none();
        let ids = self.which(ids, |state| match state {
            JobState::Paused => true,
            JobState::Failed(_) => !all,
            JobState::Waiting | JobState::Running => false,
        });
        self.wait_again(&ids);
    }

    pub fn retry_failed(self: &Rc<Self>) {
        let ids = self.which(
            None,
            |state| matches!(state, JobState::Failed(failure) if failure.kind.can_retry()),
        );
        self.wait_again(&ids);
    }

    fn wait_again(self: &Rc<Self>, ids: &[JobId]) {
        let mut lists = self.lists();
        // Whatever it was, the user thinks that it is better now.
        lists.stopped = None;
        for id in ids {
            if let Some(entry) = lists.entry(*id) {
                entry.row.state = JobState::Waiting;
                entry.outages = 0;
            }
        }
        drop(lists);
        ids.iter().for_each(|id| self.save(*id));
        self.pump();
    }

    fn which(&self, ids: Option<Vec<JobId>>, fits: impl Fn(&JobState) -> bool) -> Vec<JobId> {
        let lists = self.lists();
        let wanted = |entry: &&Entry| {
            fits(&entry.row.state) && ids.as_ref().is_none_or(|ids| ids.contains(&entry.id))
        };
        lists
            .entries
            .iter()
            .filter(wanted)
            .map(|entry| entry.id)
            .collect()
    }

    /// Loads this one now, if need be instead of another.
    pub fn first(self: &Rc<Self>, id: JobId) {
        let limit = self.settings.borrow().at_once.clamp(1, 5);
        let last = {
            let mut lists = self.lists();
            let first = lists.entries.iter().map(|entry| entry.row.place).min();
            let Some(entry) = lists.entry(id).filter(|entry| entry.running.is_none()) else {
                return;
            };
            entry.row.place = first.unwrap_or(0) - 1;
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            let running: Vec<_> = running.collect();
            let can_stop = running.iter().filter(|entry| !entry.finishing);
            let last = can_stop.max_by_key(|entry| (entry.row.place, entry.id));
            last.map(|entry| entry.id)
                .filter(|_| running.len() >= limit)
        };
        if let Some(last) = last {
            self.stop(last, JobState::Waiting);
        }
        self.wait_again(&[id]);
    }

    pub fn cancel(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        for id in self.which(ids, |_| true) {
            if self.stop(id, JobState::Paused) {
                self.drop_job(id);
            } else if let Some(entry) = self.lists().entry(id) {
                entry.cancelled = true;
            }
        }
        self.pump();
    }

    fn drop_job(self: &Rc<Self>, id: JobId) {
        let mut lists = self.lists();
        let Some(at) = lists.entries.iter().position(|entry| entry.id == id) else {
            return;
        };
        let mut row = lists.entries.remove(at).row;
        let part = row.part.take();
        row.done = 0;
        row.last_step = None;
        lists.cancelled.insert(id, row);
        drop(lists);
        self.forget("download_jobs", id.0);
        if let Some(part) = part {
            unblock(move || transfer::remove_part(&part)).detach();
        }
    }

    /// Takes back a cancellation. Those start from the beginning.
    pub fn restore_jobs(self: &Rc<Self>, ids: Vec<JobId>) {
        for id in ids {
            let mut lists = self.lists();
            if let Some(entry) = lists.entry(id) {
                entry.cancelled = false;
                continue;
            }
            let Some(mut row) = lists.cancelled.remove(&id) else {
                continue;
            };
            row.state = JobState::Waiting;
            lists.entries.push(Entry::new(id, row));
            drop(lists);
            self.save(id);
        }
        self.pump();
    }

    pub fn hold(self: &Rc<Self>, held: bool) {
        self.lists().held = held;
        if held {
            for id in self.which(None, |state| *state == JobState::Running) {
                self.stop(id, JobState::Waiting);
            }
        } else {
            // Something is different now.
            self.lists().stopped = None;
        }
        self.pump();
    }

    pub fn set_settings(self: &Rc<Self>, settings: DownloadSettings) {
        let old = self.settings.replace(settings);
        let limit = self.settings.borrow().at_once.clamp(1, 5);
        if old.folder != self.settings.borrow().folder {
            self.lists().stopped = None;
        }
        let too_many: Vec<_> = {
            let lists = self.lists();
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            let mut running: Vec<_> = running.collect();
            running.sort_by_key(|entry| (entry.row.place, entry.id));
            running.iter().skip(limit).map(|entry| entry.id).collect()
        };
        for id in too_many {
            self.stop(id, JobState::Waiting);
        }
        self.pump();
    }

    // Files that are here.

    pub async fn check_files(self: Rc<Self>) {
        let files = self.lists().files.clone();
        let there = unblock(move || {
            let there = files.iter().map(|file| (file.id, file.path.is_file()));
            there.collect::<HashMap<_, _>>()
        });
        let there = there.await;
        let mut changed = false;
        for file in &mut self.lists().files {
            let missing = there.get(&file.id).is_some_and(|there| !there);
            if file.missing != missing {
                Arc::make_mut(file).missing = missing;
                changed = true;
            }
        }
        if changed {
            self.show();
        }
    }

    pub async fn remove(
        self: &Rc<Self>,
        ids: &[DownloadId],
        recycle: bool,
    ) -> Vec<(DownloadId, Error)> {
        let removed: Vec<_> = {
            let mut lists = self.lists();
            let removed = lists.files.extract_if(.., |file| ids.contains(&file.id));
            removed.collect()
        };
        for file in &removed {
            self.forget("download_files", file.id.0);
            self.lists().removed.insert(file.id, file.clone());
        }
        self.show();
        if !recycle {
            return Vec::new();
        }
        let files: Vec<_> = removed.iter().map(|file| file.path.to_path_buf()).collect();
        let kept = unblock(move || paths::recycle(with_lyrics(files))).await;
        let kept: Vec<_> = kept
            .into_iter()
            .filter_map(|(path, error)| {
                let file = removed.iter().find(|file| *file.path == *path)?;
                Some((file.id, error))
            })
            .collect();
        self.put_back(kept.iter().map(|(id, _)| *id));
        kept
    }

    pub async fn restore(self: Rc<Self>, ids: Vec<DownloadId>) -> Result<()> {
        let paths: Vec<_> = {
            let lists = self.lists();
            let files = ids.iter().filter_map(|id| lists.removed.get(id));
            files.map(|file| file.path.to_path_buf()).collect()
        };
        let result = unblock(move || {
            let result = paths::unrecycle(&paths);
            for path in &paths {
                // Not every one has any.
                let _ = paths::unrecycle(&[path.with_extension("lrc")]);
            }
            result
        })
        .await;
        self.put_back(ids.into_iter());
        self.spawn(Self::check_files);
        result.or_else(|error| match error.kind {
            ErrorKind::NotFound => Ok(()),
            _ => Err(error),
        })
    }

    fn put_back(self: &Rc<Self>, ids: impl Iterator<Item = DownloadId>) {
        for id in ids {
            let Some(file) = self.lists().removed.remove(&id) else {
                continue;
            };
            self.save_file(&file);
            self.lists().files.push(file);
        }
        self.lists()
            .files
            .sort_by_key(|file| (file.finished_at, file.id));
        self.show();
    }

    pub fn file(&self, id: DownloadId) -> Option<Arc<Downloaded>> {
        let lists = self.lists();
        lists.files.iter().find(|file| file.id == id).cloned()
    }

    pub fn new_download_id(&self) -> DownloadId {
        DownloadId(self.lists().next_id())
    }
}

fn insert(
    lists: &mut Lists,
    item: Arc<Item>,
    quality: Quality,
    replaces: Option<DownloadId>,
) -> JobId {
    let id = JobId(lists.next_id());
    let last = lists.entries.iter().map(|entry| entry.row.place).max();
    let row = Row {
        item,
        quality,
        state: JobState::Waiting,
        place: last.map_or(0, |last| last + 1),
        size: 0,
        md5: None,
        part: None,
        done: 0,
        last_step: None,
        replaces,
    };
    lists.entries.push(Entry::new(id, row));
    id
}

/// The lyrics beside a song belong to it.
pub(super) fn with_lyrics(files: Vec<PathBuf>) -> Vec<PathBuf> {
    let lyrics = |file: &Path| {
        let lyrics = file.with_extension("lrc");
        lyrics.is_file().then_some(lyrics)
    };
    let lyrics: Vec<_> = files.iter().filter_map(|file| lyrics(file)).collect();
    [files, lyrics].concat()
}
