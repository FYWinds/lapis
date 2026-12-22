//! Taking the files that are here along into another folder.
//!
//! Where a file is going is written down before anything happens to it, so that
//! after a restart in the middle it is known which of the two places has it.

use std::{
    collections::HashSet,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use blocking::unblock;
use lapis_disk::Signal;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use super::{
    hub::Hub,
    job::{DownloadId, Downloaded, FailureKind},
    naming,
    transfer::{self, SPARE, digest},
};
use crate::{
    Failure, Progress, paths, text,
    transfers::{Meter, Reason as _},
    worker::Hub as _,
};

/// Files moved in one go within a disk. Writing down where they go takes longer
/// than moving them.
const BATCH: usize = 32;
/// Copied at a time; in between it can be stopped.
const PIECE: usize = 1 << 20;

type Outcome<T> = Result<T, Failure>;

/// Files on their way into the folder of the downloads.
#[derive(Debug, Clone, PartialEq)]
pub struct Moving {
    pub state: MoveState,
    /// How many are in the folder now.
    pub moved: usize,
    /// How many are still to come.
    pub left: usize,
    /// These stayed where they were, and why.
    pub failed: Arc<[(DownloadId, Failure)]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MoveState {
    Running,
    /// By the user, or because the program was closed.
    Paused,
    /// Nothing can be moved for this reason.
    Stopped(Failure),
    /// All that could be moved were.
    Done,
}

/// What is written down with a file that is to be moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Step {
    Waiting,
    /// It is here, or where it was before, or both.
    To(Arc<Path>),
}

pub(super) struct Mover {
    now: Now,
    moved: usize,
    failed: Vec<(DownloadId, Failure)>,
}

enum Now {
    Running(Work),
    Resting(MoveState),
}

/// A move that is going on.
struct Work {
    wish: Wish,
    /// Something is done with these at the moment.
    busy: HashSet<DownloadId>,
    /// Others want to do something with these.
    leave: HashSet<DownloadId>,
    /// Ends the copy that is being made.
    abort: Arc<AtomicBool>,
    /// Tells when nothing is done any more with one of them.
    released: Signal,
}

/// What is wanted of it.
#[derive(Clone, Copy, PartialEq)]
enum Wish {
    Go,
    Pause,
    Cancel,
}

impl Work {
    fn new() -> Self {
        Self {
            wish: Wish::Go,
            busy: HashSet::new(),
            leave: HashSet::new(),
            abort: Arc::default(),
            released: Signal::new(),
        }
    }

    fn end(&mut self, wish: Wish) {
        self.wish = wish;
        self.abort.store(true, Ordering::Relaxed);
    }
}

impl Mover {
    pub fn resting(state: MoveState) -> Self {
        Self {
            now: Now::Resting(state),
            moved: 0,
            failed: Vec::new(),
        }
    }

    fn work(&mut self) -> Option<&mut Work> {
        match &mut self.now {
            Now::Running(work) => Some(work),
            Now::Resting(_) => None,
        }
    }

    pub fn shown(&self, files: &[Arc<Downloaded>]) -> Moving {
        Moving {
            state: match &self.now {
                Now::Running(_) => MoveState::Running,
                Now::Resting(state) => state.clone(),
            },
            moved: self.moved,
            left: files.iter().filter(|file| file.moving.is_some()).count(),
            failed: self.failed.iter().cloned().collect(),
        }
    }
}

/// How far the move has come, in bytes.
#[derive(Default)]
pub(super) struct Tally {
    done: u64,
    size: u64,
    meter: Meter,
}

pub(super) type SharedTally = Arc<Mutex<Tally>>;

pub(super) fn lock(tally: &Mutex<Tally>) -> MutexGuard<'_, Tally> {
    tally.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tally {
    fn add(&mut self, bytes: u64) {
        self.done += bytes;
        self.meter.add(bytes);
    }

    pub fn progress(&self) -> Progress {
        Progress {
            done: self.done,
            size: self.size,
            speed: self.meter.speed(),
        }
    }
}

impl Downloaded {
    /// The folder it was put into, with directories in between.
    pub(super) fn root(&self) -> &Path {
        let parent = || self.path.parent().unwrap_or(&self.path);
        self.root.as_deref().unwrap_or_else(parent)
    }

    pub(super) fn is_in(&self, folder: &Path) -> bool {
        paths::key(self.root()) == paths::key(folder)
    }

    fn arrive(&mut self, to: &Arc<Path>) {
        let below = self.path.strip_prefix(self.root());
        let depth = below.map_or(1, |below| below.components().count());
        self.root = to.ancestors().nth(depth).map(Into::into);
        self.path = to.clone();
    }
}

fn lyrics_of(path: &Path) -> PathBuf {
    path.with_extension("lrc")
}

fn temporary(folder: &Path, id: DownloadId) -> PathBuf {
    folder.join(transfer::PARTS).join(format!("{}.move", id.0))
}

/// Where a file is going.
#[derive(Clone)]
struct Plan {
    id: DownloadId,
    from: Arc<Path>,
    to: Arc<Path>,
    root: PathBuf,
    size: u64,
    lyrics: bool,
}

enum Moved {
    Yes,
    /// It has to be copied.
    OtherDisk,
    /// Another file took the name.
    Taken,
    /// There is no file.
    Gone,
    /// Somebody wanted it to end.
    Aborted,
}

impl Hub {
    // What the user does.

    pub fn move_files(self: &Rc<Self>, ids: Vec<DownloadId>) {
        let ids: HashSet<_> = ids.into_iter().collect();
        let folder = self.settings().folder;
        let marked: Vec<_> = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let mut marked = Vec::new();
            for file in lists.files.edit() {
                if ids.contains(&file.id)
                    && !file.missing
                    && file.moving.is_none()
                    && !file.is_in(&folder)
                {
                    Arc::make_mut(file).moving = Some(Step::Waiting);
                    marked.push(file.clone());
                }
            }
            let is_over = |mover: &Mover| match &mover.now {
                Now::Running(work) => work.wish == Wish::Cancel,
                Now::Resting(state) => *state == MoveState::Done,
            };
            match lists.mover.take() {
                Some(mut mover) if !is_over(&mover) => {
                    mover.failed.retain(|(id, _)| !ids.contains(id));
                    lists.mover = Some(mover);
                }
                old => {
                    let mut mover = Mover::resting(MoveState::Paused);
                    // The end of the old one is the beginning of this one.
                    if let Some(old) = old {
                        mover.now = old.now;
                    }
                    lists.mover = Some(mover);
                    *lock(&self.tally) = Tally::default();
                }
            }
            marked
        };
        self.save_files(&marked);
        self.go_on_moving();
    }

    pub fn go_on_moving(self: &Rc<Self>) {
        let mut is_new = false;
        if let Some(mover) = &mut self.lists().mover {
            match &mut mover.now {
                Now::Running(work) => work.wish = Wish::Go,
                Now::Resting(_) => {
                    mover.now = Now::Running(Work::new());
                    is_new = true;
                }
            }
        }
        if is_new {
            self.spawn(Self::move_all);
        }
        self.show();
    }

    pub fn pause_move(&self) {
        let mut lists = self.lists();
        if let Some(work) = lists.mover.as_mut().and_then(Mover::work) {
            work.end(Wish::Pause);
        }
    }

    pub fn cancel_move(&self) {
        let left: Vec<_> = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let busy = match &mut lists.mover {
                None => return,
                Some(Mover {
                    now: Now::Running(work),
                    ..
                }) => {
                    work.end(Wish::Cancel);
                    work.busy.clone()
                }
                resting => {
                    *resting = None;
                    HashSet::new()
                }
            };
            let files = lists.files.edit().iter_mut();
            let left = files.filter(|file| file.moving.is_some() && !busy.contains(&file.id));
            left.map(|file| {
                Arc::make_mut(file).moving = None;
                file.clone()
            })
            .collect()
        };
        self.save_files(&left);
        self.show();
    }

    /// Waits until nothing is moved any more.
    pub async fn end_move(&self) {
        self.pause_move();
        loop {
            let mut released = {
                let mut lists = self.lists();
                let Some(work) = lists.mover.as_mut().and_then(Mover::work) else {
                    return;
                };
                work.released.watch()
            };
            released.changed().await;
        }
    }

    /// Has these files left alone, for whoever is about to do something else
    /// with them. They are not moved any more.
    pub async fn keep_from_moving(&self, ids: &[DownloadId]) {
        let ids: HashSet<_> = ids.iter().copied().collect();
        loop {
            let mut released = {
                let mut lists = self.lists();
                let Some(work) = lists.mover.as_mut().and_then(Mover::work) else {
                    break;
                };
                if ids.is_disjoint(&work.busy) {
                    work.leave.retain(|id| !ids.contains(id));
                    break;
                }
                work.leave.extend(&ids);
                work.abort.store(true, Ordering::Relaxed);
                work.released.watch()
            };
            released.changed().await;
        }
        for file in self.lists().files.edit() {
            if file.moving.is_some() && ids.contains(&file.id) {
                Arc::make_mut(file).moving = None;
            }
        }
    }

    /// One more file is here. It may have been loaded into the old folder while
    /// the others were on their way to the new one.
    pub fn take_along(self: &Rc<Self>, id: DownloadId) {
        let folder = self.settings().folder;
        let marked = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let goes_on = lists.mover.as_ref().is_some_and(|mover| match &mover.now {
                Now::Running(work) => work.wish == Wish::Go,
                Now::Resting(state) => *state == MoveState::Done,
            });
            let mut files = lists.files.edit().iter_mut();
            let file = files.find(|file| goes_on && file.id == id && !file.is_in(&folder));
            file.map(|file| {
                Arc::make_mut(file).moving = Some(Step::Waiting);
                file.clone()
            })
        };
        if let Some(file) = marked {
            self.save_files(&[file]);
            self.go_on_moving();
        }
    }

    // The work.

    async fn move_all(self: Rc<Self>) {
        let result = self.move_waiting().await;
        {
            let mut lists = self.lists();
            let Some(mover) = &mut lists.mover else {
                return;
            };
            let wish = mover.work().map_or(Wish::Cancel, |work| work.wish);
            let state = match (result, wish) {
                (Err(failure), Wish::Go) => MoveState::Stopped(failure),
                (_, Wish::Pause) => MoveState::Paused,
                _ => MoveState::Done,
            };
            if state == MoveState::Done {
                let mut tally = lock(&self.tally);
                tally.size = tally.done;
            }
            match wish {
                Wish::Cancel => lists.mover = None,
                _ => mover.now = Now::Resting(state),
            }
        }
        self.show();
    }

    async fn move_waiting(self: &Rc<Self>) -> Outcome<()> {
        let mut checked = None;
        loop {
            let folder = self.settings().folder;
            let Some(files) = self.waiting_files() else {
                return Ok(());
            };
            if checked.as_ref() != Some(&folder) {
                let all = self.files_to_move();
                let folder = folder.clone();
                unblock(move || check(&folder, &all)).await?;
            }
            checked = Some(folder.clone());

            let plans = {
                let folder = folder.clone();
                unblock(move || plan(&files, &folder)).await?
            };
            let Some(plans) = self.begin(plans).await else {
                continue;
            };
            let moved = {
                let plans = plans.clone();
                unblock(move || plans.iter().map(rename).collect::<Vec<_>>()).await
            };
            let mut stop = None;
            for (plan, moved) in plans.into_iter().zip(moved) {
                let moved = match moved {
                    Ok(Moved::OtherDisk) => self.copy_over(&plan, &folder).await,
                    Ok(Moved::Yes) => {
                        lock(&self.tally).add(plan.size);
                        Ok(Moved::Yes)
                    }
                    moved => moved,
                };
                // What was moved was moved, whatever became of the others.
                stop = stop.or(self.settle(&plan, moved).err());
            }
            self.show();
            if let Some(failure) = stop {
                return Err(failure);
            }
        }
    }

    /// The next ones that have their turn. `None` if there are no more, or if
    /// nobody wants it any more.
    fn waiting_files(&self) -> Option<Vec<Arc<Downloaded>>> {
        let mut lists = self.lists();
        let work = lists.mover.as_mut()?.work();
        let work = work.filter(|work| work.wish == Wish::Go)?;
        // Whatever it was meant for is over.
        work.abort = Arc::default();
        let leave = work.leave.clone();
        let files = lists.files.list.iter();
        let waiting = files
            .filter(|file| file.moving == Some(Step::Waiting) && !leave.contains(&file.id))
            .take(BATCH)
            .cloned();
        Some(waiting.collect::<Vec<_>>()).filter(|files| !files.is_empty())
    }

    fn files_to_move(&self) -> Vec<Arc<Downloaded>> {
        let lists = self.lists();
        let files = lists.files.list.iter();
        files
            .filter(|file| file.moving.is_some())
            .cloned()
            .collect()
    }

    /// Writes down where these are going. Only the ones that are still wanted
    /// there.
    async fn begin(&self, plans: Vec<Plan>) -> Option<Vec<Plan>> {
        let mut going = Vec::with_capacity(plans.len());
        let files = {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let work = lists.mover.as_mut()?.work();
            let work = work.filter(|work| work.wish == Wish::Go)?;
            let mut files = Vec::with_capacity(plans.len());
            for plan in plans {
                let mut all = lists.files.edit().iter_mut();
                let file = all.find(|file| file.id == plan.id);
                let is_wanted = |file: &&mut Arc<Downloaded>| {
                    file.moving == Some(Step::Waiting)
                        && file.path == plan.from
                        && !work.leave.contains(&plan.id)
                };
                if let Some(file) = file.filter(is_wanted) {
                    Arc::make_mut(file).moving = Some(Step::To(plan.to.clone()));
                    files.push(file.clone());
                    work.busy.insert(plan.id);
                    going.push(plan);
                }
            }
            let left = lists.files.list.iter().filter(|f| f.moving.is_some());
            let mut tally = lock(&self.tally);
            tally.size = tally.done + left.map(|file| file.size).sum::<u64>();
            files
        };
        self.save_files(&files);
        let _ = self.config.database.flush().await;
        Some(going)
    }

    /// Notes what became of a file. Fails if it will be the same with all
    /// others.
    fn settle(&self, plan: &Plan, moved: Outcome<Moved>) -> Outcome<()> {
        let (mut stop, mut saved) = (None, None);
        {
            let mut guard = self.lists();
            let lists = &mut *guard;
            let Some(mover) = &mut lists.mover else {
                return Ok(());
            };
            let Now::Running(work) = &mut mover.now else {
                return Ok(());
            };
            work.busy.remove(&plan.id);
            let is_wanted = work.wish != Wish::Cancel && !work.leave.contains(&plan.id);
            let again = is_wanted.then_some(Step::Waiting);
            work.released.notify();
            let mut files = lists.files.edit().iter_mut();
            if let Some(file) = files.find(|file| file.id == plan.id) {
                let file = Arc::make_mut(file);
                file.moving = None;
                match moved {
                    Ok(Moved::Yes) => {
                        if file.path != plan.to {
                            file.arrive(&plan.to);
                        }
                        mover.moved += 1;
                    }
                    Ok(Moved::Gone) => file.missing = true,
                    Ok(Moved::Taken | Moved::Aborted | Moved::OtherDisk) => file.moving = again,
                    Err(failure) if failure.kind.stops_all() && !is_about_one(&failure) => {
                        file.moving = again;
                        stop = Some(failure);
                    }
                    Err(failure) => {
                        log::warn!(
                            "a file is not moved: {:?}: {}",
                            failure.kind,
                            failure.detail
                        );
                        mover.failed.push((plan.id, failure));
                    }
                }
                saved = Some(Arc::new(file.clone()));
            }
        }
        self.save_files(saved.as_slice());
        stop.map_or(Ok(()), Err)
    }

    /// Takes a file to another disk. It is only gone from the old one when all
    /// of it is on the new one, and at every moment one of them is shown.
    async fn copy_over(&self, plan: &Plan, folder: &Path) -> Outcome<Moved> {
        let abort = {
            let mut lists = self.lists();
            let work = lists.mover.as_mut().and_then(Mover::work);
            work.map(|work| work.abort.clone())
        };
        let Some(abort) = abort else {
            return Ok(Moved::Aborted);
        };
        let temporary = temporary(folder, plan.id);
        let copied = {
            let (plan, tally) = (plan.clone(), self.tally.clone());
            unblock(move || {
                let copied = copy(&plan, &temporary, &abort, &tally);
                if !matches!(copied, Ok(Moved::Yes)) {
                    let _ = fs::remove_file(temporary);
                }
                copied
            })
        };
        let copied = copied.await?;
        if !matches!(copied, Moved::Yes) {
            return Ok(copied);
        }
        self.show_at(plan, &plan.to);
        let left = {
            let plan = plan.clone();
            unblock(move || leave_old(&plan))
        };
        if let Err(error) = left.await {
            self.show_at(plan, &plan.from);
            return Err(error.into());
        }
        Ok(Moved::Yes)
    }

    fn show_at(&self, plan: &Plan, place: &Arc<Path>) {
        {
            let mut lists = self.lists();
            let mut files = lists.files.edit().iter_mut();
            if let Some(file) = files.find(|file| file.id == plan.id) {
                let file = Arc::make_mut(file);
                if *place == plan.from {
                    file.path = plan.from.clone();
                    file.root = Some(plan.root.as_path().into());
                } else {
                    file.arrive(place);
                }
            }
        }
        self.show();
    }
}

