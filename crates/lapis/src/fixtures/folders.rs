//! Folders to choose without the dialog of the system: those that
//! `LAPIS_DEV_FOLDERS` names, with semicolons between them.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

/// The next of them; the first again after the last.
pub fn next_folder() -> Option<PathBuf> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let folders = std::env::var("LAPIS_DEV_FOLDERS").ok()?;
    let folders: Vec<_> = folders.split(';').collect();
    let at = NEXT.fetch_add(1, Ordering::Relaxed);
    Some(folders[at % folders.len()].into())
}
