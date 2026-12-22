//! The list of downloads, on a thread of its own.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use async_executor::{LocalExecutor, Task};
use async_io::Timer;
use blocking::unblock;
use lapis_model::{Album, AlbumId, Download, Error, Quality, Track};
use lapis_store::{Database, Opened, rusqlite};
use serde::{Deserialize, Serialize};

use super::{
    Added, DownloadSettings, DownloadsConfig, DownloadsState,
    job::{DownloadId, Downloaded, FailureKind, Item, Job, JobId, JobState},
    mover::{self, MoveState, Mover, SharedTally},
    transfer,
};
use crate::{
    Failure, Progress, paths,
    records::{self, Records},
    signal::Shown,
    transfers::{Meter, Pace},
    worker::{self, Hub as _},
};

const JOBS: &str = "download_jobs";
const FILES: &str = "download_files";

/// Written down this often in the middle of a file, in bytes: what comes after
/// is loaded again if the power fails.
const CHECKPOINT: u64 = 8 << 20;
/// A file that cannot be reached this many times in a row is given up, so that
/// the others get their turn.
const OUTAGES: u32 = 3;

pub(super) type ProgressMap = Arc<Mutex<HashMap<JobId, Progress>>>;

/// What is written down about a download. Records of older versions have to stay
/// readable: whatever is added here, or to what is in here, needs a default.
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

/// The files that are here.
#[derive(Default)]
pub(super) struct Files {
    pub list: Vec<Arc<Downloaded>>,
    /// Made again when something changed: they are many, and jobs change often.
    shown: Option<Shelf>,
}

/// The files as others see them.
#[derive(Debug, Clone, Default)]
pub(super) struct Shelf {
    pub files: Arc<[Arc<Downloaded>]>,
    /// Where the ones are in it that are not missing.
    pub places: Arc<HashMap<Track, usize>>,
}

impl Files {
    pub fn edit(&mut self) -> &mut Vec<Arc<Downloaded>> {
        self.shown = None;
        &mut self.list
    }

    fn shown(&mut self) -> Shelf {
        let make = || {
            let mut places = HashMap::with_capacity(self.list.len());
            for (at, file) in self.list.iter().enumerate() {
                if !file.missing {
                    places.entry(file.item.track()).or_insert(at);
                }
            }
            Shelf {
                files: self.list.iter().cloned().collect(),
                places: places.into(),
            }
        };
        self.shown.get_or_insert_with(make).clone()
    }
}

#[derive(Default)]
pub(super) struct Lists {
    pub entries: Vec<Entry>,
    pub files: Files,
    pub mover: Option<Mover>,
    /// Taken off the lists, to be put back.
    cancelled: HashMap<JobId, Row>,
    removed: HashMap<DownloadId, Arc<Downloaded>>,
    last_id: u64,
    held: bool,
    stopped: Option<Failure>,
    pub albums: HashMap<AlbumId, Rc<Album>>,
    opened: Option<Opened>,
}

impl Lists {
    pub fn entry(&mut self, id: JobId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn sort_files(&mut self) {
        let files = self.files.edit();
        files.sort_by_key(|file| (file.finished_at, file.id));
    }

    /// For what comes after all others.
    fn last_place(&self) -> i64 {
        let places = self.entries.iter().map(|entry| entry.row.place);
        places.max().map_or(0, |last| last + 1)
    }

    fn next_id(&mut self) -> u64 {
        paths::next_id(&mut self.last_id)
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
    pub tally: SharedTally,
    executor: Weak<LocalExecutor<'static>>,
}

fn load(file: &mut rusqlite::Connection) -> rusqlite::Result<(Records, Records)> {
    Ok((records::all(file, JOBS)?, records::all(file, FILES)?))
}

fn record(row: &impl Serialize) -> Option<String> {
    serde_json::to_string(row)
        .inspect_err(|error| log::error!("a download is not written down: {error}"))
        .ok()
}

impl worker::Hub for Hub {
    fn executor(&self) -> Rc<LocalExecutor<'static>> {
        self.executor.upgrade().expect("this runs on it")
    }

    fn database(&self) -> &Database {
        &self.config.database
    }

    async fn open(self: &Rc<Self>) {
        self.load().await;
        self.show();
        self.spawn(Self::check_files);
    }

    async fn write_all(self: &Rc<Self>) {
        self.save_all(&self.which(None, |_| true));
        let files = self.lists().files.list.clone();
        self.save_files(&files);
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    async fn close(self: &Rc<Self>) {
        self.end_move().await;
        let running: Vec<_> = {
            let lists = self.lists();
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            running.map(|entry| entry.id).collect()
        };
        for id in running {
            self.stop(id, &JobState::Paused);
        }
        let cancelled: Vec<_> = self.lists().cancelled.keys().copied().collect();
        let parts = self.give_up(&cancelled);
        parts.iter().for_each(|part| transfer::discard(part));
        // Everything handed to the database before is done after this.
        let _ = self.config.database.flush().await;
        transfer::remove_parts_dir(&self.settings().folder);
    }
}

impl Hub {
    pub fn new(
        config: DownloadsConfig,
        pace: Pace,
        shown: Arc<Shown<DownloadsState>>,
        progress: ProgressMap,
        tally: SharedTally,
        executor: &Rc<LocalExecutor<'static>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            settings: RefCell::new(config.settings.clone()),
            config,
            pace,
            lists: RefCell::default(),
            shown,
            progress,
            tally,
            executor: Rc::downgrade(executor),
        })
    }

