//! The list of uploads, on a thread of its own.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, Mutex, PoisonError},
};

use async_executor::{LocalExecutor, Task};
use async_io::Timer;
use blocking::unblock;
use futures_lite::StreamExt;
use lapis_model::{Cloud, CloudFile, CloudSpace, ErrorKind, FileTags, Upload, UploadStep, UserId};
use lapis_store::{Database, Opened, rusqlite};
use serde::{Deserialize, Serialize};

use super::{
    ENDINGS, UploadFailureKind as Kind, UploadId, UploadJob, UploadState, Uploaded, UploadsAdded,
    UploadsConfig, UploadsState,
};
use crate::{
    Failure, Progress,
    note::Note,
    paths,
    records::{self, Records},
    signal::Shown,
    tags::{self, FileInfo},
    transfers::{Meter, Pace},
    worker::{self, Hub as _},
};

const JOBS: &str = "upload_jobs";
/// A file that cannot be sent this many times in a row is given up, so that the
/// others get their turn.
const OUTAGES: u32 = 3;
/// How many files the service may be busy with before no more are sent.
const PROCESSING: usize = 4;
/// More than any drive has, for a list that does not end.
const PAGES: usize = 5000;

pub(super) type ProgressMap = Arc<Mutex<HashMap<UploadId, Progress>>>;

type Outcome<T> = Result<T, Failure<Kind>>;

/// What a file is known by in the drive: its name, in lower case, and its size.
type Key = (String, u64);

fn key(path: &Path, size: u64) -> Key {
    let name = path.file_name().unwrap_or_default();
    (name.to_string_lossy().to_lowercase(), size)
}

/// What is written down about an upload. Records of older versions have to stay
/// readable: whatever is added here needs a default.
#[derive(Clone, Serialize, Deserialize)]
struct Row {
    account: UserId,
    path: Arc<Path>,
    size: u64,
    state: UploadState,
    /// The first to go has the lowest.
    place: i64,
}

struct Entry {
    id: UploadId,
    row: Row,
    sent: u64,
    /// The most of it that ever was there. What comes up to here may only have
    /// been found there.
    most: u64,
    outages: u32,
    running: Option<Task<()>>,
    meter: Meter,
}

impl Entry {
    fn new(id: UploadId, row: Row) -> Self {
        Self {
            id,
            row,
            sent: 0,
            most: 0,
            outages: 0,
            running: None,
            meter: Meter::default(),
        }
    }

    fn key(&self) -> Key {
        key(&self.row.path, self.row.size)
    }

    fn progress(&self) -> Progress {
        let running = self.row.state == UploadState::Running;
        Progress {
            done: self.sent,
            size: self.row.size,
            speed: if running { self.meter.speed() } else { 0 },
        }
    }
}

struct Drive {
    files: HashMap<Key, CloudFile>,
    space: CloudSpace,
}

#[derive(Default)]
struct Lists {
    entries: Vec<Entry>,
    finished: Vec<Arc<Uploaded>>,
    /// Taken off the list, to be put back.
    cancelled: HashMap<UploadId, Row>,
    last_id: u64,
    held: bool,
    stopped: Option<Failure<Kind>>,
    /// Not known, or no longer.
    drive: Option<Drive>,
    looking: Option<Task<()>>,
    opened: Option<Opened>,
}

impl Lists {
    fn entry(&mut self, id: UploadId) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    fn next_id(&mut self) -> UploadId {
        UploadId(paths::next_id(&mut self.last_id))
    }

    fn forget_drive(&mut self) {
        self.drive = None;
        self.looking = None;
    }
}

pub(super) struct Hub {
    config: UploadsConfig,
    pace: Pace,
    at_once: RefCell<usize>,
    /// Never borrowed while something is waited for.
    lists: RefCell<Lists>,
    shown: Arc<Shown<UploadsState>>,
    progress: ProgressMap,
    executor: Weak<LocalExecutor<'static>>,
}

fn load(file: &mut rusqlite::Connection) -> rusqlite::Result<Records> {
    records::all(file, JOBS)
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
    }

    async fn write_all(self: &Rc<Self>) {
        self.save(&self.which(None, |_| true));
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    async fn close(self: &Rc<Self>) {
        let running = self.which(None, |state| {
            matches!(state, UploadState::Running | UploadState::Processing)
        });
        self.stop(&running, &UploadState::Paused);
        // Everything handed to the database before is done after this.
        let _ = self.config.database.flush().await;
    }
}

