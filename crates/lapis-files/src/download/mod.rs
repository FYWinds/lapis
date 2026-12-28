//! Downloading songs and episodes into a folder.

mod found;
mod hub;
mod job;
mod mover;
mod naming;
mod retag;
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
pub use retag::Untagged;

use self::{
    hub::{Hub, ProgressMap, Shelf},
    mover::SharedTally,
};
use crate::{
    ExtraTags, Failure, Meter, Progress,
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

/// Loads the picture at exactly this URL.
pub type Pictures = Arc<dyn Fn(Arc<str>) -> Answer<Bytes> + Send + Sync>;

pub struct DownloadsConfig {
    /// Must be opened with [`SCHEMA`].
    pub database: Database,
    pub sound: Arc<dyn Sound>,
    /// Provides the lyrics saved next to a song.
    pub catalog: Arc<dyn Catalog>,
    /// Provides the user's own files.
    pub cloud: Arc<dyn Cloud>,
    pub pictures: Pictures,
    /// Knows the loudness of the files.
    pub meter: Arc<Meter>,
    pub settings: DownloadSettings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadSettings {
    /// The download folder. A subdirectory holds the unfinished files.
    pub folder: PathBuf,
    /// Maximum number of simultaneous downloads, at least one.
    pub at_once: usize,
    pub file_name: FileName,
    pub subfolders: Subfolders,
    /// Whether to save the lyrics in a file next to the song.
    pub lyrics: bool,
    /// Whether to write tags that the official client does not write.
    pub extra_tags: bool,
    /// Physical pixels per logical pixel of the system, without the interface
    /// scale of the app. Determines the size of covers.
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
            extra_tags: true,
            display_scale: 1.0,
        }
    }
}

/// A snapshot of all downloads. Cheap to clone.
#[derive(Debug, Clone)]
pub struct DownloadsState {
    /// Whether the saved records have been loaded. Until then the rest is empty.
    pub loaded: bool,
    /// Whether the saved records were lost or cannot be saved.
    pub opened: Opened,
    /// In the order in which they are downloaded.
    pub jobs: Arc<[Arc<Job>]>,
    shelf: Shelf,
    /// The files being moved to another folder. Remains after the move is done,
    /// until [`Downloads::cancel_move`] or the next start.
    pub moving: Option<Moving>,
    /// Why no download starts although some are waiting. Cleared when the user
    /// resumes any download or chooses another folder. A network failure is also
    /// cleared automatically after a while.
    pub stopped: Option<Failure>,
    /// Set with [`Downloads::hold`].
    pub held: bool,
    pub folder: PathBuf,
    /// Music in the folder that is not listed as a download, because the file
    /// does not identify its song or there is a better file of the same song.
    /// `None` before the first scan.
    pub others: Option<Arc<[Arc<Path>]>>,
}

impl DownloadsState {
    /// The finished downloads, the latest at the end.
    pub fn files(&self) -> &Arc<[Arc<Downloaded>]> {
        &self.shelf.files
    }

    /// Returns the file of a song or an episode if it exists, so that it can be
    /// played offline. Fast enough to call for every row of a long list.
    pub fn file_of(&self, track: Track) -> Option<&Arc<Downloaded>> {
        self.shelf.files.get(*self.shelf.places.get(&track)?)
    }

    /// Returns the files that are in a previously used folder. They can still be
    /// played from there.
    pub fn elsewhere(&self) -> Vec<DownloadId> {
        self.outside(&self.folder)
    }

    /// Returns the files that would be outside the download folder if it was
    /// changed to `folder`.
    pub fn outside(&self, folder: &Path) -> Vec<DownloadId> {
        let files = self.files().iter();
        let outside = files.filter(|file| !file.missing && !file.is_in(folder));
        outside.map(|file| file.id).collect()
    }

    /// Returns the paths of the files from [`Self::elsewhere`].
    pub fn paths_elsewhere(&self) -> Vec<Arc<Path>> {
        let files = self.files().iter();
        let elsewhere = files.filter(|file| !file.missing && !file.is_in(&self.folder));
        elsewhere.map(|file| file.path.clone()).collect()
    }
}

