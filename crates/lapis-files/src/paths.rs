//! Paths as Windows compares them, and moving files about.

use std::{
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use lapis_model::{Error, ErrorKind};
use windows_sys::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

/// Milliseconds since the epoch.
pub(crate) fn now() -> i64 {
    millis(SystemTime::now())
}

pub(crate) fn millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// The same for all ways to write the case of a path.
pub(crate) fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Whether a path is this one or somewhere below it. Both are keys.
pub(crate) fn is_within(key: &str, root: &str) -> bool {
    key.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\') || root.ends_with('\\'))
}

/// Complete, and without what makes no difference.
pub(crate) fn tidy(path: &Path) -> io::Result<PathBuf> {
    Ok(std::path::absolute(path)?.components().collect())
}

/// For functions of the system that would not take a long path otherwise.
fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let path = std::path::absolute(path)?;
    let text = path.as_os_str();
    let mut wide: Vec<u16> = text.encode_wide().collect();
    let given = path.to_string_lossy();
    if !given.starts_with(r"\\?\") && !given.starts_with(r"\\.\") {
        let (prefix, skipped) = match given.starts_with(r"\\") {
            true => (r"\\?\UNC\", 2),
            false => (r"\\?\", 0),
        };
        wide.splice(..skipped, prefix.encode_utf16());
    }
    wide.push(0);
    Ok(wide)
}

/// Moves a file within a disk. Fails with [`io::ErrorKind::AlreadyExists`] if
/// there is something at the other end, which `fs::rename` would replace.
pub(crate) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both end with a zero.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Bytes on the disk of a directory: what is free for this user, and all.
pub(crate) fn disk_space(dir: &Path) -> io::Result<(u64, u64)> {
    // It may not have been made yet.
    let dir = dir.ancestors().find(|dir| dir.is_dir());
    let dir = wide(dir.ok_or(io::ErrorKind::NotFound)?)?;
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path ends with a zero, and the numbers outlive the call.
    let known = unsafe {
        GetDiskFreeSpaceExW(
            dir.as_ptr(),
            &raw mut free,
            &raw mut total,
            std::ptr::null_mut(),
        )
    };
    if known == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((free, total))
}

pub(crate) fn storage(error: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Storage, error.to_string())
}

/// Puts files into the recycle bin and says which ones did not go, and why.
/// What is not there counts as gone.
pub(crate) fn recycle(paths: Vec<PathBuf>) -> Vec<(PathBuf, Error)> {
    let gone = |path: PathBuf| {
        if !path.exists() {
            return None;
        }
        let result = bin::put(&path);
        result.err().map(|error| (path, error))
    };
    paths.into_iter().filter_map(gone).collect()
}

/// Takes files out of the recycle bin again, the one that was put there last if
/// there are several.
pub(crate) fn unrecycle(paths: &[PathBuf]) -> Result<(), Error> {
    let wanted: Vec<_> = paths.iter().filter(|path| !path.exists()).collect();
    if wanted.is_empty() {
        return Ok(());
    }
    for dir in wanted.iter().filter_map(|path| path.parent()) {
        // It may have become empty and been removed.
        fs::create_dir_all(dir).map_err(storage)?;
    }
    bin::take(&wanted)
}

fn not_in_the_bin() -> Error {
    Error::new(ErrorKind::NotFound, "not in the recycle bin")
}

mod real_bin {
    use super::*;

    pub fn put(path: &Path) -> Result<(), Error> {
        trash::delete(path).map_err(storage)
    }

    pub fn take(paths: &[&PathBuf]) -> Result<(), Error> {
        let mut items = trash::os_limited::list().map_err(storage)?;
        items.sort_by_key(|item| std::cmp::Reverse(item.time_deleted));
        let mut found = Vec::new();
        for path in paths {
            let path = key(path);
            let at = items
                .iter()
                .position(|item| key(&item.original_path()) == path);
            found.push(items.remove(at.ok_or_else(not_in_the_bin)?));
        }
        trash::os_limited::restore_all(found).map_err(storage)
    }
}

#[cfg(not(test))]
use real_bin as bin;

/// Tests must not fill the recycle bin of whoever runs them.
#[cfg(test)]
mod bin {
    use std::{
        collections::HashMap,
        sync::{LazyLock, Mutex},
    };

    use super::*;

    static FILES: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Mutex::default);

    pub fn put(path: &Path) -> Result<(), Error> {
        let bytes = fs::read(path).map_err(storage)?;
        fs::remove_file(path).map_err(storage)?;
        FILES.lock().unwrap().insert(key(path), bytes);
        Ok(())
    }

    pub fn take(paths: &[&PathBuf]) -> Result<(), Error> {
        for path in paths {
            let bytes = FILES.lock().unwrap().remove(&key(path));
            fs::write(path, bytes.ok_or_else(not_in_the_bin)?).map_err(storage)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_not_within_one_whose_name_it_begins_with() {
        assert!(is_within(r"d:\a\b", r"d:\a") && is_within(r"d:\a", r"d:\a"));
        assert!(!is_within(r"d:\ab", r"d:\a"));
        assert!(is_within(r"d:\a", r"d:\"));
    }

    #[test]
    fn moving_does_not_replace() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let error = move_new(&a, &b).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&b).unwrap(), b"b");
        fs::remove_file(&b).unwrap();
        move_new(&a, &b).unwrap();
        assert!(!a.exists() && fs::read(&b).unwrap() == b"a");
    }

    /// `cargo test -p lapis-files -- --ignored bin`
    #[test]
    #[ignore = "uses the recycle bin of the system"]
    fn the_recycle_bin_gives_back_what_was_put_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lapis test.txt");
        fs::write(&path, "content").unwrap();
        real_bin::put(&path).unwrap();
        assert!(!path.exists());
        real_bin::take(&[&path]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"content");
        assert!(real_bin::take(&[&dir.path().join("other")]).is_err());
    }

    #[test]
    fn a_disk_has_room() {
        let dir = tempfile::tempdir().unwrap();
        let (free, total) = disk_space(&dir.path().join("not/there")).unwrap();
        assert!(free > 0 && free <= total);
    }
}
