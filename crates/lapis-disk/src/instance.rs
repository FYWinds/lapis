use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
};

const FILE: &str = "lapis.lock";

/// Locks a directory for this process. The system releases the lock when the
/// process ends, even after a crash.
#[derive(Debug)]
#[must_use = "the lock is released when this is dropped"]
pub struct InstanceLock {
    _file: File,
}

#[derive(Debug)]
pub enum Locked {
    Ours(InstanceLock),
    /// Another process holds the lock, most likely another instance of lapis.
    Running,
}

/// Locks a directory for this process and creates it if necessary. Call this
/// before accessing anything in it. After an error, it is unknown whether another
/// process uses the directory.
pub fn lock(dir: impl AsRef<Path>) -> io::Result<Locked> {
    let dir = dir.as_ref();
    fs::create_dir_all(dir)?;
    // The existence of the file means nothing, because it remains after a crash.
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join(FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Locked::Ours(InstanceLock { _file: file })),
        Err(TryLockError::WouldBlock) => Ok(Locked::Running),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_is_taken_until_it_is_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("not there yet");
        let first = lock(&dir).unwrap();
        assert!(matches!(first, Locked::Ours(_)));
        assert!(matches!(lock(&dir).unwrap(), Locked::Running));
        drop(first);
        assert!(matches!(lock(&dir).unwrap(), Locked::Ours(_)));
    }
}
