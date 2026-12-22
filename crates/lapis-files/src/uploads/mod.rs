//! Putting the user's own files into the cloud drive.

mod hub;
#[cfg(test)]
mod tests;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, PoisonError},
};

use blocking::unblock;
use lapis_model::{Answer, Cloud, CloudFile, Error, ErrorKind, UserId};
use lapis_store::{Database, Opened, Schema};
use serde::{Deserialize, Serialize};

use self::hub::{Hub, ProgressMap};
use crate::{
    Failure, Progress,
    signal::{Shown, Watch},
    transfers::Pace,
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

/// What the drive takes.
const ENDINGS: [&str; 8] = ["mp3", "aac", "wma", "wav", "ogg", "m4a", "ape", "flac"];

pub struct UploadsConfig {
    /// Has to be opened with [`SCHEMA`].
    pub database: Database,
    pub cloud: Arc<dyn Cloud>,
    /// Who is signed in at `cloud`. What another account began waits for it.
    pub account: UserId,
    /// How many are sent at the same time, from 1 to 5. The service's work with
    /// a file that has arrived does not count.
    pub at_once: usize,
}

/// How the uploads are at a moment. Cheap to clone.
#[derive(Debug, Clone)]
pub struct UploadsState {
    /// The records of the last time are there. Until then everything is empty.
    pub loaded: bool,
    /// Whether they were lost, or are not kept.
    pub opened: Opened,
    /// In the order they are sent in.
    pub jobs: Arc<[Arc<UploadJob>]>,
    /// Since the start, the last one at the end.
    pub finished: Arc<[Arc<Uploaded>]>,
    /// Why nothing goes on although there is something waiting. It is over when
    /// the user goes on with anything; for the network and a full drive, see
    /// also [`Uploads::hold`] and [`Uploads::drive_changed`].
    pub stopped: Option<Failure<UploadFailureKind>>,
    /// By [`Uploads::hold`].
    pub held: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UploadId(pub u64);

/// An upload that is not done.
#[derive(Debug, Clone, PartialEq)]
pub struct UploadJob {
    pub id: UploadId,
    pub path: Arc<Path>,
    /// Bytes.
    pub size: u64,
    pub state: UploadState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UploadState {
    /// For others that come first, or for what holds up all of them.
    Waiting,
    Running,
    /// All of it has arrived and the service is busy with it. Only
    /// [`Uploads::cancel`] ends this.
    Processing,
    /// By the user, or because the program was closed.
    Paused,
    Failed(Failure<UploadFailureKind>),
}

/// A file that is in the drive now.
#[derive(Debug, Clone, PartialEq)]
pub struct Uploaded {
    pub id: UploadId,
    pub path: Arc<Path>,
    pub file: CloudFile,
    /// It was there before, so nothing was sent.
    pub already: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum UploadFailureKind {
    /// The connection is gone, or breaks again and again.
    Network,
    /// The service does not do what it should.
    Service,
    SignedOut,
    /// The service wants to see a human first, or a phone number.
    Verification,
    /// Not a kind of file that the drive takes.
    NotSupported,
    /// Larger than any file may be.
    TooLarge,
    /// The drive has no room for the next file.
    DriveFull,
    /// The service does not want this file.
    Refused,
    /// The file is gone.
    NoFile,
    /// It cannot be read.
    Disk,
}

impl UploadFailureKind {
    /// Whether the same can end well another time.
    pub fn can_retry(self) -> bool {
        !matches!(self, Self::NotSupported | Self::TooLarge | Self::Refused)
    }

    /// Whether every other upload would fail the same way.
    fn stops_all(self) -> bool {
        matches!(self, Self::SignedOut | Self::Verification | Self::DriveFull)
    }

    /// Whether to try again without being told to.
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
            ErrorKind::Limit => UploadFailureKind::DriveFull,
            ErrorKind::Storage => UploadFailureKind::Disk,
            _ => UploadFailureKind::Service,
        };
        Self::of(kind, error)
    }
}

/// What became of a list to upload.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UploadsAdded {
    pub jobs: Vec<UploadId>,
    /// How many are on their way already.
    pub already: usize,
}

/// Sends files into the cloud drive of an account, a few at a time.
///
/// All calls return at once, and what they ask for happens in the background,
/// whether or not anybody waits for the answer. [`Uploads::watch`] tells when
/// something came of it.
///
/// Files that are in the drive already, by their name and size, are not sent
/// again. An upload that was paused goes on where it was, but from the
/// beginning after a restart; until somebody goes on with it, it is paused then.
///
/// When another account signs in, this has to be opened again.
pub struct Uploads {
    shown: Arc<Shown<UploadsState>>,
    progress: ProgressMap,
    worker: Worker<Hub>,
}

impl Uploads {
    pub fn open(config: UploadsConfig) -> Self {
        Self::build(config, Pace::default())
    }

    fn build(config: UploadsConfig, pace: Pace) -> Self {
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
            move |executor| Hub::new(config, pace, shown, progress, executor)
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

    /// Tells about changes of the state from now on, though not about
    /// [`Uploads::progress`].
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    /// How far all of them have come at this moment.
    pub fn progress(&self) -> HashMap<UploadId, Progress> {
        let progress = self.progress.lock().unwrap_or_else(PoisonError::into_inner);
        progress.clone()
    }

    /// See [`UploadsConfig::at_once`]. What is on its way goes on.
    pub fn set_at_once(&self, at_once: usize) {
        self.worker.tell(move |hub| hub.set_at_once(at_once));
    }

    /// Nothing is sent while this is on, for as long as there is no network.
    /// Turning it off goes on, also if it was not on.
    pub fn hold(&self, held: bool) {
        self.worker.tell(move |hub| hub.hold(held));
    }

    /// Files were deleted from the drive, or put there by somebody else. If
    /// there was no room, there may be now.
    pub fn drive_changed(&self) {
        self.worker.tell(|hub| hub.drive_changed());
    }

    /// Puts files at the end of the queue, and of directories everything in
    /// them that the drive takes. A file that it does not take is there as a
    /// failure if it was named itself.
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

    /// Goes on with what is paused, and tries again what failed.
    pub fn resume(&self, jobs: Vec<UploadId>) {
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

    /// Sends this one now. If there is no room for one more, the last one that
    /// began waits again.
    pub fn upload_first(&self, job: UploadId) {
        self.worker.tell(move |hub| hub.first(job));
    }

    /// Takes them off the list. The files on this machine stay.
    pub fn cancel(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.cancel(Some(jobs)));
    }

    pub fn cancel_all(&self) {
        self.worker.tell(|hub| hub.cancel(None));
    }

    /// Takes back a cancellation. Works until the next start.
    pub fn restore_jobs(&self, jobs: Vec<UploadId>) {
        self.worker.tell(move |hub| hub.restore_jobs(jobs));
    }
}

impl Drop for Uploads {
    fn drop(&mut self) {
        self.worker.stop();
        self.shown.close();
    }
}