/// The folder was found to be good before, so this is about the file.
fn is_about_one(failure: &Failure) -> bool {
    failure.kind == FailureKind::NoPermission
}

/// Whether everything can go into the folder.
fn check(folder: &Path, files: &[Arc<Downloaded>]) -> Outcome<()> {
    transfer::prepare(folder)?;
    let others = files
        .iter()
        .filter(|file| !paths::is_same_disk(&file.path, folder));
    let needed: u64 = others.map(|file| file.size).sum();
    if needed == 0 {
        return Ok(());
    }
    let (free, _) = paths::disk_space(folder)?;
    has_room(needed, free)
}

fn has_room(needed: u64, free: u64) -> Outcome<()> {
    let needed = needed.saturating_add(SPARE);
    if free < needed {
        let detail = format!("{needed} bytes are needed and {free} are free");
        return Err(Failure::new(FailureKind::DiskFull, detail));
    }
    Ok(())
}

/// Finds names for the next files: many within a disk, one to another disk.
fn plan(files: &[Arc<Downloaded>], folder: &Path) -> Outcome<Vec<Plan>> {
    let mut plans: Vec<Plan> = Vec::new();
    let mut taken = HashSet::new();
    for file in files {
        let is_other = !paths::is_same_disk(&file.path, folder);
        if is_other && !plans.is_empty() {
            break;
        }
        let name = file.path.file_name().unwrap_or_default().as_ref();
        let below = file.path.strip_prefix(file.root()).unwrap_or(name);
        let place = folder.join(below);
        if let Some(dir) = place.parent() {
            fs::create_dir_all(dir)?;
        }
        let extension = place.extension().unwrap_or_default().to_string_lossy();
        let named = place.with_extension("");
        let mut numbers = (0..).map(|number| naming::numbered(&named, number, &extension));
        let is_free = |to: &PathBuf| {
            let is_there = |path: &Path| path.symlink_metadata().is_ok();
            !is_there(to)
                && !taken.contains(&paths::key(to))
                && !(file.lyrics && is_there(&lyrics_of(to)))
        };
        let Some(to) = numbers.find(is_free) else {
            continue;
        };
        taken.insert(paths::key(&to));
        if file.lyrics {
            taken.insert(paths::key(&lyrics_of(&to)));
        }
        plans.push(Plan {
            id: file.id,
            from: file.path.clone(),
            to: to.into(),
            root: file.root().into(),
            size: file.size,
            lyrics: file.lyrics,
        });
        if is_other {
            break;
        }
    }
    Ok(plans)
}

