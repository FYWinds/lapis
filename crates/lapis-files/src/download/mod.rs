//! Downloading songs and episodes into a folder.

mod found;
mod hub;
mod job;
mod mover;
mod naming;
#[cfg(test)]
mod tests;
mod transfer;

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
};

use blocking::unblock;
use bytes::Bytes;
use lapis_disk::Watch;
use lapis_model::{Answer, Catalog, Cloud, Error, Quality, Result, Song, Sound, Track};
use lapis_store::{
    Database, Opened, Schema,
    settings::{FileName, Subfolders},
};

pub use job::{DownloadId, Downloaded, FailureKind, Item, Job, JobId, JobState};
pub use mover::{MoveState, Moving};

use self::{
    hub::{Hub, ProgressMap, Shelf},
    mover::SharedTally,
};
use crate::{
    Failure, Progress,
    clock::{Clock, SystemClock},
    paths, records,
    signal::Shown,
    worker::{Hub as _, Worker},
};

/// The tables of [`Downloads`].
pub const SCHEMA: Schema = Schema {
    name: "downloads",
    steps: &[
        |file| {
            file.execute_batch(
                "CREATE TABLE download_jobs (
                    id INTEGER NOT NULL PRIMARY KEY,
                    record TEXT NOT NULL
                );
                CREATE TABLE download_files (
                    id INTEGER NOT NULL PRIMARY KEY,
                    record TEXT NOT NULL
                );",
            )
        },
        |file| {
            records::without_zeros(file, "download_jobs")?;
            records::without_zeros(file, "download_files")
        },
        |file| {
            file.execute_batch(
                "CREATE TABLE download_found (
                    id INTEGER NOT NULL PRIMARY KEY,
                    record TEXT NOT NULL
                );",
            )
        },
    ],
};

/// Loads a picture from exactly this address.
pub type Pictures = Arc<dyn Fn(Arc<str>) -> Answer<Bytes> + Send + Sync>;

pub struct DownloadsConfig {
    /// Has to be opened with [`SCHEMA`].
    pub database: Database,
    pub sound: Arc<dyn Sound>,
    /// For the lyrics beside a song.
    pub catalog: Arc<dyn Catalog>,
    /// For the user's own files.
    pub cloud: Arc<dyn Cloud>,
    pub pictures: Pictures,
    pub settings: DownloadSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadSettings {
    /// Unfinished files are in here, too, in a directory of their own.
    pub folder: PathBuf,
    /// How many are loaded at the same time, at least one.
    pub at_once: usize,
    pub file_name: FileName,
    pub subfolders: Subfolders,
    /// Write the lyrics into a file beside the song.
    pub lyrics: bool,
    /// Pixels of the screen for a logical one of the system, without the scale
    /// of the interface. Covers are made for it.
    pub display_scale: f32,
}

impl DownloadSettings {
    pub fn new(folder: impl Into<PathBuf>) -> Self {
        Self {
            folder: folder.into(),
            at_once: 3,
            file_name: FileName::ArtistTitle,
            subfolders: Subfolders::None,
            lyrics: true,
            display_scale: 1.0,
        }
    }
}

/// How the downloads are at a moment. Cheap to clone.
#[derive(Debug, Clone)]
pub struct DownloadsState {
    /// The records of the last time are there. Until then everything is empty.
    pub loaded: bool,
    /// Whether they were lost, or are not kept.
    pub opened: Opened,
    /// In the order they are loaded in.
    pub jobs: Arc<[Arc<Job>]>,
    shelf: Shelf,
    /// Files that are taken along into another folder. Stays when all of that is
    /// done, until [`Downloads::cancel_move`] or the next start.
    pub moving: Option<Moving>,
    /// Why nothing goes on although there is something waiting. It is over when
    /// the user goes on with anything, or takes another folder; when it is the
    /// network, it also ends by itself.
    pub stopped: Option<Failure>,
    /// By [`Downloads::hold`].
    pub held: bool,
    pub folder: PathBuf,
    /// Music in the folder that is no download: it does not say which song it
    /// is, or there is a better file of that. `None` before anybody has looked.
    pub others: Option<Arc<[Arc<Path>]>>,
}

impl DownloadsState {
    /// What is done, the last one at the end.
    pub fn files(&self) -> &Arc<[Arc<Downloaded>]> {
        &self.shelf.files
    }

    /// The file of a song or an episode, if it is there: then it can be played
    /// without the network. Can be asked for every row of a long list.
    pub fn file_of(&self, track: Track) -> Option<&Arc<Downloaded>> {
        self.shelf.files.get(*self.shelf.places.get(&track)?)
    }

    /// The files that are not in the folder of today, but in one that was used
    /// before. They play from there all the same.
    pub fn elsewhere(&self) -> Vec<DownloadId> {
        self.outside(&self.folder)
    }