impl Hub {
    pub fn new(
        config: UploadsConfig,
        pace: Pace,
        shown: Arc<Shown<UploadsState>>,
        progress: ProgressMap,
        executor: &Rc<LocalExecutor<'static>>,
    ) -> Rc<Self> {
        Rc::new(Self {
            at_once: RefCell::new(config.at_once),
            config,
            pace,
            lists: RefCell::default(),
            shown,
            progress,
            executor: Rc::downgrade(executor),
        })
    }

    fn lists(&self) -> RefMut<'_, Lists> {
        self.lists.borrow_mut()
    }

    fn at_once(&self) -> usize {
        self.at_once.borrow().clamp(1, 5)
    }

    // What is written down.

    async fn load(&self) {
        let (loaded, opened) = records::load(&self.config.database, load).await;
        let mut lists = self.lists();
        lists.opened = Some(opened);
        for (id, record) in loaded.unwrap_or_default() {
            lists.last_id = lists.last_id.max(id);
            let row = serde_json::from_str::<Row>(&record).ok();
            let Some(mut row) = row.filter(|row| row.account == self.config.account) else {
                continue;
            };
            if !matches!(row.state, UploadState::Failed(_)) {
                row.state = UploadState::Paused;
            }
            lists.entries.push(Entry::new(UploadId(id), row));
        }
    }

    fn write(
        &self,
        work: impl FnOnce(&mut rusqlite::Connection) -> rusqlite::Result<()> + Send + 'static,
    ) {
        // Whoever has the database tells what went wrong.
        drop(self.config.database.run(work));
    }

    fn save(&self, ids: &[UploadId]) {
        if ids.is_empty() {
            return;
        }
        let ids: HashSet<_> = ids.iter().collect();
        let rows: Records = {
            let lists = self.lists();
            let entries = lists.entries.iter().filter(|entry| ids.contains(&entry.id));
            let rows = entries
                .filter_map(|entry| Some((entry.id.0, serde_json::to_string(&entry.row).ok()?)));
            rows.collect()
        };
        self.write(move |file| {
            let change = file.transaction()?;
            for (id, record) in &rows {
                records::put(&change, JOBS, *id, record)?;
            }
            change.commit()
        });
    }

    fn forget(&self, ids: Vec<UploadId>) {
        if ids.is_empty() {
            return;
        }
        self.write(move |file| {
            let change = file.transaction()?;
            for id in ids {
                records::delete(&change, JOBS, id.0)?;
            }
            change.commit()
        });
    }

    // What is shown.

    fn show(&self) {
        let mut lists = self.lists();
        lists
            .entries
            .sort_by_key(|entry| (entry.row.place, entry.id));
        let entries = lists.entries.iter();
        let progress = entries.map(|entry| (entry.id, entry.progress())).collect();
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
        let jobs = lists.entries.iter().map(|entry| {
            Arc::new(UploadJob {
                id: entry.id,
                path: entry.row.path.clone(),
                size: entry.row.size,
                state: entry.row.state.clone(),
            })
        });
        self.shown.set(UploadsState {
            loaded: true,
            opened: lists.opened.clone().unwrap_or(Opened::AsLeft),
            jobs: jobs.collect(),
            finished: lists.finished.iter().cloned().collect(),
            stopped: lists.stopped.clone(),
            held: lists.held,
        });
    }

    // Going on.

    /// Starts what can be started.
    fn pump(self: &Rc<Self>) {
        self.skip_known();
        while let Some(id) = self.next() {
            let hub = self.clone();
            let task = self.executor().spawn(async move {
                let result = send(&hub, id).await;
                hub.finish(id, result);
            });
            if let Some(entry) = self.lists().entry(id) {
                entry.row.state = UploadState::Running;
                entry.meter = Meter::default();
                entry.running = Some(task);
            }
            self.save(&[id]);
        }
        self.show();
    }

    /// Takes off the list what is in the drive already.
    fn skip_known(&self) {
        let ids: Vec<_> = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let Some(drive) = &lists.drive else {
                return;
            };
            let is_known =
                |entry: &mut Entry| is_waiting(entry) && drive.files.contains_key(&entry.key());
            let known: Vec<_> = lists.entries.extract_if(.., is_known).collect();
            let done = known.iter().map(|entry| {
                Arc::new(Uploaded {
                    id: entry.id,
                    path: entry.row.path.clone(),
                    file: drive.files[&entry.key()].clone(),
                    already: true,
                })
            });
            lists.finished.extend(done);
            known.iter().map(|entry| entry.id).collect()
        };
        self.forget(ids);
    }

    fn next(self: &Rc<Self>) -> Option<UploadId> {
        let mut lists = self.lists();
        if lists.held || lists.stopped.is_some() || !lists.entries.iter().any(is_waiting) {
            return None;
        }
        let Some(drive) = &lists.drive else {
            if lists.looking.is_none() {
                lists.looking = Some(self.executor().spawn(self.clone().look()));
            }
            return None;
        };
        let running = lists.entries.iter().filter(|entry| entry.running.is_some());
        let running: Vec<_> = running.collect();
        let sending = running
            .iter()
            .filter(|e| e.row.state == UploadState::Running);
        if sending.count() >= self.at_once() || running.len() >= self.at_once() + PROCESSING {
            return None;
        }
        // One that is just like another waits for it, and is known then.
        let is_twin = |entry: &Entry| running.iter().any(|other| other.key() == entry.key());
        let waiting = lists.entries.iter().filter(|entry| is_waiting(entry));
        let next = waiting
            .filter(|entry| !is_twin(entry))
            .min_by_key(|entry| (entry.row.place, entry.id))?;
        let coming: u64 = running.iter().map(|entry| entry.row.size).sum();
        if !fits(drive.space, coming.saturating_add(next.row.size)) {
            let detail = "the drive has no room for the next file";
            lists.stopped = Some(Failure::new(Kind::DriveFull, detail));
            return None;
        }
        Some(next.id)
    }

    /// Finds out what is in the drive.
    async fn look(self: Rc<Self>) {
        let drive = read_drive(&*self.config.cloud).await;
        let failed = {
            let mut lists = self.lists();
            // This runs in it.
            if let Some(task) = lists.looking.take() {
                task.detach();
            }
            match drive {
                Ok(drive) => {
                    lists.drive = Some(drive);
                    None
                }
                Err(failure) => {
                    log::warn!("the cloud drive is not known: {}", failure.detail);
                    lists.stopped = Some(failure.clone());
                    Some(failure.kind)
                }
            }
        };
        if failed.is_some_and(Kind::passes) {
            self.spawn(Self::try_again_later);
        }
        self.pump();
    }

    async fn try_again_later(self: Rc<Self>) {
        Timer::after(self.pace.outage).await;
        {
            let mut lists = self.lists();
            let stopped = lists.stopped.as_ref();
            if !stopped.is_some_and(|failure| failure.kind.passes()) {
                return;
            }
            lists.stopped = None;
        }
        self.pump();
    }

    fn sent(&self, id: UploadId, sent: u64) {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id) else {
            return;
        };
        let known = if sent >= entry.most {
            entry.most
        } else {
            entry.sent
        };
        if sent > known {
            entry.meter.add(sent - known);
            entry.outages = 0;
        }
        entry.sent = sent;
        entry.most = entry.most.max(sent);
        let now = entry.progress();
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.insert(id, now);
    }

    fn processing(self: &Rc<Self>, id: UploadId) {
        if let Some(entry) = self.lists().entry(id) {
            entry.sent = entry.row.size;
            entry.row.state = UploadState::Processing;
        }
        self.pump();
    }

    fn finish(self: &Rc<Self>, id: UploadId, result: Outcome<CloudFile>) {
        let mut lists = self.lists();
        let Some(entry) = lists.entry(id) else {
            return;
        };
        // This runs in it. It has nothing more to do.
        if let Some(task) = entry.running.take() {
            task.detach();
        }
        match result {
            Ok(file) => {
                let (key, size) = (entry.key(), entry.row.size);
                if let Some(drive) = &mut lists.drive {
                    drive.files.insert(key, file.clone());
                    drive.space.used = drive.space.used.saturating_add(size);
                } else {
                    // What is being looked at may not have it.
                    lists.looking = None;
                }
                drop(lists);
                self.keep(id, file);
            }
            Err(failure) => {
                log::warn!("an upload failed: {:?}: {}", failure.kind, failure.detail);
                let unreachable = failure.kind == Kind::Network && {
                    entry.outages += 1;
                    entry.outages <= OUTAGES
                };
                let stops = unreachable || failure.kind.stops_all();
                entry.row.state = if stops {
                    UploadState::Waiting
                } else {
                    UploadState::Failed(failure.clone())
                };
                if stops {
                    lists.stopped = Some(failure);
                }
                drop(lists);
                self.save(&[id]);
                if unreachable {
                    self.spawn(Self::try_again_later);
                }
            }
        }
        self.pump();
    }

    /// A file is in the drive.
    fn keep(&self, id: UploadId, file: CloudFile) {
        let mut lists = self.lists();
        let Some(at) = lists.entries.iter().position(|entry| entry.id == id) else {
            return;
        };
        let entry = lists.entries.remove(at);
        lists.finished.push(Arc::new(Uploaded {
            id,
            path: entry.row.path,
            file,
            already: false,
        }));
        drop(lists);
        self.forget(vec![id]);
    }

    /// Ends transfers. The service knows how far they came.
    fn stop(&self, ids: &[UploadId], state: &UploadState) {
        let wanted: HashSet<_> = ids.iter().collect();
        let mut tasks = Vec::new();
        for entry in &mut self.lists().entries {
            if wanted.contains(&entry.id) {
                entry.row.state = state.clone();
                tasks.extend(entry.running.take());
            }
        }
        drop(tasks);
        self.save(ids);
    }

    // What the user does.

    pub fn add(self: &Rc<Self>, files: Vec<Candidate>) -> UploadsAdded {
        let mut added = UploadsAdded::default();
        {
            let mut lists = self.lists();
            let paths = lists
                .entries
                .iter()
                .map(|entry| paths::key(&entry.row.path));
            let mut there: HashSet<_> = paths.collect();
            let last = lists.entries.iter().map(|entry| entry.row.place).max();
            let mut place = last.map_or(0, |last| last + 1);
            for file in files {
                if !there.insert(paths::key(&file.path)) {
                    added.already += 1;
                    continue;
                }
                let id = lists.next_id();
                let row = Row {
                    account: self.config.account,
                    path: file.path.into(),
                    size: file.size,
                    state: file
                        .problem
                        .map_or(UploadState::Waiting, UploadState::Failed),
                    place,
                };
                place += 1;
                lists.entries.push(Entry::new(id, row));
                added.jobs.push(id);
            }
            // The user may have been there since.
            lists.drive = None;
        }
        self.save(&added.jobs);
        self.pump();
        added
    }

    pub fn pause(self: &Rc<Self>, ids: Option<Vec<UploadId>>) {
        let ids = self.which(ids, |state| {
            matches!(state, UploadState::Waiting | UploadState::Running)
        });
        self.stop(&ids, &UploadState::Paused);
        self.pump();
    }

    pub fn resume(self: &Rc<Self>, ids: Option<Vec<UploadId>>) {
        let all = ids.is_none();
        let ids = self.which(ids, |state| match state {
            UploadState::Paused => true,
            UploadState::Failed(_) => !all,
            _ => false,
        });
        self.wait_again(&ids);
    }

    pub fn retry_failed(self: &Rc<Self>) {
        let ids = self.which(
            None,
            |state| matches!(state, UploadState::Failed(failure) if failure.kind.can_retry()),
        );
        self.wait_again(&ids);
    }

    fn wait_again(self: &Rc<Self>, ids: &[UploadId]) {
        let mut lists = self.lists();
        // Whatever it was, the user thinks that it is better now.
        lists.stopped = None;
        lists.forget_drive();
        let wanted: HashSet<_> = ids.iter().collect();
        for entry in &mut lists.entries {
            if wanted.contains(&entry.id) {
                entry.row.state = UploadState::Waiting;
                entry.outages = 0;
            }
        }
        drop(lists);
        self.save(ids);
        self.pump();
    }

    fn which(
        &self,
        ids: Option<Vec<UploadId>>,
        fits: impl Fn(&UploadState) -> bool,
    ) -> Vec<UploadId> {
        let ids: Option<HashSet<_>> = ids.map(|ids| ids.into_iter().collect());
        let lists = self.lists();
        let wanted = lists.entries.iter().filter(|entry| {
            fits(&entry.row.state) && ids.as_ref().is_none_or(|ids| ids.contains(&entry.id))
        });
        wanted.map(|entry| entry.id).collect()
    }

    /// Sends this one now, if need be instead of another.
    pub fn first(self: &Rc<Self>, id: UploadId) {
        let last = {
            let mut lists = self.lists();
            let first = lists.entries.iter().map(|entry| entry.row.place).min();
            let Some(entry) = lists.entry(id).filter(|entry| entry.running.is_none()) else {
                return;
            };
            entry.row.place = first.unwrap_or(0) - 1;
            let entries = lists.entries.iter();
            let sending = entries.filter(|entry| entry.row.state == UploadState::Running);
            let sending: Vec<_> = sending.collect();
            let last = sending.iter().max_by_key(|e| (e.row.place, e.id));
            last.map(|entry| entry.id)
                .filter(|_| sending.len() >= self.at_once())
        };
        if let Some(last) = last {
            self.stop(&[last], &UploadState::Waiting);
        }
        self.wait_again(&[id]);
    }

    pub fn cancel(self: &Rc<Self>, ids: Option<Vec<UploadId>>) {
        let wanted: HashSet<_> = self.which(ids, |_| true).into_iter().collect();
        let (mut gone, mut tasks) = (Vec::new(), Vec::new());
        {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let entries = lists
                .entries
                .extract_if(.., |entry| wanted.contains(&entry.id));
            for entry in entries {
                gone.push(entry.id);
                tasks.extend(entry.running);
                lists.cancelled.insert(entry.id, entry.row);
            }
        }
        drop(tasks);
        self.forget(gone);
        self.pump();
    }

    pub fn restore_jobs(self: &Rc<Self>, ids: Vec<UploadId>) {
        {
            let mut lists = self.lists();
            for id in &ids {
                if let Some(mut row) = lists.cancelled.remove(id) {
                    if !matches!(row.state, UploadState::Failed(_)) {
                        row.state = UploadState::Waiting;
                    }
                    lists.entries.push(Entry::new(*id, row));
                }
            }
        }
        self.save(&ids);
        self.pump();
    }

    pub fn hold(self: &Rc<Self>, held: bool) {
        self.lists().held = held;
        if held {
            let running = self.which(None, |state| {
                matches!(state, UploadState::Running | UploadState::Processing)
            });
            self.stop(&running, &UploadState::Waiting);
        } else {
            // Something is different now.
            self.lists().stopped = None;
        }
        self.pump();
    }

    pub fn drive_changed(self: &Rc<Self>) {
        {
            let mut lists = self.lists();
            lists.forget_drive();
            let full = |failure: &mut Failure<Kind>| failure.kind == Kind::DriveFull;
            lists.stopped.take_if(full);
        }
        self.pump();
    }

    pub fn set_at_once(self: &Rc<Self>, at_once: usize) {
        self.at_once.replace(at_once);
        self.pump();
    }
}