/// Moves a file within a disk.
fn rename(plan: &Plan) -> Outcome<Moved> {
    match paths::move_new(&plan.from, &plan.to) {
        Ok(()) => {}
        Err(error) => {
            return match error.kind() {
                io::ErrorKind::CrossesDevices => Ok(Moved::OtherDisk),
                io::ErrorKind::AlreadyExists => Ok(Moved::Taken),
                io::ErrorKind::NotFound if !plan.from.exists() => Ok(Moved::Gone),
                io::ErrorKind::NotFound => {
                    Err(Failure::new(FailureKind::NoFolder, error.to_string()))
                }
                _ => Err(error.into()),
            };
        }
    }
    if plan.lyrics {
        move_lyrics(&plan.from, &plan.to);
    }
    remove_empty(&plan.from, &plan.root);
    Ok(Moved::Yes)
}

fn move_lyrics(from: &Path, to: &Path) {
    let (from, to) = (lyrics_of(from), lyrics_of(to));
    if !from.exists() {
        return;
    }
    let moved = paths::move_new(&from, &to).or_else(|_| {
        let text = fs::read(&from)?;
        File::create_new(&to)?.write_all(&text)?;
        fs::remove_file(&from)
    });
    if let Err(error) = moved {
        log::warn!("the lyrics of a file stay behind: {error}");
    }
}

