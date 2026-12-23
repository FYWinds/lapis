//! The list of uploads. Runs on its own thread.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, Mutex, PoisonError},
};

use async_executor::{LocalExecutor, Task};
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
    clock::Clock,
    note::Note,
    paths,
    queue::{self, Queue, Queued},
    records::{self, Records},
    signal::Shown,
    tags::{self, FileInfo},
    transfers::{OUTAGE, Reason as _},
    worker::{self, Hub as _},
};

const JOBS: &str = "upload_jobs";
/// How many files the service may be processing before no more are sent.
const PROCESSING: usize = 4;
/// More pages than any drive has, in case the list never ends.
const PAGES: usize = 5000;

pub(super) type ProgressMap = Arc<Mutex<HashMap<UploadId, Progress>>>;

type Outcome<T> = Result<T, Failure<Kind>>;

/// Identifies a file in the drive by its lowercase name and its size.
type Key = (String, u64);

fn key(path: &Path, size: u64) -> Key {
    let name = path.file_name().unwrap_or_default();
    (name.to_string_lossy().to_lowercase(), size)
}

/// A file to upload. Records of older versions must stay readable: any field added
/// here needs a default.
#[derive(Clone, Serialize, Deserialize)]
struct Outgoing {
    account: UserId,
    path: Arc<Path>,
}

#[derive(Default)]
struct Sent {
    so_far: u64,
    /// The highest value of `so_far`. After a restart of the transfer, data up to
    /// here may already have been on the server.
    most: u64,
}

impl Queued for Outgoing {
    type Id = UploadId;
    type Failure = Kind;
    type Now = Sent;

    fn id(number: u64) -> UploadId {
        UploadId(number)
    }

    fn number(id: UploadId) -> u64 {
        id.0
    }

    fn done(entry: &Entry) -> u64 {
        entry.now.so_far
    }
}

type Entry = queue::Entry<Outgoing>;

impl Entry {
    fn key(&self) -> Key {
        key(&self.row.what.path, self.row.size)
    }
}

struct Drive {
    files: HashMap<Key, CloudFile>,
    space: CloudSpace,
}

struct Lists {
    queue: Queue<Outgoing>,
    finished: Vec<Arc<Uploaded>>,
    /// `None` if the contents are unknown or may have changed.
    drive: Option<Drive>,
    looking: Option<Task<()>>,
    opened: Option<Opened>,
}

impl Lists {
    fn forget_drive(&mut self) {
        self.drive = None;
        self.looking = None;
    }
}

pub(super) struct Hub {
    config: UploadsConfig,
    clock: Arc<dyn Clock>,
    /// Never borrowed across an await point.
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
        self.executor
            .upgrade()
            .expect("the executor outlives the hub")
    }

    fn database(&self) -> &Database {
        &self.config.database
    }

    async fn open(self: &Rc<Self>) {
        self.load().await;
        self.show();
    }

    async fn write_all(self: &Rc<Self>) {
        let all = self.lists().queue.which(None, |_| true);
        self.save(&all);
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    async fn close(self: &Rc<Self>) {
        self.stop_busy(None, &UploadState::Paused);
        // Waits until all earlier database work is done.
        let _ = self.config.database.flush().await;
    }
}

impl Hub {
    pub fn new(
        config: UploadsConfig,
        clock: Arc<dyn Clock>,
        shown: Arc<Shown<UploadsState>>,
        progress: ProgressMap,
        executor: &Rc<LocalExecutor<'static>>,
    ) -> Rc<Self> {
        let lists = Lists {
            queue: Queue::new(config.at_once),
            finished: Vec::new(),
            drive: None,
            looking: None,
            opened: None,
        };
        Rc::new(Self {
            config,
            clock,
            lists: RefCell::new(lists),
            shown,
            progress,
            executor: Rc::downgrade(executor),
        })
    }