    /// The files that would be left behind if this was the folder.
    pub fn outside(&self, folder: &Path) -> Vec<DownloadId> {
        let files = self.files().iter();
        let outside = files.filter(|file| !file.missing && !file.is_in(folder));
        outside.map(|file| file.id).collect()
    }

    /// Where those are.
    pub fn paths_elsewhere(&self) -> Vec<Arc<Path>> {
        let files = self.files().iter();
        let elsewhere = files.filter(|file| !file.missing && !file.is_in(&self.folder));
        elsewhere.map(|file| file.path.clone()).collect()
    }
}

/// What became of a list to download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// The new ones, and those of the list that go on again.
    pub jobs: Vec<JobId>,
    /// How many are here already.
    pub already: usize,
    /// How many are on their way already.
    pub coming: usize,
}

/// A song that there is a file of, to have a better one of it.
#[derive(Debug, Clone)]
pub struct Upgrade {
    pub item: Item,
    /// The quality of that file.
    pub from: Quality,
}

/// Reads from a place on, as [`AudioFile::read_at`](crate::AudioFile::read_at).
pub type ReadAt = Box<dyn Fn(u64, &mut [u8]) -> io::Result<usize> + Send + Sync>;

/// The sound of a song that somebody has already, so that it need not be loaded
/// again if it is what the service gives.
pub struct Loaded {
    pub size: u64,
    pub md5: Arc<str>,
    pub read: ReadAt,
}

/// In bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// By the files that were downloaded and are still there.
    pub used: u64,
    /// On the disk of the folder.
    pub free: u64,
    pub total: u64,
}

/// Loads files, a few at a time, and puts them into a folder with everything
/// that the service's client writes into them.
///
/// Files that the service's client itself has put there count as downloads as
/// well. The folder is followed for that; nothing in it is changed.
///
/// All calls return at once, and what they ask for happens in the background,
/// whether or not anybody waits for the answer. [`Downloads::watch`] tells when
/// something came of it.
///
/// After a restart, what was not done is paused and goes on where it was. The
/// address of a song is only asked for when its turn comes: that may count for
/// a limit.
pub struct Downloads {
    shown: Arc<Shown<DownloadsState>>,
    progress: ProgressMap,
    tally: SharedTally,
    worker: Worker<Hub>,
}

impl Downloads {
    pub fn open(config: DownloadsConfig) -> Self {
        Self::build(config, Arc::new(SystemClock))
    }

    fn build(config: DownloadsConfig, clock: Arc<dyn Clock>) -> Self {
        let shown = Arc::new(Shown::new(DownloadsState {
            loaded: false,
            opened: Opened::AsLeft,
            jobs: Arc::default(),
            shelf: Shelf::default(),
            moving: None,
            stopped: None,
            held: false,
            folder: config.settings.folder.clone(),
            others: None,
        }));
        let (progress, tally) = (ProgressMap::default(), SharedTally::default());
        let worker = Worker::start("lapis downloads", {
            let (shown, progress, tally) = (shown.clone(), progress.clone(), tally.clone());
            move |executor| Hub::new(config, clock, shown, progress, tally, executor)
        });
        Self {
            shown,
            progress,
            tally,
            worker,
        }
    }

    pub fn state(&self) -> Arc<DownloadsState> {
        self.shown.get()
    }

    /// Tells about changes of the state from now on, though not about
    /// [`Downloads::progress`].
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    /// How far all of them have come at this moment.
    pub fn progress(&self) -> HashMap<JobId, Progress> {
        let progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.clone()
    }

    /// With another folder, what is on its way ends up there, with what has come
    /// so far. The files that are here stay where they are; see
    /// [`Downloads::move_files`].
    pub fn set_settings(&self, settings: DownloadSettings) {
        self.worker.tell(move |hub| hub.set_settings(settings));
    }

    /// Nothing is loaded while this is on, for as long as there is no network
    /// or nobody is signed in. Turning it off goes on, also if it was not on.
    pub fn hold(&self, held: bool) {
        self.worker.tell(move |hub| hub.hold(held));
    }

    // What is on its way.

    /// Puts songs at the end of the queue. What is here already or on its way
    /// is left out; what was paused or has failed goes on where it stands.
    pub fn add(&self, items: Vec<Item>, quality: Quality) -> Answer<Added> {
        self.worker.ask(move |hub| hub.add(items, quality))
    }

