use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// Replaces the content of a file atomically and creates its directory if
/// necessary. The file keeps its old content until the new one is completely on
/// disk.
pub fn replace(path: impl AsRef<Path>, content: &[u8]) -> io::Result<()> {
    let path = path.as_ref();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // The temporary name must be unique, even across processes.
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

/// Returns the backup path for a damaged file. For `name.toml`, that is
/// `name.broken-<time>.toml` in the same directory.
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

/// Moves a file to its [`backup_path`], so that a new one can be written without
/// losing it.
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
        // A link to the old file still has the old content, so nothing was
        // written into that file.
        let old = dir.path().join("old");
        fs::hard_link(&path, &old).unwrap();
        replace(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(fs::read(&old).unwrap(), b"old");

        // A directory cannot be replaced by a file.
        let taken = dir.path().join("inner/taken");
        fs::create_dir(&taken).unwrap();
        assert!(replace(&taken, b"new").is_err());
        // The temporary file was removed.
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);

        let backup = put_aside(&path).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), b"new");
        assert!(!path.exists());
    }
}
