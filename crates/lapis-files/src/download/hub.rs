//! The list of downloads, on a thread of its own.

use std::{
    cell::{RefCell, RefMut},
    collections::{HashMap, HashSet},
    fs, io,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::{Arc, Mutex, PoisonError},
    time::Instant,
};

use async_executor::LocalExecutor;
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
    queue::{self, Queue, Queued},
    records::{self, Records},
    signal::Shown,
    transfers::Pace,
    worker::{self, Hub as _},
};

const JOBS: &str = "download_jobs";
const FILES: &str = "download_files";

/// Written down this often in the middle of a file, in bytes: what comes after
/// is loaded again if the power fails.
const CHECKPOINT: u64 = 8 << 20;

pub(super) type ProgressMap = Arc<Mutex<HashMap<JobId, Progress>>>;

/// Something that is to be here. Records of older versions have to stay
/// readable: whatever is added here, or to what is in here, needs a default.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Wanted {
    pub item: Arc<Item>,
    pub quality: Quality,
    /// As the service describes the file.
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

impl Wanted {
    fn new(item: Arc<Item>, quality: Quality, replaces: Option<DownloadId>) -> Self {
        Self {
            item,
            quality,
            md5: None,
            part: None,
            done: 0,
            last_step: None,
            replaces,
        }
    }
}

#[derive(Default)]
pub(super) struct Now {
    /// Where to get it from, and since when that is known.
    pub address: Option<(Download, Instant)>,
    /// All of it is here and it gets its final form. That is not interrupted.
    pub finishing: bool,
    pub cancelled: bool,
}

impl Queued for Wanted {
    type Id = JobId;
    type Failure = FailureKind;
    type Now = Now;

    fn id(number: u64) -> JobId {
        JobId(number)
    }

    fn number(id: JobId) -> u64 {
        id.0
    }

    fn done(entry: &Entry) -> u64 {
        entry.row.what.done
    }

    fn can_stop(entry: &Entry) -> bool {
        !entry.now.finishing
    }
}

pub(super) type Entry = queue::Entry<Wanted>;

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

pub(super) struct Lists {
    pub queue: Queue<Wanted>,
    pub files: Files,
    pub mover: Option<Mover>,
    /// Taken off the list, to be put back.
    removed: HashMap<DownloadId, Arc<Downloaded>>,
    pub albums: HashMap<AlbumId, Rc<Album>>,
    opened: Option<Opened>,
}