fn is_waiting(entry: &Entry) -> bool {
    entry.row.state == UploadState::Waiting && entry.running.is_none()
}

/// A drive that does not say how large it is has room for everything.
fn fits(space: CloudSpace, size: u64) -> bool {
    space.capacity == 0 || space.used.saturating_add(size) <= space.capacity
}

async fn read_drive(cloud: &dyn Cloud) -> Outcome<Drive> {
    let mut files = HashMap::new();
    let mut from = None;
    for _ in 0..PAGES {
        let found = cloud.cloud_files(from).await?;
        for file in found.page.items {
            files.insert(key(Path::new(&*file.name), file.size), file);
        }
        from = found.page.next;
        if from.is_none() {
            let space = found.space;
            return Ok(Drive { files, space });
        }
    }
    Err(Failure::new(
        Kind::Service,
        "the list of the drive has no end",
    ))
}

async fn send(hub: &Rc<Hub>, id: UploadId) -> Outcome<CloudFile> {
    let path = {
        let mut lists = hub.lists();
        lists.entry(id).map(|entry| entry.row.path.clone())
    };
    let path = path.ok_or_else(|| Failure::new(Kind::Service, "the upload was given up"))?;
    let (size, upload) = unblock(move || prepare(&path)).await?;
    // It may be another one than when it was added.
    if let Some(entry) = hub.lists().entry(id) {
        entry.row.size = size;
    }
    let mut steps = hub.config.cloud.upload(upload);
    while let Some(step) = steps.next().await {
        match step {
            Ok(UploadStep::Sent(sent)) => hub.sent(id, sent),
            Ok(UploadStep::Processing) => hub.processing(id),
            Ok(UploadStep::Done(file)) => return Ok(file),
            // There are two limits: one for a file, and one for all of them.
            Err(error) if error.kind == ErrorKind::Limit && error.notice.is_some() => {
                let space = hub.config.cloud.cloud_files(None).await?.space;
                let kind = if fits(space, size) {
                    Kind::TooLarge
                } else {
                    Kind::DriveFull
                };
                return Err(Failure::of(kind, error));
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(Failure::new(Kind::Service, "the upload ended early"))
}

fn cannot_read(error: &io::Error) -> Failure<Kind> {
    let kind = match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Kind::NoFile,
        _ => Kind::Disk,
    };
    Failure::new(kind, error.to_string())
}

/// What the service is told about a file.
fn prepare(path: &Path) -> Outcome<(u64, Upload)> {
    let size = fs::metadata(path).map_err(|e| cannot_read(&e))?.len();
    let info = tags::read(path).map_err(|e| cannot_read(&e))?;
    let upload = Upload {
        path: path.into(),
        bitrate: info.bitrate,
        tags: file_tags(info),
    };
    Ok((size, upload))
}

fn file_tags(info: FileInfo) -> FileTags {
    let (mut artist, mut album) = (info.tags.artists.first().cloned(), info.tags.album);
    // A file from the service knows better than its tags whose song it is.
    let note = info.note.as_deref().and_then(Note::parse);
    if let Some(song) = note.and_then(|note| note.song()) {
        let noted = song.artists.first().map(|artist| artist.name.clone());
        artist = noted.or(artist);
        if !song.album.name.is_empty() {
            album = song.album.name;
        }
    }
    FileTags {
        title: info.tags.title,
        artist: artist.unwrap_or_default(),
        album,
        duration: info.duration.unwrap_or_default(),
    }
}

/// A file that was named or found.
pub(super) struct Candidate {
    path: PathBuf,
    size: u64,
    /// Why it cannot go.
    problem: Option<Failure<Kind>>,
}

fn is_taken(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e)))
}