    pub fn pause(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.pause(Some(jobs)));
    }

    pub fn pause_all(&self) {
        self.worker.tell(|hub| hub.pause(None));
    }

    /// Goes on with what is paused, and tries again what failed.
    pub fn resume(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.resume(Some(jobs)));
    }

    /// Goes on with everything that is paused.
    pub fn resume_all(&self) {
        self.worker.tell(|hub| hub.resume(None));
    }

    /// Tries everything again that failed and can end better.
    pub fn retry_all(&self) {
        self.worker.tell(|hub| hub.retry_failed());
    }

    /// Loads this one now. If there is no room for one more, the last one that
    /// began waits again.
    pub fn load_first(&self, job: JobId) {
        self.worker.tell(move |hub| hub.first(job));
    }

    /// Takes them off the list. What has come so far is thrown away a little
    /// later, or when this is closed.
    pub fn cancel(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.cancel(jobs));
    }

    /// Takes back a cancellation. Those go on where they were, unless that was
    /// thrown away by now. Works until the next start.
    pub fn restore_jobs(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.restore_jobs(&jobs));
    }

    // What is here.

    /// Loads files again, in another quality if one is given. The old file goes
    /// into the recycle bin once the new one is there.
    pub fn redo(&self, files: Vec<DownloadId>, quality: Option<Quality>) -> Answer<Vec<JobId>> {
        self.worker.ask(move |hub| hub.redo(&files, quality))
    }

    /// Loads better files of songs, if there are any. They go into the folder
    /// like all others. Old ones that are in there go into the recycle bin once
    /// the new ones are there; those in other places stay.
    pub fn upgrade(&self, songs: Vec<Upgrade>, quality: Quality) -> Answer<Vec<JobId>> {
        self.worker.ask(move |hub| hub.upgrade(songs, quality))
    }

    /// The same for one song while nobody waits for it: it is not on the list,
    /// and only the log tells if it comes to nothing.
    pub fn upgrade_quietly(&self, song: Upgrade, quality: Quality, loaded: Option<Loaded>) {
        self.worker
            .tell(move |hub| hub.upgrade_quietly(song, quality, loaded));
    }

    /// Takes files off the list. With `recycle` they go into the recycle bin,
    /// with the lyrics that came with them. Answers with the ones that could not
    /// go, which are still on the list.
    pub fn remove(
        &self,
        files: Vec<DownloadId>,
        recycle: bool,
    ) -> Answer<Vec<(DownloadId, Error)>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.remove(&files, recycle).await))
    }

    /// Takes back [`Downloads::remove`]. The files come out of the recycle bin.
    /// Answers with the ones that did not, which are missing then. Works until
    /// the next start.
    pub fn restore(&self, files: Vec<DownloadId>) -> Answer<Vec<(DownloadId, Error)>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.restore(files).await))
    }

    /// Takes files along into the folder of the settings, with their lyrics and
    /// with the directories they are in; names that are taken get a number. They
    /// can be played at any time: what plays goes on, and to another disk they
    /// are copied before the old ones go.
    ///
    /// One that cannot go stays where it was, and can be tried again. To take
    /// everything back, set the old folder and move them once more. After a
    /// restart in the middle it is paused.
    pub fn move_files(&self, files: Vec<DownloadId>) {
        self.worker.tell(move |hub| hub.move_files(files));
    }

    /// How far that has come at this moment, in bytes.
    pub fn move_progress(&self) -> Progress {
        mover::lock(&self.tally).progress()
    }

    pub fn pause_move(&self) {
        self.worker.tell(|hub| hub.pause_move());
    }

    /// Also when it was stopped by a failure.
    pub fn resume_move(&self) {
        self.worker.tell(|hub| hub.go_on_moving());
    }

    /// What was moved stays there, and the rest where it is. Also for a move
    /// that is done and needs not be shown any longer.
    pub fn cancel_move(&self) {
        self.worker.tell(|hub| hub.cancel_move());
    }

    /// Looks which files are still there. That also happens at the start.
    pub fn check_files(&self) {
        self.worker.tell(|hub| hub.spawn(Hub::check_files));
    }

    pub fn space(&self) -> Answer<Space> {
        let state = self.state();
        let files = state.files().iter().filter(|file| !file.missing);
        let used = files.map(|file| file.size).sum();
        let folder = state.folder.clone();
        Box::pin(async move {
            let space = unblock(move || paths::disk_space(&folder)).await;
            let (free, total) = space.map_err(paths::storage)?;
            Ok(Space { used, free, total })
        })
    }
}

/// What the file of a song is called, from the folder of the downloads on, to
/// show what the settings mean.
pub fn name_of(
    song: &Song,
    file_name: FileName,
    subfolders: Subfolders,
    extension: &str,
) -> PathBuf {
    let names = transfer::names_of(song, String::new());
    let folder = Path::new("");
    let path = naming::path(folder, &names, file_name, subfolders, false, extension);
    naming::numbered(&path, 0, extension)
}

/// Whether songs can be downloaded into a folder, for when the user chooses
/// one. It is made if it is not there.
pub fn check_folder(folder: impl Into<PathBuf>) -> impl Future<Output = Result<(), Failure>> {
    let folder = folder.into();
    unblock(move || {
        let is_used = transfer::has_parts_dir(&folder);
        transfer::prepare(&folder)?;
        if !is_used {
            transfer::remove_parts_dir(&folder);
        }
        Ok(())
    })
}

impl Drop for Downloads {
    fn drop(&mut self) {
        self.worker.stop();
        self.shown.close();
    }
}