/// Directories that were made for the files go with the last of them.
fn remove_empty(file: &Path, root: &Path) {
    let dirs = file.ancestors().skip(1);
    for dir in dirs.take_while(|dir| *dir != root && dir.starts_with(root)) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
    }
}

/// Makes a copy, looks whether it is right, and gives it its name.
fn copy(plan: &Plan, temporary: &Path, abort: &AtomicBool, tally: &Mutex<Tally>) -> Outcome<Moved> {
    let mut from = match File::open(&plan.from) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Moved::Gone),
        Err(error) => return Err(error.into()),
    };
    let meta = from.metadata()?;
    let (free, _) = paths::disk_space(temporary)?;
    has_room(meta.len(), free)?;
    let mut to = File::create(temporary)?;
    let mut hash = Md5::new();
    let mut piece = vec![0; PIECE];
    let mut copied = 0;
    // What does not come to an end was not done.
    let take_back = |copied: u64| {
        let mut tally = lock(tally);
        tally.done = tally.done.saturating_sub(copied);
    };
    let result = loop {
        if abort.load(Ordering::Relaxed) {
            break Ok(false);
        }
        let count = match from.read(&mut piece) {
            Ok(0) => break Ok(true),
            Ok(count) => count,
            Err(error) => break Err(error),
        };
        hash.update(&piece[..count]);
        if let Err(error) = to.write_all(&piece[..count]) {
            break Err(error);
        }
        copied += count as u64;
        lock(tally).add(count as u64);
    };
    let finish = || -> Outcome<Moved> {
        if !result? {
            return Ok(Moved::Aborted);
        }
        if let Ok(modified) = meta.modified() {
            let _ = to.set_modified(modified);
        }
        to.sync_all()?;
        drop(to);
        if digest(temporary)? != text::hex(&hash.finalize()) {
            let detail = "the copy is not like the file";
            return Err(Failure::new(FailureKind::Damaged, detail));
        }
        match paths::move_new(temporary, &plan.to) {
            Ok(()) => Ok(Moved::Yes),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Moved::Taken),
            Err(error) => Err(error.into()),
        }
    };
    let finished = finish();
    if !matches!(finished, Ok(Moved::Yes)) {
        take_back(copied);
    }
    finished
}

