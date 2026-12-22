use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
};

const FILE: &str = "lapis.lock";

/// Holds a directory for this process. The system lets go of it when the
/// process ends, however that happens.
#[derive(Debug)]
#[must_use = "the directory is free again when this is dropped"]
pub struct InstanceLock {
    _file: File,
}

#[derive(Debug)]
pub enum Locked {
    Ours(InstanceLock),
    /// Somebody else has it: most likely lapis is running already.
    Running,
}

/// Takes a directory, which need not exist, for this process alone. To be done
/// before anything in it is touched. An error means that nobody can tell.
pub fn lock(dir: impl AsRef<Path>) -> io::Result<Locked> {
    let dir = dir.as_ref();
    fs::create_dir_all(dir)?;
    // The file itself says nothing: it is still there after a crash.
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
    use std::{env, process::Command};

    use super::*;

    const DIR: &str = "LAPIS_TEST_LOCK";

    #[test]
    fn only_one_process_has_a_directory() {
        if let Some(dir) = env::var_os(DIR) {
            // This is the other process.
            assert!(matches!(lock(dir).unwrap(), Locked::Running));
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("not there yet");
        let first = lock(&dir).unwrap();
        assert!(matches!(first, Locked::Ours(_)));
        assert!(matches!(lock(&dir).unwrap(), Locked::Running));

        let name = "instance::tests::only_one_process_has_a_directory";
        let other = Command::new(env::current_exe().unwrap())
            .args([name, "--exact"])
            .env(DIR, &dir)
            .output()
            .unwrap();
        assert!(other.status.success(), "{other:?}");

        drop(first);
        assert!(matches!(lock(&dir).unwrap(), Locked::Ours(_)));
    }
}