/// Finds the files that are meant by some paths. Those of a directory are in the
/// order of their names.
pub(super) fn find(paths: Vec<PathBuf>) -> Vec<Candidate> {
    let mut found = Vec::new();
    for path in paths {
        let path = paths::tidy(&path).unwrap_or(path);
        if path.is_dir() {
            found.extend(inside(path));
            continue;
        }
        let meta = fs::metadata(&path);
        let problem = match &meta {
            Err(error) => Some(cannot_read(error)),
            Ok(_) if !is_taken(&path) => Some(Failure::new(
                Kind::NotSupported,
                "not a file the drive takes",
            )),
            Ok(_) => None,
        };
        found.push(Candidate {
            path,
            size: meta.map_or(0, |meta| meta.len()),
            problem,
        });
    }
    found
}

fn inside(dir: PathBuf) -> Vec<Candidate> {
    let mut dirs = vec![dir];
    let mut files = Vec::new();
    while let Some(dir) = dirs.pop() {
        let entries = fs::read_dir(&dir)
            .inspect_err(|error| log::warn!("a directory cannot be read: {error}"));
        for entry in entries.into_iter().flatten().flatten() {
            let path = entry.path();
            match entry.file_type() {
                // Links to directories are not followed: they can lead in
                // circles.
                Ok(kind) if kind.is_dir() => dirs.push(path),
                Ok(_) if is_taken(&path) => files.push(Candidate {
                    size: entry.metadata().map_or(0, |meta| meta.len()),
                    path,
                    problem: None,
                }),
                _ => {}
            }
        }
    }
    files.sort_by_cached_key(|file| paths::key(&file.path));
    files
}
