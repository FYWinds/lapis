//! Uploads the user's own files to the cloud drive.

mod hub;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
};

use blocking::unblock;
use lapis_disk::Watch;
use lapis_model::{Answer, Cloud, CloudFile, Error, ErrorKind, UserId};
use lapis_store::{Database, Opened, Schema};
use serde::{Deserialize, Serialize};

use self::hub::{Hub, ProgressMap};
use crate::{
    Failure, Progress, TransferState,
    clock::{Clock, SystemClock},
    signal::Shown,
    transfers::Reason,
    worker::Worker,
};

/// The tables of [`Uploads`].
pub const SCHEMA: Schema = Schema {
    name: "uploads",
    steps: &[|file| {
        file.execute_batch(
            "CREATE TABLE upload_jobs (
                id INTEGER NOT NULL PRIMARY KEY,
                record TEXT NOT NULL
            );",
        )
    }],
};

/// File extensions that the drive supports.
const ENDINGS: [&str; 8] = ["mp3", "aac", "wma", "wav", "ogg", "m4a", "ape", "flac"];

pub struct UploadsConfig {
    /// Must be opened with [`SCHEMA`].
    pub database: Database,
    pub cloud: Arc<dyn Cloud>,
    /// The account that is signed in to `cloud`. Uploads of other accounts are kept
    /// until those are signed in again.
    pub account: UserId,
    /// Maximum number of files sent at the same time, at least one. Files that the
    /// service is already processing do not count.
    pub at_once: usize,
}

/// A snapshot of all uploads. Cheap to clone.
#[derive(Debug, Clone)]
pub struct UploadsState {
    /// Whether the saved records have been loaded. Until then the rest is empty.
    pub loaded: bool,
    /// Whether the saved records were lost or cannot be saved.
    pub opened: Opened,
    /// In the order in which they are sent.
    pub jobs: Arc<[Arc<UploadJob>]>,
    /// Files finished since the start, the latest at the end.
    pub finished: Arc<[Arc<Uploaded>]>,
    /// Why no upload starts although some are waiting. Cleared when the user
    /// resumes any upload. For network failures and a full drive, see also
    /// [`Uploads::hold`] and [`Uploads::drive_changed`].
    pub stopped: Option<Failure<UploadFailureKind>>,
    /// Set with [`Uploads::hold`].
    pub held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UploadId(pub u64);

/// An unfinished upload.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadJob {
    pub id: UploadId,
    pub path: Arc<Path>,
    /// In bytes.
    pub size: u64,
    pub state: UploadState,
}

pub type UploadState = TransferState<UploadFailureKind>;

/// A file that is now in the drive.
#[derive(Debug, Clone, PartialEq)]
pub struct Uploaded {
    pub id: UploadId,
    pub path: Arc<Path>,
    pub file: CloudFile,
    /// The file was already in the drive, so nothing was sent.
    pub already: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UploadFailureKind {
    /// There is no connection, or it breaks repeatedly.
    Network,
    /// The service did not respond as expected.
    Service,
    SignedOut,
    /// The service requires human verification or a phone number.
    Verification,
    /// The drive does not support this type of file.
    NotSupported,
    /// Exceeds the size limit for a single file.
    TooLarge,
    /// The drive has no space for the next file.
    DriveFull,
    /// The service rejected the file.
    Refused,
    /// The file does not exist.
    NoFile,
    /// The file cannot be read.
    Disk,
}

impl UploadFailureKind {
    /// Whether a retry can succeed.
    pub fn can_retry(self) -> bool {
        !matches!(self, Self::NotSupported | Self::TooLarge | Self::Refused)
    }
}

impl Reason for UploadFailureKind {
    const NETWORK: Self = Self::Network;

    fn can_retry(self) -> bool {
        self.can_retry()
    }

    fn stops_all(self) -> bool {
        matches!(self, Self::SignedOut | Self::Verification | Self::DriveFull)
    }

    fn keeps_waiting(self) -> bool {
        self.stops_all()
    }

