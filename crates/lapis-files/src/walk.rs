//! Scanning directories and watching them for changes.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    thread,
    time::Duration,
};

use notify::{EventKind, RecommendedWatcher, event::ModifyKind};
use serde::{Deserialize, Serialize};

use crate::paths;

/// Number of files read in parallel. More does not make any disk faster.
const READERS: usize = 4;

/// How long a file must stay unchanged before it is read, so that whoever writes
/// it can finish.
pub(crate) const SETTLE: Duration = Duration::from_secs(3);
/// Files that keep changing are read after this many times [`SETTLE`].
pub(crate) const PATIENCE: u32 = 5;
/// How often to check whether folders appeared or disappeared.
pub(crate) const LOOK: Duration = Duration::from_secs(15);

/// A file whose stamp is the same as before is treated as unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Stamp {
    pub size: u64,
    pub modified: i64,
}

impl Stamp {
    pub fn of(meta: &fs::Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().map_or(0, paths::millis),
        }
    }
}

/// Walks a directory and all subdirectories for which `enters` returns true, and
/// calls `file` for every file. `unread` is called for directories that cannot
/// be read.
///
/// Links to directories are not followed, because they can form cycles.
pub(crate) fn walk(
    from: PathBuf,
    mut enters: impl FnMut(&Path) -> bool,
    mut unread: impl FnMut(&Path),
    mut file: impl FnMut(PathBuf, &fs::Metadata),
) {
    let mut dirs = vec![from];
    while let Some(dir) = dirs.pop() {
        if !enters(&dir) {
            continue;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                log::warn!("a directory cannot be read: {error}");
                unread(&dir);
                continue;
            }
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if let Ok(meta) = entry.metadata() {
                file(entry.path(), &meta);
            }
        }
    }
}

/// Processes all items on several threads, until `stop` is set.
pub(crate) fn each<T: Sync>(all: &[T], stop: &AtomicBool, work: impl Fn(&T) + Sync) {
    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..READERS.min(all.len()) {
            scope.spawn(|| {
                while !stop.load(Ordering::Relaxed)
                    && let Some(one) = all.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    work(one);
                }
            });
        }
    });
}

pub(crate) enum Change {
    /// True if the path was created or renamed: it may then be a whole tree.
    At(PathBuf, bool),
    /// Changes were missed.
    Missed,
}

/// Creates a watcher that calls `tell` for changes in the watched directories.
pub(crate) fn watcher(tell: impl Fn(Change) + Send + 'static) -> Option<RecommendedWatcher> {
    let heard = move |event: notify::Result<notify::Event>| {
        let event = match event {
            Ok(event) if !event.need_rescan() => event,
            _ => return tell(Change::Missed),
        };
        let whole = match event.kind {
            EventKind::Access(_) => return,
            EventKind::Modify(kind) => matches!(kind, ModifyKind::Name(_)),
            _ => true,
        };
        for path in event.paths {
            tell(Change::At(path, whole));
        }
    };
    notify::recommended_watcher(heard)
        .inspect_err(|error| log::warn!("folders are not watched: {error}"))
        .ok()
}
