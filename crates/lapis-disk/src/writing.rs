use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Gives a file new content, and makes its directory if there is none. The file
/// has the old content until the new one is complete on the disk.
pub fn replace(path: impl AsRef<Path>, content: &[u8]) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Nobody else may be writing to it, not even another process.
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_added_extension(format!("{}-{number}.tmp", process::id()));
    let written = write(&temporary, content).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write(path: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    file.write_all(content)?;
    file.sync_all()
}

/// Where to keep a file that is damaged: for `name.toml` that is
/// `name.broken-<time>.toml` beside it.
pub fn backup_path(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_millis());
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(format!(".broken-{time}"));
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name)
}

/// Moves a file to its [`backup_path`], so that a new one can be written
/// without losing it.
pub fn put_aside(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let backup = backup_path(&path);
    fs::rename(path, &backup)?;
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_replaced_or_stays_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("inner/file.txt");
        replace(&path, b"old").unwrap();
        // Whatever still has the old file sees all of it: nothing was written
        // into that one.
        let old = dir.path().join("old");
        fs::hard_link(&path, &old).unwrap();
        replace(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&old).unwrap(), b"old");

        // Something that cannot be replaced by a file.
        let taken = dir.path().join("inner/taken");
        fs::create_dir(&taken).unwrap();
        assert!(replace(&taken, b"new").is_err());
        // No half of it is left behind.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);

        let backup = put_aside(&path).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"new");
        assert!(!path.exists());
    }
}