impl Lists {
    fn sort_files(&mut self) {
        let files = self.files.edit();
        files.sort_by_key(|file| (file.finished_at, file.id));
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
        let all = self.lists().queue.which(None, |_| true);
        self.save(&all);
        let files = self.lists().files.list.clone();
        self.save_files(&files);
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    async fn close(self: &Rc<Self>) {
        self.end_move().await;
        self.stop_busy(None, &JobState::Paused);
        let cancelled = self.lists().queue.all_cancelled();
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
        let lists = Lists {
            queue: Queue::new(config.settings.at_once),
            files: Files::default(),
            mover: None,
            removed: HashMap::new(),
            albums: HashMap::new(),
            opened: None,
        };
        Rc::new(Self {
            settings: RefCell::new(config.settings.clone()),
            config,
            pace,
            lists: RefCell::new(lists),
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
        let jobs = jobs.into_iter();
        let jobs = jobs.filter_map(|(id, record)| Some((id, records::parse(id, &record)?)));
        let jobs: Vec<(u64, queue::Row<Wanted>)> = jobs.collect();
        let files = files.into_iter();
        let files = files.filter_map(|(id, record)| records::parse::<Downloaded>(id, &record));
        let mut files: Vec<_> = files.collect();

        // The program may have been stopped in the last moment.
        let steps = jobs.iter().map(|(_, row)| row.what.last_step.clone());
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

        let mut finished = Vec::new();
        {
            let mut lists = self.lists();
            lists.opened = Some(opened);
            // It was not brought to an end.
            lists.mover = is_moving.then(|| Mover::new(MoveState::Paused));
            files.iter().for_each(|file| lists.queue.saw(file.id.0));
            lists.files.edit().extend(files.into_iter().map(Arc::new));
            lists.sort_files();
            for ((id, mut row), done) in jobs.into_iter().zip(done) {
                if row.state.goes_on() {
                    row.state = JobState::Paused;
                }
                if let Some(file) = done {
                    finished.push((JobId(id), row.what.replaces, file));
                }
                lists.queue.load(JobId(id), row);
            }
        }
        for (id, replaces, file) in finished {
            self.keep(id, replaces, file);
        }
    }

    /// Whoever has the database tells what went wrong with it.
    pub fn save(&self, ids: &[JobId]) {
        let rows = self.lists().queue.texts(ids);
        drop(records::save(&self.config.database, JOBS, rows));
    }

    pub fn save_files(&self, files: &[Arc<Downloaded>]) {
        let rows = records::texts(files.iter().map(|file| (file.id.0, &**file)));
        drop(records::save(&self.config.database, FILES, rows));
    }

    // What is shown.

    pub fn show(&self) {
        let mut lists = self.lists();
        lists.queue.sort();
        let entries = &lists.queue.entries;
        let progress = entries.iter().map(|entry| (entry.id, entry.progress()));
        let progress = progress.collect();
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
        let jobs = entries.iter().map(|entry| {
            Arc::new(Job {
                id: entry.id,
                item: entry.row.what.item.clone(),
                quality: entry.row.what.quality,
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
            stopped: lists.queue.stopped.clone(),
            held: lists.queue.held,
            folder: self.settings.borrow().folder.clone(),
        });
    }

    /// Bytes arrived and are in the file. True if it is time to write that
    /// down.
    pub fn advance(&self, id: JobId, bytes: u64) -> bool {
        let mut lists = self.lists();
        let Some(entry) = lists.queue.entry(id) else {
            return false;
        };
        let before = entry.row.what.done;
        entry.row.what.done += bytes;
        entry.arrived(bytes);
        let now = entry.progress();
        let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.insert(id, now);
        before / CHECKPOINT != now.done / CHECKPOINT
    }

    // Going on.

    /// Starts what can be started.
    pub fn pump(self: &Rc<Self>) {
        while let Some(id) = self.next() {
            let hub = self.clone();
            let task = self.executor().spawn(async move {
                let result = transfer::run(&hub, id).await;
                hub.finish(id, result);
            });
            self.lists().queue.begin(id, task);
            self.save(&[id]);
        }
        self.show();
    }

    fn next(&self) -> Option<JobId> {
        let queue = &self.lists().queue;
        let next = queue.waiting().min_by_key(|entry| entry.turn())?;
        (queue.goes_on() && queue.has_room()).then_some(next.id)
    }

    fn finish(self: &Rc<Self>, id: JobId, result: Result<Downloaded, Failure>) {
        let mut lists = self.lists();
        lists.queue.end(id);
        let Some(entry) = lists.queue.entry(id) else {
            return;
        };
        entry.now.finishing = false;
        if entry.now.cancelled {
            drop(lists);
            self.drop_jobs(&[id]);
            self.pump();
            return;
        }
        match result {
            Ok(file) => {
                let replaces = entry.row.what.replaces;
                drop(lists);
                self.keep(id, replaces, file);
            }
            Err(failure) => {
                log::warn!("a download failed: {:?}: {}", failure.kind, failure.detail);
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

    async fn try_again_later(self: Rc<Self>) {
        Timer::after(self.pace.outage).await;
        if self.lists().queue.try_again() {
            self.pump();
        }
    }

    /// A download is done.
    fn keep(self: &Rc<Self>, id: JobId, replaces: Option<DownloadId>, file: Downloaded) {
        let new = file.id;
        let written = records::text(new.0, &file);
        {
            let mut lists = self.lists();
            lists.queue.entries.retain(|entry| entry.id != id);
            let files = lists.files.edit();
            files.retain(|file| Some(file.id) != replaces);
            files.push(Arc::new(file));
        }
        // All or nothing: without the file, the last step of the job is what
        // tells about it after a restart.
        drop(self.config.database.run(move |file| {
            let change = file.transaction()?;
            if let Some(written) = written {
                records::put(&change, FILES, new.0, &written)?;
            }
            if let Some(old) = replaces {
                records::delete(&change, FILES, old.0)?;
            }
            records::delete(&change, JOBS, id.0)?;
            change.commit()
        }));
        self.take_along(new);
    }

    /// Ends their transfers, but for those that are about to end anyway. What
    /// has come stays.
    fn stop(&self, ids: &[JobId], state: &JobState) {
        let (tasks, parts): (Vec<_>, Vec<_>) = {
            let queue = &mut self.lists().queue;
            let tasks = queue.halt(ids, state).into_iter();
            let tasks = tasks.map(|(id, task)| {
                let entry = queue.entry(id);
                (task, entry.and_then(|entry| entry.row.what.part.clone()))
            });
            tasks.unzip()
        };
        drop(tasks);
        for part in parts.into_iter().flatten() {
            // Nobody writes to it any more, but not all may be on the disk.
            let synced = fs::File::options()
                .write(true)
                .open(part)
                .and_then(|file| file.sync_all());
            if let Err(error) = synced
                && error.kind() != io::ErrorKind::NotFound
            {
                log::warn!("a paused download may be lost: {error}");
            }
        }
        self.save(ids);
    }

    fn stop_busy(&self, ids: Option<Vec<JobId>>, state: &JobState) {
        let busy = self.lists().queue.which(ids, JobState::is_busy);
        self.stop(&busy, state);
    }

    // What the user does.

    pub fn add(self: &Rc<Self>, items: Vec<Item>, quality: Quality) -> Added {
        let mut added = Added::default();
        let mut again = Vec::new();
        {
            let mut lists = self.lists();
            let entries = lists.queue.entries.iter();
            let mut coming: HashMap<_, _> = entries
                .map(|entry| {
                    let stands = !entry.row.state.goes_on();
                    (entry.row.what.item.key(), stands.then_some(entry.id))
                })
                .collect();
            let files = lists.files.list.iter();
            // One whose file is gone is loaded again in its place.
            let here: HashMap<_, _> = files
                .map(|file| (file.item.key(), file.missing.then_some(file.id)))
                .collect();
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
                let wanted = Wanted::new(Arc::new(item.plain()), quality, replaces.flatten());
                added
                    .jobs
                    .push(lists.queue.add(wanted, 0, JobState::Waiting));
            }
        }
        self.save(&added.jobs);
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
            let lists = &mut *lists;
            let entries = lists.queue.entries.iter();
            let mut coming: HashSet<_> = entries.map(|entry| entry.row.what.item.key()).collect();
            let wanted: HashSet<_> = files.iter().collect();
            let files = lists.files.list.iter();
            for file in files.filter(|file| wanted.contains(&file.id)) {
                if coming.insert(file.item.key()) {
                    let quality = quality.unwrap_or(file.quality);
                    let wanted = Wanted::new(file.item.clone(), quality, Some(file.id));
                    jobs.push(lists.queue.add(wanted, 0, JobState::Waiting));
                }
            }
        }
        self.save(&jobs);
        self.pump();
        jobs
    }

    pub fn pause(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        let ids = self.lists().queue.which(ids, JobState::goes_on);
        self.stop(&ids, &JobState::Paused);
        self.pump();
    }

    pub fn resume(self: &Rc<Self>, ids: Option<Vec<JobId>>) {
        let ids = self.lists().queue.which_stand(ids);
        self.wait_again(&ids);
    }

    pub fn retry_failed(self: &Rc<Self>) {
        let ids = self.lists().queue.which_can_be_tried_again();
        self.wait_again(&ids);
    }

    fn wait_again(self: &Rc<Self>, ids: &[JobId]) {
        self.lists().queue.wait_again(ids);
        self.save(ids);
        self.pump();
    }

    /// Loads this one now, if need be instead of another.
    pub fn first(self: &Rc<Self>, id: JobId) {
        if !self.lists().queue.put_first(id) {
            return;
        }
        let last = self.lists().queue.last_to_run();
        self.stop(last.as_slice(), &JobState::Waiting);
        self.wait_again(&[id]);
    }

    pub fn cancel(self: &Rc<Self>, ids: Vec<JobId>) {
        self.stop_busy(Some(ids.clone()), &JobState::Paused);
        for id in &ids {
            let mut lists = self.lists();
            if let Some(entry) = lists.queue.entry(*id).filter(|entry| entry.is_busy()) {
                entry.now.cancelled = true;
            }
        }
        self.drop_jobs(&ids);
        self.pump();
    }

    /// Takes those off the list that nothing is done for at the moment. What
    /// has come of them stays as long as the user may think better of it.
    fn drop_jobs(self: &Rc<Self>, ids: &[JobId]) {
        let gone = self.lists().queue.cancel(ids);
        if gone.is_empty() {
            return;
        }
        let numbers = gone.iter().map(|id| id.0).collect();
        drop(records::forget(&self.config.database, JOBS, numbers));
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
            if let Some(row) = lists.queue.cancelled(*id) {
                parts.extend(row.what.part.take());
                row.what.done = 0;
                row.what.last_step = None;
            }
        }
        parts
    }

    /// Takes back a cancellation, unless the same was asked for again since.
    pub fn restore_jobs(self: &Rc<Self>, ids: &[JobId]) {
        {
            let mut lists = self.lists();
            let lists = &mut *lists;
            let entries = lists.queue.entries.iter();
            let coming = entries.map(|entry| (entry.row.what.item.key(), None));
            let files = lists.files.list.iter().filter(|file| !file.missing);
            let files = files.map(|file| (file.item.key(), Some(file.id)));
            let there: HashSet<_> = coming.chain(files).collect();
            for id in ids {
                if let Some(entry) = lists.queue.entry(*id) {
                    entry.now.cancelled = false;
                    continue;
                }
                let Some(row) = lists.queue.cancelled(*id) else {
                    continue;
                };
                let key = row.what.item.key();
                let replaces = row.what.replaces;
                let is_there = there
                    .iter()
                    .any(|(other, file)| *other == key && (file.is_none() || *file != replaces));
                if !is_there && let Some(entry) = lists.queue.restore(*id) {
                    entry.row.state = JobState::Waiting;
                }
            }
        }
        self.save(ids);
        self.pump();
    }

    pub fn hold(self: &Rc<Self>, held: bool) {
        self.lists().queue.held = held;
        if held {
            self.stop_busy(None, &JobState::Waiting);
        } else {
            // Something is different now.
            self.lists().queue.stopped = None;
        }
        self.pump();
    }

    pub fn set_settings(self: &Rc<Self>, settings: DownloadSettings) {
        self.lists().queue.set_at_once(settings.at_once);
        let folder = settings.folder.clone();
        let old = self.settings.replace(settings);
        if old.folder != folder {
            self.lists().queue.stopped = None;
            // They begin again in the new one, with what has come so far.
            self.stop_busy(None, &JobState::Waiting);
        }
        let too_many = self.lists().queue.too_many();
        self.stop(&too_many, &JobState::Waiting);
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
        let numbers = removed.iter().map(|file| file.id.0).collect();
        drop(records::forget(&self.config.database, FILES, numbers));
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
        DownloadId(self.lists().queue.next_number())
    }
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