    fn lists(&self) -> RefMut<'_, Lists> {
        self.lists.borrow_mut()
    }

    // Saved records.

    async fn load(&self) {
        let (loaded, opened) = records::load(&self.config.database, load).await;
        let mut lists = self.lists();
        lists.opened = Some(opened);
        for (id, record) in loaded.unwrap_or_default() {
            lists.queue.saw(id);
            let row = records::parse::<queue::Row<Outgoing>>(id, &record);
            let Some(mut row) = row.filter(|row| row.what.account == self.config.account) else {
                continue;
            };
            if !matches!(row.state, UploadState::Failed(_)) {
                row.state = UploadState::Paused;
            }
            lists.queue.load(UploadId(id), row);
        }
    }

    /// Errors are ignored here, because the database reports them itself.
    fn save(&self, ids: &[UploadId]) {
        let rows = self.lists().queue.texts(ids);
        drop(records::save(&self.config.database, JOBS, rows));
    }

    fn forget(&self, ids: &[UploadId]) {
        let numbers = ids.iter().map(|id| id.0).collect();
        drop(records::forget(&self.config.database, JOBS, numbers));
    }

    // Published state.

    fn show(&self) {
        let mut lists = self.lists();
        lists.queue.sort();
        let entries = &lists.queue.entries;
        let progress = entries.iter().map(|entry| (entry.id, entry.progress()));
        let progress = progress.collect();
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
        let jobs = entries.iter().map(|entry| {
            Arc::new(UploadJob {
                id: entry.id,
                path: entry.row.what.path.clone(),
                size: entry.row.size,
                state: entry.row.state.clone(),
            })
        });
        self.shown.set(UploadsState {
            loaded: true,
            opened: lists.opened.clone().unwrap_or(Opened::AsLeft),
            jobs: jobs.collect(),
            finished: lists.finished.iter().cloned().collect(),
            stopped: lists.queue.stopped.clone(),
            held: lists.queue.held,
        });
    }

    // Scheduling.

    /// Starts waiting uploads while there is room.
    fn pump(self: &Rc<Self>) {
        self.skip_known();
        while let Some(id) = self.next() {
            let hub = self.clone();
            let task = self.executor().spawn(async move {
                let result = send(&hub, id).await;
                hub.finish(id, result);
            });
            self.lists().queue.begin(id, task);
            self.save(&[id]);
        }
        self.show();
    }

    /// Marks waiting files as finished if they are already in the drive.
    fn skip_known(&self) {
        let ids: Vec<_> = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let Some(drive) = &lists.drive else {
                return;
            };
            let is_known =
                |entry: &mut Entry| entry.is_waiting() && drive.files.contains_key(&entry.key());
            let known = lists.queue.entries.extract_if(.., is_known);
            let known: Vec<_> = known.collect();
            let done = known.iter().map(|entry| {
                Arc::new(Uploaded {
                    id: entry.id,
                    path: entry.row.what.path.clone(),
                    file: drive.files[&entry.key()].clone(),
                    already: true,
                })
            });
            lists.finished.extend(done);
            known.iter().map(|entry| entry.id).collect()
        };
        self.forget(&ids);
    }

    fn next(self: &Rc<Self>) -> Option<UploadId> {
        let mut lists = self.lists();
        if !lists.queue.goes_on() || lists.queue.waiting().next().is_none() {
            return None;
        }
        let Some(drive) = &lists.drive else {
            if lists.looking.is_none() {
                lists.looking = Some(self.executor().spawn(self.clone().look()));
            }
            return None;
        };
        let busy: Vec<_> = lists.queue.busy().collect();
        if !lists.queue.has_room() || busy.len() >= lists.queue.at_once() + PROCESSING {
            return None;
        }
        // An identical file waits for the running one and is then skipped.
        let is_twin = |entry: &Entry| busy.iter().any(|other| other.key() == entry.key());
        let waiting = lists.queue.waiting().filter(|entry| !is_twin(entry));
        let next = waiting.min_by_key(|entry| entry.turn())?;
        let coming: u64 = busy.iter().map(|entry| entry.row.size).sum();
        if !fits(drive.space, coming.saturating_add(next.row.size)) {
            let detail = "the drive has no space for the next file";
            lists.queue.stopped = Some(Failure::new(Kind::DriveFull, detail));
            return None;
        }
        Some(next.id)
    }

    /// Loads the list of files in the drive.
    async fn look(self: Rc<Self>) {
        let drive = read_drive(&*self.config.cloud).await;
        let failed = {
            let mut lists = self.lists();
            // This function runs in that task, so it must not be canceled.
            if let Some(task) = lists.looking.take() {
                task.detach();
            }
            match drive {
                Ok(drive) => {
                    lists.drive = Some(drive);
                    None
                }
                Err(failure) => {
                    log::warn!("the cloud drive could not be listed: {}", failure.detail);
                    lists.queue.stopped = Some(failure.clone());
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
        self.clock.after(OUTAGE).await;
        if self.lists().queue.try_again() {
            self.pump();
        }
    }

    fn sent(&self, id: UploadId, sent: u64) {
        let mut lists = self.lists();
        let Some(entry) = lists.queue.entry(id) else {
            return;
        };
        let known = if sent >= entry.now.most {
            entry.now.most
        } else {
            entry.now.so_far
        };
        if sent > known {
            entry.arrived(sent - known);
        }
        entry.now.so_far = sent;
        entry.now.most = entry.now.most.max(sent);
        let now = entry.progress();
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.insert(id, now);
    }

    fn processing(self: &Rc<Self>, id: UploadId) {
        if let Some(entry) = self.lists().queue.entry(id) {
            entry.now.so_far = entry.row.size;
            entry.row.state = UploadState::Processing;
        }
        self.pump();
    }

    fn finish(self: &Rc<Self>, id: UploadId, result: Outcome<CloudFile>) {
        let mut lists = self.lists();
        lists.queue.end(id);
        let Some(entry) = lists.queue.entry(id) else {
            return;
        };
        match result {
            Ok(file) => {
                let (key, size) = (entry.key(), entry.row.size);
                if let Some(drive) = &mut lists.drive {
                    drive.files.insert(key, file.clone());
                    drive.space.used = drive.space.used.saturating_add(size);
                } else {
                    // The list that is being loaded may not include the file.
                    lists.looking = None;
                }
                drop(lists);
                self.keep(id, file);
            }
            Err(failure) => {
                log::warn!("an upload failed: {:?}: {}", failure.kind, failure.detail);
                let is_outage = lists.queue.fail(id, failure);
                drop(lists);
                self.save(&[id]);
                if is_outage {
                    self.spawn(Self::try_again_later);
                }
            }
        }
        self.pump();
    }

    /// Moves a completed upload to the finished files.
    fn keep(&self, id: UploadId, file: CloudFile) {
        let mut lists = self.lists();
        let entries = &mut lists.queue.entries;
        let Some(at) = entries.iter().position(|entry| entry.id == id) else {
            return;
        };
        let entry = entries.remove(at);
        lists.finished.push(Arc::new(Uploaded {
            id,
            path: entry.row.what.path,
            file,
            already: false,
        }));
        drop(lists);
        self.forget(&[id]);
    }

    /// Stops transfers. The service keeps track of how much it has received.
    fn stop(&self, ids: &[UploadId], state: &UploadState) {
        let tasks = self.lists().queue.halt(ids, state);
        drop(tasks);
        self.save(ids);
    }

    fn stop_busy(&self, ids: Option<Vec<UploadId>>, state: &UploadState) {
        let busy = self.lists().queue.which(ids, UploadState::is_busy);
        self.stop(&busy, state);
    }

    // User actions.

    pub fn add(self: &Rc<Self>, files: Vec<Candidate>) -> UploadsAdded {
        let mut added = UploadsAdded::default();
        {
            let mut lists = self.lists();
            let entries = lists.queue.entries.iter();
            let mut there: HashSet<_> = entries.map(|it| paths::key(&it.row.what.path)).collect();
            for file in files {
                if !there.insert(paths::key(&file.path)) {
                    added.already += 1;
                    continue;
                }
                let state = file
                    .problem
                    .map_or(UploadState::Waiting, UploadState::Failed);
                let outgoing = Outgoing {
                    account: self.config.account,
                    path: file.path.into(),
                };
                added.jobs.push(lists.queue.add(outgoing, file.size, state));
            }
            // The user may have changed the drive since it was listed.
            lists.drive = None;
        }
        self.save(&added.jobs);
        self.pump();
        added
    }

    pub fn pause(self: &Rc<Self>, ids: Option<Vec<UploadId>>) {
        let ids = self.lists().queue.which(ids, UploadState::goes_on);
        self.stop(&ids, &UploadState::Paused);
        self.pump();
    }

    pub fn resume(self: &Rc<Self>, ids: Option<Vec<UploadId>>) {
        let ids = self.lists().queue.which_stand(ids);
        self.wait_again(&ids);
    }

    pub fn retry_failed(self: &Rc<Self>) {
        let ids = self.lists().queue.which_can_be_tried_again();
        self.wait_again(&ids);
    }

    fn wait_again(self: &Rc<Self>, ids: &[UploadId]) {
        {
            let mut lists = self.lists();
            lists.queue.wait_again(ids);
            lists.forget_drive();
        }
        self.save(ids);
        self.pump();
    }

    /// Starts this upload now, in place of another one if necessary.
    pub fn first(self: &Rc<Self>, id: UploadId) {
        if !self.lists().queue.put_first(id) {
            return;
        }
        let last = self.lists().queue.last_to_run();
        self.stop(last.as_slice(), &UploadState::Waiting);
        self.wait_again(&[id]);
    }

    pub fn cancel(self: &Rc<Self>, ids: Vec<UploadId>) {
        self.stop_busy(Some(ids.clone()), &UploadState::Paused);
        let gone = self.lists().queue.cancel(&ids);
        self.forget(&gone);
        self.pump();
    }

    /// Undoes a cancellation, unless the same file was added again since.
    pub fn restore_jobs(self: &Rc<Self>, ids: &[UploadId]) {
        {
            let mut lists = self.lists();
            let entries = lists.queue.entries.iter();
            let there: HashSet<_> = entries.map(|it| paths::key(&it.row.what.path)).collect();
            for id in ids {
                let row = lists.queue.cancelled(*id);
                if row.is_some_and(|row| !there.contains(&paths::key(&row.what.path)))
                    && let Some(entry) = lists.queue.restore(*id)
                    && !matches!(entry.row.state, UploadState::Failed(_))
                {
                    entry.row.state = UploadState::Waiting;
                }
            }
        }
        self.save(ids);
        self.pump();
    }

    pub fn hold(self: &Rc<Self>, held: bool) {
        self.lists().queue.held = held;
        if held {
            self.stop_busy(None, &UploadState::Waiting);
        } else {
            // The cause of the failure may be gone.
            self.lists().queue.stopped = None;
        }
        self.pump();
    }

    pub fn drive_changed(self: &Rc<Self>) {
        {
            let mut lists = self.lists();
            lists.forget_drive();
            let full = |failure: &mut Failure<Kind>| failure.kind == Kind::DriveFull;
            lists.queue.stopped.take_if(full);
        }
        self.pump();
    }

    pub fn set_at_once(self: &Rc<Self>, at_once: usize) {
        self.lists().queue.set_at_once(at_once);
        self.pump();
    }
}

/// Whether there is room for a file. A capacity of zero means that it is unknown.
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
        "the file list of the drive never ends",
    ))
}