    fn passes(self) -> bool {
        matches!(self, Self::Network | Self::Service)
    }
}

impl From<Error> for Failure<UploadFailureKind> {
    fn from(error: Error) -> Self {
        let kind = match error.kind {
            ErrorKind::Offline => UploadFailureKind::Network,
            ErrorKind::SignedOut => UploadFailureKind::SignedOut,
            ErrorKind::Verification | ErrorKind::PhoneNeeded => UploadFailureKind::Verification,
            ErrorKind::Refused | ErrorKind::Denied => UploadFailureKind::Refused,
            ErrorKind::Unsupported => UploadFailureKind::NotSupported,
            ErrorKind::TooLarge => UploadFailureKind::TooLarge,
            ErrorKind::Limit => UploadFailureKind::DriveFull,
            ErrorKind::Storage => UploadFailureKind::Disk,
            _ => UploadFailureKind::Service,
        };
        Self::of(kind, error)
    }
}

/// The result of adding files to the queue.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadsAdded {
    pub jobs: Vec<UploadId>,
    /// Number of files that are already queued.
    pub already: usize,
}

/// Uploads files to the cloud drive of an account, a few at a time.
///
/// All methods return immediately and their work happens in the background,
/// whether or not the answer is awaited. [`Uploads::watch`] reports when the state
/// changes.
///
/// Files that are already in the drive, judging by name and size, are not sent
/// again. A paused upload continues where it stopped. After a restart, unfinished
/// uploads are paused, and start from the beginning when they are resumed.
///
/// This must be reopened when another account signs in.
pub struct Uploads {
    shown: Arc<Shown<UploadsState>>,
    progress: ProgressMap,
    worker: Worker<Hub>,
}

impl Uploads {
    pub fn open(config: UploadsConfig) -> Self {
        Self::build(config, Arc::new(SystemClock))
    }

    fn build(config: UploadsConfig, clock: Arc<dyn Clock>) -> Self {
        let shown = Arc::new(Shown::new(UploadsState {
            loaded: false,
            opened: Opened::AsLeft,
            jobs: Arc::default(),
            finished: Arc::default(),
            stopped: None,
            held: false,
        }));
        let progress = ProgressMap::default();
        let worker = Worker::start("lapis uploads", {
            let (shown, progress) = (shown.clone(), progress.clone());
            move |executor| Hub::new(config, clock, shown, progress, executor)
        });
        Self {
            shown,
            progress,
            worker,
        }
    }

    pub fn state(&self) -> Arc<UploadsState> {
        self.shown.get()
    }

    /// Notifies about changes to the state from now on, but not to
    /// [`Uploads::progress`].
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    /// Returns the current progress of all uploads.
    pub fn progress(&self) -> HashMap<UploadId, Progress> {
        let progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.clone()
    }

    /// See [`UploadsConfig::at_once`]. Running uploads are not interrupted.
    pub fn set_at_once(&self, at_once: usize) {
        self.worker.tell(move |hub| hub.set_at_once(at_once));
    }

    /// Stops all uploads while `held` is true. Meant for times without a network
    /// connection. Passing false continues them and clears
    /// [`UploadsState::stopped`], even if they were not held.
    pub fn hold(&self, held: bool) {
        self.worker.tell(move |hub| hub.hold(held));
    }

    /// Call this after files were deleted from the drive or added to it elsewhere.
    /// Uploads that were stopped by a full drive continue if there is space now.
    pub fn drive_changed(&self) {
        self.worker.tell(|hub| hub.drive_changed());
    }

    /// Adds files to the end of the queue. For a directory, all supported files in
    /// it are added. An unsupported file is added as a failed upload if it was
    /// given directly.
    pub fn add(&self, paths: Vec<PathBuf>) -> Answer<UploadsAdded> {
        self.worker.ask_async(async move |hub| {
            let files = unblock(move || hub::find(paths)).await;
            Ok(hub.add(files))
        })
    }

    pub fn pause(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.pause(Some(jobs)));
    }

    pub fn pause_all(&self) {
        self.worker.tell(|hub| hub.pause(None));
    }

    /// Resumes paused uploads and retries failed ones.
    pub fn resume(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.resume(Some(jobs)));
    }

    /// Resumes all paused uploads.
    pub fn resume_all(&self) {
        self.worker.tell(|hub| hub.resume(None));
    }

    /// Retries all failed uploads for which a retry can succeed.
    pub fn retry_all(&self) {
        self.worker.tell(|hub| hub.retry_failed());
    }

    /// Starts this upload now. If the maximum number is already running, the one
    /// that is last in the queue goes back to waiting.
    pub fn upload_first(&self, job: UploadId) {
        self.worker.tell(move |hub| hub.first(job));
    }

    /// Removes uploads from the list. The local files are kept.
    pub fn cancel(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.cancel(jobs));
    }

    /// Undoes a cancellation. Works until the next start.
    pub fn restore_jobs(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.restore_jobs(&jobs));
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.worker.stop();
        self.shown.close();
    }
}
