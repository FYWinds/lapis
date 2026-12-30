//! The list of downloads. Runs on its own thread.

use std::{
    cell::{Cell, RefCell, RefMut},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use async_executor::LocalExecutor;
use blocking::unblock;
use lapis_disk::Signal;
use lapis_model::{AlbumId, ArtistRef, Download, Error, Quality, Track};
use lapis_store::{Database, Opened, rusqlite};
use notify::RecommendedWatcher;
use serde::{Deserialize, Serialize};

use super::{
    Added, DownloadSettings, DownloadsConfig, DownloadsState, Loaded, Upgrade,
    found::{FOUND, Found},
    job::{DownloadId, Downloaded, FailureKind, Item, Job, JobId, JobState},
    mover::{self, MoveState, Mover, SharedTally, Step},
    transfer::{self, Parts},
};
use crate::{
    Failure, Progress,
    clock::Clock,
    paths,
    queue::{self, Queue, Queued},
    records::{self, Records},
    signal::Shown,
    transfers::OUTAGE,
    worker::{self, Hub as _},
};

const JOBS: &str = "download_jobs";
pub(super) const FILES: &str = "download_files";

/// Progress is saved every time this many bytes have arrived. Anything after that
/// is downloaded again after a power failure.
const CHECKPOINT: u64 = 8 << 20;
/// How long the partial data of a canceled download is kept.
pub(super) const REGRET: Duration = Duration::from_secs(30);

pub(super) type ProgressMap = Arc<Mutex<HashMap<JobId, Progress>>>;

/// A requested download. Records of older versions must stay readable: any field
/// added here or in a nested type needs a default.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Wanted {
    pub item: Arc<Item>,
    pub quality: Quality,
    /// As reported by the service.
    pub md5: Option<Arc<str>>,
    /// The partial file, and how many of its bytes are valid.
    pub part: Option<PathBuf>,
    pub done: u64,
    /// Saved before the file gets its final name. If that file exists after a
    /// restart, the download was complete.
    pub last_step: Option<Downloaded>,
    /// The file that the new one replaces.
    pub replaces: Option<DownloadId>,
    /// The download is only useful if its quality is better than this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<Quality>,
    /// A background download that the user did not request and does not see.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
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
            above: None,
            quiet: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Now {
    /// The URL of the file, and when it was obtained.
    pub address: Option<(Download, Instant)>,
    /// Audio of the song that is already loaded.
    pub loaded: Option<Loaded>,
    /// The data is complete and the final file is being written. This cannot be
    /// interrupted.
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

/// The finished downloads.
#[derive(Default)]
pub(super) struct Files {
    pub list: Vec<Arc<Downloaded>>,
    /// Rebuilt after a change only: there are many files, and jobs change often.
    shown: Option<Shelf>,
}

/// An immutable snapshot of the files.
#[derive(Debug, Clone, Default)]
pub(super) struct Shelf {
    pub files: Arc<[Arc<Downloaded>]>,
    /// The index in `files` of the best file of each track, unless it is missing.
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
                    let place = places.entry(file.item.track()).or_insert(at);
                    if file.quality > self.list[*place].quality {
                        *place = at;
                    }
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
    /// Files in the folder that are not on the list.
    pub found: BTreeMap<u64, Found>,
    pub others: Option<Arc<[Arc<Path>]>>,
    /// The folder that was scanned last.
    pub looked: Option<PathBuf>,
    /// Songs whose background upgrade failed. Not retried until the next start.
    vain: HashSet<Track>,
    /// Files taken off the list, kept so that they can be restored.
    removed: HashMap<DownloadId, Arc<Downloaded>>,
    /// Files restored since the last scan of the folder began, which may have
    /// missed them.
    pub back: HashSet<DownloadId>,
    /// The artists of albums, or `None` while they are being requested.
    pub albums: HashMap<AlbumId, Option<Arc<[ArtistRef]>>>,
    /// Files that are being written or recycled, so nothing else may touch them.
    pub held: HashSet<DownloadId>,
    opened: Option<Opened>,
}

impl Lists {
    pub fn sort_files(&mut self) {
        let files = self.files.edit();
        files.sort_by_key(|file| (file.finished_at, file.id));
    }
}

pub(super) struct Hub {
    pub config: DownloadsConfig,
    pub clock: Arc<dyn Clock>,
    settings: RefCell<DownloadSettings>,
    /// Never borrowed across an await point.
    lists: RefCell<Lists>,
    shown: Arc<Shown<DownloadsState>>,
    progress: ProgressMap,
    pub tally: SharedTally,
    /// Notified when something in the folder changed.
    pub stirred: Arc<Signal>,
    /// Scan the folder without waiting for changes to settle.
    pub hurry: Cell<bool>,
    pub watching: RefCell<Option<(PathBuf, RecommendedWatcher)>>,
    /// Notified after each request for an album.
    asked: Signal,
    /// Notified when a file is no longer in [`Lists::held`].
    pub let_go: Signal,
    /// Notified when something starts to wait for that.
    #[cfg(test)]
    pub held_up: Signal,
    /// Folders in which copies for new tags were made since the start.
    pub worked_in: RefCell<BTreeSet<PathBuf>>,
    /// Whether the state will be published shortly.
    pub is_showing: Cell<bool>,
    executor: Weak<LocalExecutor<'static>>,
}

fn load(file: &mut rusqlite::Connection) -> rusqlite::Result<[Records; 3]> {
    Ok([
        records::all(file, JOBS)?,
        records::all(file, FILES)?,
        records::all(file, FOUND)?,
    ])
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
        self.spawn(Self::sweep);
        self.spawn(Self::follow_folder);
    }

    async fn write_all(self: &Rc<Self>) {
        let all = self.lists().queue.which(None, |_| true);
        self.save(&all);
        let files = self.lists().files.list.clone();
        self.save_files(&files);
        let found = {
            let lists = self.lists();
            records::texts(lists.found.iter().map(|(id, found)| (*id, found)))
        };
        drop(records::save(&self.config.database, FOUND, found));
        let opened = self.config.database.opened().await.ok();
        self.lists().opened = opened;
        self.show();
    }

    async fn close(self: &Rc<Self>) {
        self.end_move().await;
        self.wait_for_held(None).await;
        self.stop_busy(None, &JobState::Paused);
        let cancelled = self.lists().queue.all_cancelled();
        let parts = self.give_up(&cancelled);
        parts.iter().for_each(Parts::discard);
        // Waits until all earlier database work is done.
        let _ = self.config.database.flush().await;
        transfer::remove_parts_dir(&self.settings().folder);
        for folder in self.worked_in.take() {
            transfer::remove_parts_dir(&folder);
        }
    }
}

impl Hub {
    pub fn new(
        config: DownloadsConfig,
        clock: Arc<dyn Clock>,
        shown: Arc<Shown<DownloadsState>>,
        progress: ProgressMap,
        tally: SharedTally,
        executor: &Rc<LocalExecutor<'static>>,
    ) -> Rc<Self> {
        let lists = Lists {
            queue: Queue::new(config.settings.at_once),
            files: Files::default(),
            mover: None,
            found: BTreeMap::new(),
            others: None,
            looked: None,
            vain: HashSet::new(),
            removed: HashMap::new(),
            back: HashSet::new(),
            albums: HashMap::new(),
            held: HashSet::new(),
            opened: None,
        };
        Rc::new(Self {
            settings: RefCell::new(config.settings.clone()),
            config,
            clock,
            lists: RefCell::new(lists),
            shown,
            progress,
            tally,
            stirred: Arc::default(),
            hurry: Cell::new(false),
            watching: RefCell::new(None),
            asked: Signal::new(),
            let_go: Signal::new(),
            #[cfg(test)]
            held_up: Signal::new(),
            worked_in: RefCell::default(),
            is_showing: Cell::new(false),
            executor: Rc::downgrade(executor),
        })
    }

    pub fn lists(&self) -> RefMut<'_, Lists> {
        self.lists.borrow_mut()
    }

    pub fn settings(&self) -> DownloadSettings {
        self.settings.borrow().clone()
    }

    // Saved records.

    async fn load(self: &Rc<Self>) {
        let (loaded, opened) = records::load(&self.config.database, load).await;
        let [jobs, files, found] = loaded.unwrap_or_default();
        let jobs = jobs.into_iter();
        let jobs = jobs.filter_map(|(id, record)| Some((id, records::parse(id, &record)?)));
        let jobs: Vec<(u64, queue::Row<Wanted>)> = jobs.collect();
        let files = files.into_iter();
        let files = files.filter_map(|(id, record)| records::parse::<Downloaded>(id, &record));
        let mut files: Vec<_> = files.collect();

        // The program may have exited right after a file got its final name.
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
            // The move was interrupted.
            lists.mover = is_moving.then(|| Mover::resting(MoveState::Paused));
            files.iter().for_each(|file| lists.queue.saw(file.id.0));
            for (id, record) in found {
                lists.queue.saw(id);
                if let Some(found) = records::parse(id, &record) {
                    lists.found.insert(id, found);
                }
            }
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
        // Background downloads are dropped. They start again when the song is
        // played.
        let quiet = self.lists().queue.which(None, |_| true);
        let quiet = quiet.into_iter().filter(|id| self.is_quiet(*id)).collect();
        self.give_up_quietly(quiet);
    }

    fn is_quiet(&self, id: JobId) -> bool {
        let mut lists = self.lists();
        let entry = lists.queue.entry(id);
        entry.is_some_and(|entry| entry.row.what.quiet)
    }

    /// Removes jobs from the list for good.
    fn give_up_quietly(self: &Rc<Self>, ids: Vec<JobId>) {
        if ids.is_empty() {
            return;
        }
        let gone = self.lists().queue.cancel(&ids);
        let numbers = gone.iter().map(|id| id.0).collect();
        drop(records::forget(&self.config.database, JOBS, numbers));
        let parts = self.give_up(&gone);
        if !parts.is_empty() {
            self.spawn(async move |_| {
                unblock(move || parts.iter().for_each(Parts::discard)).await;
            });
        }
    }

    /// Errors are ignored here, because the database reports them itself.
    pub fn save(&self, ids: &[JobId]) {
        let rows = self.lists().queue.texts(ids);
        drop(records::save(&self.config.database, JOBS, rows));
    }

    pub fn save_files(&self, files: &[Arc<Downloaded>]) {
        let rows = records::texts(files.iter().map(|file| (file.id.0, &**file)));
        drop(records::save(&self.config.database, FILES, rows));
    }

    // Published state.

    pub fn show(&self) {
        let mut lists = self.lists();
        lists.queue.sort();
        let entries = lists.queue.entries.iter();
        let entries = entries.filter(|entry| !entry.row.what.quiet);
        let progress = entries.clone().map(|entry| (entry.id, entry.progress()));
        let progress = progress.collect();
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress;
        let jobs = entries.map(|entry| {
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
            others: lists.others.clone(),
        });
    }

    /// Records bytes that were written to the file. Returns true if it is time to
    /// save the progress.
    pub fn advance(&self, id: JobId, bytes: u64) -> bool {
        let mut lists = self.lists();
        let Some(entry) = lists.queue.entry(id) else {
            return false;
        };
        let before = entry.row.what.done;
        entry.row.what.done += bytes;
        entry.arrived(bytes);
        let now = entry.progress();
        if !entry.row.what.quiet {
            let mut progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
            progress.insert(id, now);
        }
        before / CHECKPOINT != now.done / CHECKPOINT
    }

    // Scheduling.

    /// Starts waiting downloads while there is room.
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
            Err(failure) if entry.row.what.quiet => {
                let (kind, detail) = (failure.kind, &failure.detail);
                log::warn!("a song could not be upgraded: {kind:?}: {detail}");
                let track = entry.row.what.item.track();
                if kind != FailureKind::Network {
                    lists.vain.insert(track);
                }
                drop(lists);
                self.give_up_quietly(vec![id]);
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
        self.clock.after(OUTAGE).await;
        if self.lists().queue.try_again() {
            self.pump();
        }
    }

    /// Adds a finished download to the files.
    fn keep(self: &Rc<Self>, id: JobId, replaces: Option<DownloadId>, file: Downloaded) {
        let new = file.id;
        let written = records::text(new.0, &file);
        let kept = file.clone();
        {
            let mut lists = self.lists();
            lists.queue.entries.retain(|entry| entry.id != id);
            let files = lists.files.edit();
            files.retain(|file| Some(file.id) != replaces);
            files.push(Arc::new(file));
        }
        // One transaction, because without the file record only the last step of
        // the job tells about the file after a restart.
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
        self.set_aside_twins(&kept);
        self.take_along(new);
    }

    /// Stops the transfers of these jobs, except those that are already finishing.
    /// The received data is kept.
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
            // Nothing writes to the file any more, but some data may not be on
            // disk yet.
            let synced = fs::File::options()
                .write(true)
                .open(part)
                .and_then(|file| file.sync_all());
            if let Err(error) = synced
                && error.kind() != io::ErrorKind::NotFound
            {
                log::warn!("a paused download could not be synced to disk: {error}");
            }
        }
        self.save(ids);
    }

    fn stop_busy(&self, ids: Option<Vec<JobId>>, state: &JobState) {
        let busy = self.lists().queue.which(ids, JobState::is_busy);
        self.stop(&busy, state);
    }

    /// Returns the artists of an album. Each album is requested once, no matter how
    /// many downloads need it. `None` if the request failed.
    pub async fn album_artists(self: &Rc<Self>, id: AlbumId) -> Option<Arc<[ArtistRef]>> {
        let is_known = self.lists().albums.contains_key(&id);
        if !is_known {
            self.lists().albums.insert(id, None);
            // The caller may stop waiting while others still need the answer.
            self.spawn(async move |hub| {
                let album = hub.config.catalog.album(id).await;
                let album = album.inspect_err(|error| {
                    log::warn!("an album could not be loaded: {error}");
                });
                {
                    let albums = &mut hub.lists().albums;
                    match album {
                        Ok(album) => _ = albums.insert(id, Some(album.summary.artists)),
                        Err(_) => _ = albums.remove(&id),
                    }
                }
                hub.asked.notify();
            });
        }
        loop {
            let mut asked = self.asked.watch();
            if let Some(artists) = self.lists().albums.get(&id)? {
                return Some(artists.clone());
            }
            asked.changed().await;
        }
    }

    // User actions.

    pub fn add(self: &Rc<Self>, items: Vec<Item>, quality: Quality) -> Added {
        let mut added = Added::default();
        self.bring_back(&items.iter().map(Item::track).collect());
        self.speak_of(items.iter().map(Item::key).collect());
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
            // A download whose file is missing is downloaded again and replaced.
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

    /// Shows background downloads of these items, because the user requested them.
    fn speak_of(&self, items: HashSet<(Track, bool)>) {
        for entry in &mut self.lists().queue.entries {
            if items.contains(&entry.row.what.item.key()) {
                entry.row.what.quiet = false;
            }
        }
    }

    pub fn upgrade(self: &Rc<Self>, songs: Vec<Upgrade>, quality: Quality) -> Vec<JobId> {
        self.speak_of(songs.iter().map(|song| song.item.key()).collect());
        self.queue_upgrades(songs, quality, None)
    }

    pub fn upgrade_quietly(
        self: &Rc<Self>,
        song: Upgrade,
        quality: Quality,
        loaded: Option<Loaded>,
    ) {
        if !self.lists().vain.contains(&song.item.track()) {
            self.queue_upgrades(vec![song], quality, Some(loaded));
        }
    }

    /// Adds upgrades to the queue. `quiet` is set for a background upgrade, with
    /// the audio that is already loaded, if any.
    fn queue_upgrades(
        self: &Rc<Self>,
        songs: Vec<Upgrade>,
        quality: Quality,
        mut quiet: Option<Option<Loaded>>,
    ) -> Vec<JobId> {
        let mut jobs = Vec::new();
        {
            let mut lists = self.lists();
            let lists = &mut *lists;
            let entries = lists.queue.entries.iter();
            let mut coming: HashSet<_> = entries.map(|entry| entry.row.what.item.key()).collect();
            let shelf = lists.files.shown();
            for Upgrade { item, from } in songs {
                let place = shelf.places.get(&item.track());
                let old = place.map(|at| &shelf.files[*at]);
                let above = old.map_or(from, |old| old.quality);
                if above >= quality || !coming.insert(item.key()) {
                    continue;
                }
                let wanted = Wanted {
                    above: Some(above),
                    quiet: quiet.is_some(),
                    ..Wanted::new(Arc::new(item.plain()), quality, old.map(|old| old.id))
                };
                let id = lists.queue.add(wanted, 0, JobState::Waiting);
                if let Some(entry) = lists.queue.entry(id) {
                    entry.now.loaded = quiet.take().flatten();
                }
                jobs.push(id);
            }
        }
        self.save(&jobs);
        self.pump();
        jobs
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

    /// Starts this download now, in place of another one if necessary.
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

    /// Removes jobs that are not busy from the list. Their partial data is kept
    /// for [`REGRET`], so that the user can undo the cancellation.
    fn drop_jobs(self: &Rc<Self>, ids: &[JobId]) {
        let gone = self.lists().queue.cancel(ids);
        if gone.is_empty() {
            return;
        }
        let numbers = gone.iter().map(|id| id.0).collect();
        drop(records::forget(&self.config.database, JOBS, numbers));
        self.spawn(async move |hub| {
            hub.clock.after(REGRET).await;
            let parts = hub.give_up(&gone);
            if !parts.is_empty() {
                unblock(move || parts.iter().for_each(Parts::discard)).await;
            }
        });
    }

    /// Takes the partial files of the jobs that are still canceled. Those start
    /// from the beginning if they are restored later.
    fn give_up(&self, ids: &[JobId]) -> Vec<Parts> {
        let mut lists = self.lists();
        let mut parts = Vec::new();
        for id in ids {
            if let Some(row) = lists.queue.cancelled(*id) {
                parts.extend(row.what.part.take().map(Parts));
                row.what.done = 0;
                row.what.last_step = None;
            }
        }
        parts
    }

    /// Undoes a cancellation, unless the same item was added again since.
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
            // The cause of the failure may be gone.
            self.lists().queue.stopped = None;
        }
        self.pump();
    }

    pub fn set_settings(self: &Rc<Self>, settings: DownloadSettings) {
        self.lists().queue.set_at_once(settings.at_once);
        let folder = settings.folder.clone();
        let old = self.settings.replace(settings);
        if old.folder != folder {
            self.look_now();
            self.lists().queue.stopped = None;
            // They restart in the new folder and keep the received data.
            self.stop_busy(None, &JobState::Waiting);
        }
        let too_many = self.lists().queue.too_many();
        self.stop(&too_many, &JobState::Waiting);
        self.pump();
    }

    // Finished files.

    pub async fn check_files(self: Rc<Self>) {
        let files = self.lists().files.list.clone();
        let there = unblock(move || {
            let there = files.into_iter().map(|file| {
                let is_there = file.path.is_file();
                let is_away = !is_there && !file.root().is_dir();
                (file.id, (file.path.clone(), is_there, is_away))
            });
            there.collect::<HashMap<_, _>>()
        });
        let there = there.await;
        let (mut changed, mut lost) = (false, Vec::new());
        for file in self.lists().files.edit() {
            // The file may have been moved in the meantime.
            let there = there.get(&file.id);
            let there = there.filter(|(path, ..)| *path == file.path);
            let Some((_, is_there, is_away)) = there else {
                continue;
            };
            // During a move, the list can show a copy that has just been deleted
            // again. The move itself notices if the file is gone.
            if matches!(file.moving, Some(Step::To(_))) {
                continue;
            }
            let missing = !is_there;
            if missing && !is_away && file.is_found() && file.moving.is_none() {
                lost.push(file.id);
            }
            if file.missing != missing {
                Arc::make_mut(file).missing = missing;
                changed = true;
            }
        }
        if !lost.is_empty() {
            let numbers = lost.iter().map(|id| id.0).collect();
            drop(records::forget(&self.config.database, FILES, numbers));
            let mut lists = self.lists();
            let files = lists.files.edit();
            files.retain(|file| !lost.contains(&file.id));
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
        self.hide(&removed);
        self.show();
        if !recycle {
            return Vec::new();
        }
        let files = all_files(&removed);
        let kept = of_songs(unblock(move || paths::recycle(files)).await);
        self.unhide(&removed);
        self.put_back(kept.iter().map(|(id, _)| *id));
        kept
    }

    pub async fn restore(self: Rc<Self>, ids: Vec<DownloadId>) -> Vec<(DownloadId, Error)> {
        let removed: Vec<_> = {
            let lists = self.lists();
            let files = ids.iter().filter_map(|id| lists.removed.get(id));
            files.cloned().collect()
        };
        let files = all_files(&removed);
        let failed = of_songs(unblock(move || paths::unrecycle(files)).await);
        self.put_back(ids.into_iter());
        self.spawn(Self::check_files);
        failed
    }

    fn put_back(&self, ids: impl Iterator<Item = DownloadId>) {
        let back: Vec<_> = {
            let mut lists = self.lists();
            ids.filter_map(|id| lists.removed.remove(&id)).collect()
        };
        self.unhide(&back);
        {
            let mut lists = self.lists();
            lists.files.edit().extend(back.iter().cloned());
            lists.back.extend(back.iter().map(|file| file.id));
            lists.sort_files();
        }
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

/// Returns all files that belong to the downloads. A lyrics file is only included
/// if it was saved with the song, since others may belong to someone else.
pub(super) fn all_files(files: &[Arc<Downloaded>]) -> Vec<(Option<DownloadId>, PathBuf)> {
    let lyrics = files.iter().filter(|file| file.lyrics);
    let lyrics = lyrics.map(|file| (None, file.path.with_extension("lrc")));
    let files = files.iter().map(|it| (Some(it.id), it.path.to_path_buf()));
    files.chain(lyrics).collect()
}

/// Drops the failures of lyrics files, which do not matter.
fn of_songs(failed: Vec<(Option<DownloadId>, Error)>) -> Vec<(DownloadId, Error)> {
    let failed = failed.into_iter();
    failed
        .filter_map(|(id, error)| Some((id?, error)))
        .collect()
}