    pub fn lists(&self) -> RefMut<'_, Lists> {
        self.lists.borrow_mut()
    }

    pub fn settings(&self) -> DownloadSettings {
        self.settings.borrow().clone()
    }

    // What is written down.

    async fn load(self: &Rc<Self>) {
        let (loaded, opened) = records::load(&self.config.database, load).await;
        let (jobs, files) = loaded.unwrap_or_default();
        let mut entries: Vec<_> = jobs
            .into_iter()
            .filter_map(|(id, record)| {
                let row = serde_json::from_str::<Row>(&record).ok()?;
                Some(Entry::new(JobId(id), row))
            })
            .collect();
        entries.sort_by_key(|entry| (entry.row.place, entry.id));
        let mut files: Vec<_> = files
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
            let done = steps.into_iter().map(|step| step.filter(there));
            files.iter_mut().for_each(mover::recover);
            (done.collect::<Vec<_>>(), files)
        });
        let (done, files) = done.await;
        let is_moving = files.iter().any(|file| file.moving.is_some());

        let mut lists = self.lists();
        lists.opened = Some(opened);
        // It was not brought to an end.
        lists.mover = is_moving.then(|| Mover::new(MoveState::Paused));
        let ids = entries.iter().map(|entry| entry.id.0);
        lists.last_id = ids
            .chain(files.iter().map(|file| file.id.0))
            .max()
            .unwrap_or(0);
        lists.files.edit().extend(files.into_iter().map(Arc::new));
        lists.sort_files();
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
        &self,
        work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<()> + Send + 'static,
    ) {
        // Whoever has the database tells what went wrong.
        drop(self.config.database.run(work));
    }

    pub fn save(&self, id: JobId) {
        self.save_all(&[id]);
    }

    fn save_all(&self, ids: &[JobId]) {
        let ids: HashSet<_> = ids.iter().collect();
        let rows: Vec<_> = {
            let lists = self.lists();
            let entries = lists.entries.iter().filter(|entry| ids.contains(&entry.id));
            entries
                .filter_map(|entry| Some((entry.id.0, record(&entry.row)?)))
                .collect()
        };
        self.write_rows(JOBS, rows);
    }

    pub fn save_files(&self, files: &[Arc<Downloaded>]) {
        let rows = files
            .iter()
            .filter_map(|file| Some((file.id.0, record(file)?)));
        self.write_rows(FILES, rows.collect());
    }

    fn write_rows(&self, table: &'static str, rows: Records) {
        if rows.is_empty() {
            return;
        }
        self.write(move |file| {
            let change = file.transaction()?;
            for (id, record) in &rows {
                records::put(&change, table, *id, record)?;
            }
            change.commit()
        });
    }

    fn forget(&self, table: &'static str, ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        self.write(move |file| {
            let change = file.transaction()?;
            for id in ids {
                records::delete(&change, table, id)?;
            }
            change.commit()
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
        let jobs = jobs.collect();
        let moving = lists.mover.as_ref();
        let moving = moving.map(|mover| mover.shown(&lists.files.list));
        self.shown.set(DownloadsState {
            loaded: true,
            opened: lists.opened.clone().unwrap_or(Opened::AsLeft),
            jobs,
            shelf: lists.files.shown(),
            moving,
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
            entry.running = Some(self.executor().spawn(async move {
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
            self.drop_jobs(&[id]);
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
        let old = row.replaces;
        let (new, written) = (file.id, record(&file));
        {
            let mut lists = self.lists();
            lists.entries.retain(|entry| entry.id != id);
            let files = lists.files.edit();
            files.retain(|file| Some(file.id) != old);
            files.push(Arc::new(file));
        }
        // All or nothing: without the file, the last step of the job is what
        // tells about it after a restart.
        self.write(move |file| {
            let change = file.transaction()?;
            if let Some(written) = written {
                records::put(&change, FILES, new.0, &written)?;
            }
            if let Some(old) = old {
                records::delete(&change, FILES, old.0)?;
            }
            records::delete(&change, JOBS, id.0)?;
            change.commit()
        });
        self.take_along(new);
    }

    /// Ends the transfer of a download; what has come stays. False if it is
    /// too late for that.
    fn stop(&self, id: JobId, state: &JobState) -> bool {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id).filter(|entry| !entry.finishing) else {
            return false;
        };
        let task = entry.running.take();
        entry.row.state = state.clone();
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

    fn stop_all(&self, ids: &[JobId], state: &JobState) {
        let ids: HashSet<_> = ids.iter().copied().collect();
        let mut running = Vec::new();
        let mut others = Vec::new();
        for entry in &mut self.lists().entries {
            if !ids.contains(&entry.id) {
                continue;
            }
            if entry.running.is_some() {
                running.push(entry.id);
            } else {
                entry.row.state = state.clone();
                others.push(entry.id);
            }
        }
        for id in running {
            self.stop(id, state);
        }
        self.save_all(&others);
    }

    // What the user does.

    pub fn add(self: &Rc<Self>, items: Vec<Item>, quality: Quality) -> Added {
        let mut added = Added::default();
        let mut again = Vec::new();
        {
            let mut lists = self.lists();
            let entries = lists.entries.iter();
            let mut coming: HashMap<_, _> = entries
                .map(|entry| {
                    let stands = !matches!(entry.row.state, JobState::Waiting | JobState::Running);
                    (entry.row.item.key(), stands.then_some(entry.id))
                })
                .collect();
            let files = lists.files.list.iter();
            // One whose file is gone is loaded again in its place.
            let here: HashMap<_, _> = files
                .map(|file| (file.item.key(), file.missing.then_some(file.id)))
                .collect();
            let mut place = lists.last_place();
            for item in items {
                let key = item.key();
                let replaces = here.get(&key).copied();
                if replaces == Some(None) {
                    added.already += 1;
                    continue;
                }
                if let Some(stands) = coming.insert(key, None) {
                    match stands {
                        Some(id) => again.push(id),
                        None => added.coming += 1,
                    }
                    continue;
                }
                let (item, replaces) = (Arc::new(item.plain()), replaces.flatten());
                added
                    .jobs
                    .push(insert(&mut lists, item, quality, replaces, place));
                place += 1;
            }
        }
        self.save_all(&added.jobs);
        if again.is_empty() {
            self.pump();
        } else {
            self.wait_again(&again);
        }
        added.jobs.append(&mut again);
        added
    }

    pub fn redo(self: &Rc<Self>, files: &[DownloadId], quality: Option<Quality>) -> Vec<JobId> {
        let mut jobs = Vec::new();
        {
            let mut lists = self.lists();
            let entries = lists.entries.iter();
            let mut coming: HashSet<_> = entries.map(|entry| entry.row.item.key()).collect();
            let wanted: HashSet<_> = files.iter().collect();
            let files = lists.files.list.iter();
            let files: Vec<_> = files
                .filter(|file| wanted.contains(&file.id))
                .cloned()
                .collect();
            let mut place = lists.last_place();
            for file in files {
                if coming.insert(file.item.key()) {
                    let quality = quality.unwrap_or(file.quality);
                    let (item, replaces) = (file.item.clone(), Some(file.id));
                    jobs.push(insert(&mut lists, item, quality, replaces, place));
                    place += 1;
                }
            }
        }
        self.save_all(&jobs);
        self.pump();
        jobs
    }

    pub fn pause(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        let ids = self.which(ids, |state| {
            matches!(state, JobState::Waiting | JobState::Running)
        });
        self.stop_all(&ids, &JobState::Paused);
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
        let wanted: HashSet<_> = ids.iter().collect();
        for entry in &mut lists.entries {
            if wanted.contains(&entry.id) {
                entry.row.state = JobState::Waiting;
                entry.outages = 0;
            }
        }
        drop(lists);
        self.save_all(ids);
        self.pump();
    }

    fn which(&self, ids: Option<Vec<JobId>>, fits: impl Fn(&JobState) -> bool) -> Vec<JobId> {
        let ids: Option<HashSet<_>> = ids.map(|ids| ids.into_iter().collect());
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
            self.stop(last, &JobState::Waiting);
        }
        self.wait_again(&[id]);
    }

    pub fn cancel(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        let ids = self.which(ids, |_| true);
        let wanted: HashSet<_> = ids.iter().collect();
        let running: Vec<_> = {
            let lists = self.lists();
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            let running = running.map(|entry| entry.id);
            running.filter(|id| wanted.contains(id)).collect()
        };
        for id in running {
            if !self.stop(id, &JobState::Paused)
                && let Some(entry) = self.lists().entry(id)
            {
                entry.cancelled = true;
            }
        }
        self.drop_jobs(&ids);
        self.pump();
    }

    /// Takes those off the list that nothing is done for at the moment. What
    /// has come of them stays as long as the user may think better of it.
    fn drop_jobs(self: &Rc<Self>, ids: &[JobId]) {
        let ids: HashSet<_> = ids.iter().collect();
        let gone: Vec<JobId> = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let stopped = lists.stopped.as_ref().map(|failure| failure.kind);
            let is_why = |entry: &Entry| match &entry.row.state {
                JobState::Failed(failure) => Some(failure.kind) == stopped,
                _ => false,
            };
            let had_why = lists.entries.iter().any(is_why);
            let gone = |entry: &mut Entry| ids.contains(&entry.id) && entry.running.is_none();
            let gone = lists.entries.extract_if(.., gone);
            let gone = gone.map(|entry| {
                lists.cancelled.insert(entry.id, entry.row);
                entry.id
            });
            let gone = gone.collect();
            if lists.entries.is_empty() || had_why && !lists.entries.iter().any(is_why) {
                // Nothing is left to try again for the others.
                lists.stopped = None;
            }
            gone
        };
        self.forget(JOBS, gone.iter().map(|id| id.0).collect());
        if gone.is_empty() {
            return;
        }
        self.spawn(async move |hub| {
            Timer::after(hub.pace.regret).await;
            let parts = hub.give_up(&gone);
            if !parts.is_empty() {
                unblock(move || parts.iter().for_each(|part| transfer::discard(part))).await;
            }
        });
    }

    /// Those of them that are still cancelled begin again if they are taken
    /// back. Answers with what had come of them.
    fn give_up(&self, ids: &[JobId]) -> Vec<PathBuf> {
        let mut lists = self.lists();
        let mut parts = Vec::new();
        for id in ids {
            if let Some(row) = lists.cancelled.get_mut(id) {
                parts.extend(row.part.take());
                row.done = 0;
                row.last_step = None;
            }
        }
        parts
    }

    /// Takes back a cancellation.
    pub fn restore_jobs(self: &Rc<Self>, ids: Vec<JobId>) {
        {
            let mut lists = self.lists();
            for id in &ids {
                if let Some(mut row) = lists.cancelled.remove(id) {
                    row.state = JobState::Waiting;
                    lists.entries.push(Entry::new(*id, row));
                } else if let Some(entry) = lists.entry(*id) {
                    entry.cancelled = false;
                }
            }
        }
        self.save_all(&ids);
        self.pump();
    }

    pub fn hold(self: &Rc<Self>, held: bool) {
        self.lists().held = held;
        if held {
            let running = self.which(None, |state| *state == JobState::Running);
            self.stop_all(&running, &JobState::Waiting);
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
            // They begin again in the new one, with what has come so far.
            let running = self.which(None, |state| *state == JobState::Running);
            self.stop_all(&running, &JobState::Waiting);
        }
        let too_many: Vec<_> = {
            let lists = self.lists();
            let running = lists.entries.iter().filter(|entry| entry.running.is_some());
            let mut running: Vec<_> = running.collect();
            running.sort_by_key(|entry| (entry.row.place, entry.id));
            running.iter().skip(limit).map(|entry| entry.id).collect()
        };
        self.stop_all(&too_many, &JobState::Waiting);
        self.pump();
    }

    // Files that are here.

    pub async fn check_files(self: Rc<Self>) {
        let files = self.lists().files.list.clone();
        let there = unblock(move || {
            let there = files.into_iter().map(|file| {
                let is_there = file.path.is_file();
                (file.id, (file.path.clone(), is_there))
            });
            there.collect::<HashMap<_, _>>()
        });
        let there = there.await;
        let mut changed = false;
        for file in self.lists().files.edit() {
            // It may have been moved meanwhile.
            let there = there.get(&file.id).filter(|(path, _)| *path == file.path);
            let Some((_, is_there)) = there else {
                continue;
            };
            let missing = !is_there;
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
        self.keep_from_moving(ids).await;
        let wanted: HashSet<_> = ids.iter().collect();
        let removed: Vec<_> = {
            let mut lists = self.lists();
            let files = lists.files.edit();
            let removed = files.extract_if(.., |file| wanted.contains(&file.id));
            let removed: Vec<_> = removed.collect();
            let known = removed.iter().map(|file| (file.id, file.clone()));
            lists.removed.extend(known);
            removed
        };
        self.forget(FILES, removed.iter().map(|file| file.id.0).collect());
        self.show();
        if !recycle {
            return Vec::new();
        }
        let files = removed.clone();
        let kept = unblock(move || paths::recycle(all_paths(&files))).await;
        let kept = failures(&removed, kept);
        self.put_back(kept.iter().map(|(id, _)| *id));
        kept
    }

    pub async fn restore(self: Rc<Self>, ids: Vec<DownloadId>) -> Vec<(DownloadId, Error)> {
        let removed: Vec<_> = {
            let lists = self.lists();
            let files = ids.iter().filter_map(|id| lists.removed.get(id));
            files.cloned().collect()
        };
        let files = removed.clone();
        let failed = unblock(move || paths::unrecycle(all_paths(&files))).await;
        self.put_back(ids.into_iter());
        self.spawn(Self::check_files);
        failures(&removed, failed)
    }

    fn put_back(&self, ids: impl Iterator<Item = DownloadId>) {
        let back: Vec<_> = {
            let mut lists = self.lists();
            let back: Vec<_> = ids.filter_map(|id| lists.removed.remove(&id)).collect();
            lists.files.edit().extend(back.iter().cloned());
            lists.sort_files();
            back
        };
        self.save_files(&back);
        self.show();
    }

    pub fn file(&self, id: DownloadId) -> Option<Arc<Downloaded>> {
        let lists = self.lists();
        lists.files.list.iter().find(|file| file.id == id).cloned()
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
    place: i64,
) -> JobId {
    let id = JobId(lists.next_id());
    let row = Row {
        item,
        quality,
        state: JobState::Waiting,
        place,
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

/// The files that belong to downloads. The lyrics beside a song may be somebody
/// else's.
pub(super) fn all_paths(files: &[Arc<Downloaded>]) -> Vec<PathBuf> {
    let lyrics = files.iter().filter(|file| file.lyrics);
    let lyrics = lyrics.map(|file| file.path.with_extension("lrc"));
    let files = files.iter().map(|file| file.path.to_path_buf());
    files.chain(lyrics).collect()
}

/// Which downloads it is that something went wrong with. Lost lyrics are no
/// great loss.
fn failures(files: &[Arc<Downloaded>], failed: Vec<(PathBuf, Error)>) -> Vec<(DownloadId, Error)> {
    let ids: HashMap<_, _> = files.iter().map(|file| (&*file.path, file.id)).collect();
    let failed = failed.into_iter();
    failed
        .filter_map(|(path, error)| Some((*ids.get(&*path)?, error)))
        .collect()
}