async fn send(hub: &Rc<Hub>, id: UploadId) -> Outcome<CloudFile> {
    let path = {
        let mut lists = hub.lists();
        let entry = lists.queue.entry(id);
        entry.map(|entry| entry.row.what.path.clone())
    };
    let path = path.ok_or_else(|| Failure::new(Kind::Service, "the upload was cancelled"))?;
    let (size, upload) = unblock(move || prepare(&path)).await?;
    // The file may have changed since it was added.
    if let Some(entry) = hub.lists().queue.entry(id) {
        entry.row.size = size;
    }
    let mut steps = hub.config.cloud.upload(upload);
    while let Some(step) = steps.next().await {
        match step {
            Ok(UploadStep::Sent(sent)) => hub.sent(id, sent),
            Ok(UploadStep::Processing) => hub.processing(id),
            Ok(UploadStep::Done(file)) => return Ok(*file),
            // There is a limit for each file and one for the whole drive.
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

/// Reads the information about a file that the service requires.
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
    // For a file from the service, the note is more reliable than the tags.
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

/// A file that was selected directly or found in a directory.
pub(super) struct Candidate {
    path: PathBuf,
    size: u64,
    /// Why the file cannot be uploaded.
    problem: Option<Failure<Kind>>,
}

fn is_taken(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e)))
}

/// Finds the files to upload for the given paths. The files in a directory are
/// sorted by path.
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
                "the drive does not support this file type",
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
                // Links to directories are not followed, because they can form
                // cycles.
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