/// The result of adding items to the queue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Added {
    /// New downloads, and existing ones that were resumed.
    pub jobs: Vec<JobId>,
    /// Number of items that are already downloaded.
    pub already: usize,
    /// Number of items that are already queued.
    pub coming: usize,
}

/// A song with an existing file that should be replaced with a better one.
#[derive(Debug, Clone)]
pub struct Upgrade {
    pub item: Item,
    /// The quality of the existing file.
    pub from: Quality,
}

/// Reads at an offset, like [`AudioFile::read_at`](crate::AudioFile::read_at).
pub type ReadAt = Box<dyn Fn(u64, &mut [u8]) -> io::Result<usize> + Send + Sync>;

/// Audio of a song that is already loaded. It is used instead of downloading the
/// song again if it is the same file that the service offers.
pub struct Loaded {
    pub size: u64,
    pub md5: Arc<str>,
    pub read: ReadAt,
}

/// Disk space, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// Used by downloaded files that still exist.
    pub used: u64,
    /// Free on the disk of the folder.
    pub free: u64,
    pub total: u64,
}

/// Downloads files, a few at a time, and saves them in a folder with the same
/// metadata that the official client writes.
///
/// Files that the official client saved in the folder are listed as downloads as
/// well. The folder is watched for them. They are only changed by
/// [`Downloads::add_tags`].
///
/// All methods return immediately and their work happens in the background,
/// whether or not the answer is awaited. [`Downloads::watch`] reports when the
/// state changes.
///
/// After a restart, unfinished downloads are paused and continue where they
/// stopped. The URL of a song is only requested when its download starts,
/// because the request may count toward a quota.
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

    /// Notifies about changes to the state from now on, but not to
    /// [`Downloads::progress`].
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    /// Returns the current progress of all downloads.
    pub fn progress(&self) -> HashMap<JobId, Progress> {
        let progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.clone()
    }

    /// If the folder changes, unfinished downloads continue in the new one and
    /// keep the data received so far. Finished files stay where they are; see
    /// [`Downloads::move_files`].
    pub fn set_settings(&self, settings: DownloadSettings) {
        self.worker.tell(move |hub| hub.set_settings(settings));
    }

    /// Stops all downloads while `held` is true. Meant for times without a
    /// network connection or a signed-in user. Passing false continues them and
    /// clears [`DownloadsState::stopped`], even if they were not held.
    pub fn hold(&self, held: bool) {
        self.worker.tell(move |hub| hub.hold(held));
    }

    // Unfinished downloads.

    /// Adds items to the end of the queue. Items that are already downloaded or
    /// queued are skipped. Paused and failed ones are resumed in their place.
    pub fn add(&self, items: Vec<Item>, quality: Quality) -> Answer<Added> {
        self.worker.ask(move |hub| hub.add(items, quality))
    }

    pub fn pause(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.pause(Some(jobs)));
    }

    pub fn pause_all(&self) {
        self.worker.tell(|hub| hub.pause(None));
    }

    /// Resumes paused downloads and retries failed ones.
    pub fn resume(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.resume(Some(jobs)));
    }

    /// Resumes all paused downloads.
    pub fn resume_all(&self) {
        self.worker.tell(|hub| hub.resume(None));
    }

    /// Retries all failed downloads for which a retry can succeed.
    pub fn retry_all(&self) {
        self.worker.tell(|hub| hub.retry_failed());
    }

    /// Starts this download now. If the maximum number is already running, the
    /// one that is last in the queue goes back to waiting.
    pub fn load_first(&self, job: JobId) {
        self.worker.tell(move |hub| hub.first(job));
    }

    /// Removes downloads from the list. Their partial data is deleted after a
    /// short delay, or when this is dropped.
    pub fn cancel(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.cancel(jobs));
    }

    /// Undoes a cancellation. The downloads continue where they stopped, unless
    /// their partial data has been deleted. Works until the next start.
    pub fn restore_jobs(&self, jobs: Vec<JobId>) {
        self.worker.tell(move |hub| hub.restore_jobs(&jobs));
    }

    // Finished files.

    /// Downloads files again, in another quality if one is given. The old file is
    /// moved to the recycle bin once the new one is complete.
    pub fn redo(&self, files: Vec<DownloadId>, quality: Option<Quality>) -> Answer<Vec<JobId>> {
        self.worker.ask(move |hub| hub.redo(&files, quality))
    }

    /// Downloads better files of songs, if there are any, into the download
    /// folder. Old files in that folder are moved to the recycle bin once the new
    /// ones are complete. Old files in other places are kept.
    pub fn upgrade(&self, songs: Vec<Upgrade>, quality: Quality) -> Answer<Vec<JobId>> {
        self.worker.ask(move |hub| hub.upgrade(songs, quality))
    }

    /// Like [`Downloads::upgrade`], but for one song in the background: it does
    /// not appear on the list, and a failure is only logged.
    pub fn upgrade_quietly(&self, song: Upgrade, quality: Quality, loaded: Option<Loaded>) {
        self.worker
            .tell(move |hub| hub.upgrade_quietly(song, quality, loaded));
    }

    /// Removes files from the list. With `recycle`, they are moved to the recycle
    /// bin together with the lyrics that were saved with them. Returns the files
    /// that could not be recycled, which stay on the list.
    pub fn remove(
        &self,
        files: Vec<DownloadId>,
        recycle: bool,
    ) -> Answer<Vec<(DownloadId, Error)>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.remove(&files, recycle).await))
    }

    /// Undoes [`Downloads::remove`] and restores the files from the recycle bin.
    /// Returns the ones that could not be restored, which are then marked as
    /// missing. Works until the next start.
    pub fn restore(&self, files: Vec<DownloadId>) -> Answer<Vec<(DownloadId, Error)>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.restore(files).await))
    }

    /// Moves files into the folder from the settings, together with their lyrics
    /// and subdirectories. Names that are taken get a number. The files can be
    /// played the whole time: current playback continues, and files moved to
    /// another disk are copied before the originals are deleted.
    ///
    /// A file that cannot be moved stays where it was, and moving it can be
    /// retried. To undo the move, set the old folder and move the files again. A
    /// move that was interrupted by a restart is paused.
    pub fn move_files(&self, files: Vec<DownloadId>) {
        self.worker.tell(move |hub| hub.move_files(files));
    }

    /// Returns the current progress of the move, in bytes.
    pub fn move_progress(&self) -> Progress {
        mover::lock(&self.tally).progress()
    }

    pub fn pause_move(&self) {
        self.worker.tell(|hub| hub.pause_move());
    }

    /// Resumes a move that was paused or stopped by a failure.
    pub fn resume_move(&self) {
        self.worker.tell(|hub| hub.go_on_moving());
    }

    /// Cancels the move. Files that were already moved stay in the new folder, the
    /// others stay where they are. Also dismisses a finished move.
    pub fn cancel_move(&self) {
        self.worker.tell(|hub| hub.cancel_move());
    }

    /// Reads which additional tags the files do not have. Files that have all of
    /// them are left out, and those that cannot be read come with the reason.
    pub fn untagged(
        &self,
        files: Vec<DownloadId>,
    ) -> Answer<Vec<(DownloadId, Result<Untagged, Failure>)>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.untagged(files).await))
    }

    /// Adds the tags that a file does not have. Its audio and its other tags stay
    /// the same, it keeps its place on the list, and it can be played the whole
    /// time. Returns whether the file was changed. After a failure, the file is as
    /// it was.
    pub fn add_tags(&self, file: DownloadId, tags: ExtraTags) -> Answer<Result<bool, Failure>> {
        self.worker
            .ask_async(async move |hub| Ok(hub.add_tags(file, tags).await))
    }

    /// Checks which files still exist. This also happens at the start.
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

/// Returns the path of the file of a song relative to the download folder, as a
/// preview of the naming settings.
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

/// Checks whether songs can be downloaded into a folder that the user is about to
/// choose. Creates the folder if it does not exist.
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
