use std::fs;

use crate::paths;

/// A file that has the same as before has not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Stamp {
    pub size: u64,
    pub modified: i64,
}

impl Stamp {
    pub fn of(file: &fs::Metadata) -> Self {
        Self {
            size: file.len(),
            modified: file.modified().map_or(0, paths::millis),
        }
    }
}