/// The copy is there. If the old file cannot go, the copy does.
fn leave_old(plan: &Plan) -> io::Result<()> {
    if let Err(error) = fs::remove_file(&plan.from) {
        fs::remove_file(&plan.to)?;
        return Err(error);
    }
    if plan.lyrics {
        move_lyrics(&plan.from, &plan.to);
    }
    remove_empty(&plan.from, &plan.root);
    Ok(())
}

/// Finds out how far a file came before the program was stopped, and brings
/// that to an end.
pub(super) fn recover(file: &mut Downloaded) {
    let Some(Step::To(to)) = file.moving.clone() else {
        return;
    };
    file.moving = Some(Step::Waiting);
    let mut arrived = file.clone();
    arrived.arrive(&to);
    let _ = fs::remove_file(temporary(arrived.root(), file.id));
    let is_there = |path: &Path| fs::metadata(path).is_ok_and(|meta| meta.len() == file.size);
    if !is_there(&to) {
        return;
    }
    if file.path.exists() {
        let same = matches!((digest(&file.path), digest(&to)), (Ok(a), Ok(b)) if a == b);
        // Otherwise it is somebody else's.
        if !same {
            return;
        }
        if fs::remove_file(&file.path).is_err() {
            let _ = fs::remove_file(&to);
            return;
        }
    }
    if file.lyrics {
        move_lyrics(&file.path, &to);
    }
    remove_empty(&file.path, file.root());
    arrived.moving = None;
    *file = arrived;
}
