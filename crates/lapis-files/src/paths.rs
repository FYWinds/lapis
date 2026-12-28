//! Path comparison as Windows does it, and moving files.

use std::{
    collections::HashMap,
    fs, io,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use lapis_model::{Error, ErrorKind};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_NORMAL, GetDiskFreeSpaceExW, GetVolumePathNameW, MOVEFILE_WRITE_THROUGH,
    MoveFileExW, SetFileAttributesW,
};

/// Milliseconds since the Unix epoch.
pub(crate) fn now() -> i64 {
    millis(SystemTime::now())
}

pub(crate) fn millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_millis() as i64,
        Err(before) => -(before.duration().as_millis() as i64),
    }
}

/// Returns an id that was never used before, not even by another process that
/// works on the same records.
pub(crate) fn next_id(last: &mut u64) -> u64 {
    /// Number of random low bits. The bits above them hold the time.
    const RANDOM: u32 = 20;
    let time = now().max(0) as u64;
    let new = time << RANDOM | fastrand::u64(..1 << RANDOM);
    *last = new.max(*last + 1);
    *last
}

/// Returns a key that is the same for paths that differ only in case.
pub(crate) fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

/// Whether a path equals `root` or lies below it. Both are keys from [`key`].
pub(crate) fn is_within(key: &str, root: &str) -> bool {
    key.strip_prefix(root)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('\\') || root.ends_with('\\'))
}

/// Makes a path absolute and removes redundant parts.
pub(crate) fn tidy(path: &Path) -> io::Result<PathBuf> {
    Ok(std::path::absolute(path)?.components().collect())
}

/// Sets the attributes of a file, such as `FILE_ATTRIBUTE_HIDDEN`.
pub(crate) fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    let path = wide(path)?;
    // Zero would leave them as they are.
    let attributes = match attributes {
        0 => FILE_ATTRIBUTE_NORMAL,
        attributes => attributes,
    };
    // SAFETY: the path ends with a zero.
    if unsafe { SetFileAttributesW(path.as_ptr(), attributes) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Converts a path for system calls that reject long paths without a prefix.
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
/// the target exists, whereas `fs::rename` would replace it.
pub(crate) fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if !is_same_disk(from, to) {
        return Err(io::ErrorKind::CrossesDevices.into());
    }
    let (from, to) = (wide(from)?, wide(to)?);
    // SAFETY: both strings are null-terminated.
    let moved = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) };
    if moved == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Tests only have one disk. Directories with this name count as another one.
#[cfg(test)]
pub(crate) const OTHER_DISK: &str = "other disk";

/// Whether files can be moved between two paths without copying.
pub(crate) fn is_same_disk(one: &Path, other: &Path) -> bool {
    #[cfg(test)]
    {
        let is_other = |path: &Path| path.iter().any(|name| name == OTHER_DISK);
        if is_other(one) != is_other(other) {
            return false;
        }
    }
    let disk = |path: &Path| disk_of(path).map(|disk| disk.to_lowercase()).ok();
    disk(one) == disk(other)
}

/// Returns the mount point of the volume of a path, which can be a directory on
/// another volume.
fn disk_of(path: &Path) -> io::Result<String> {
    let path = wide(path)?;
    let mut root = vec![0; path.len().max(260)];
    // SAFETY: the path is null-terminated, and the length matches the buffer.
    let found = unsafe { GetVolumePathNameW(path.as_ptr(), root.as_mut_ptr(), root.len() as u32) };
    if found == 0 {
        return Err(io::Error::last_os_error());
    }
    let end = root.iter().position(|unit| *unit == 0);
    Ok(String::from_utf16_lossy(&root[..end.unwrap_or(root.len())]))
}

/// Returns the bytes available to this user and the total size of the disk that
/// contains a directory.
pub(crate) fn disk_space(dir: &Path) -> io::Result<(u64, u64)> {
    // The directory may not have been created yet.
    let dir = dir.ancestors().find(|dir| dir.is_dir());
    let dir = wide(dir.ok_or(io::ErrorKind::NotFound)?)?;
    let (mut free, mut total) = (0, 0);
    // SAFETY: the path is null-terminated, and the numbers outlive the call.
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

/// Moves files to the recycle bin and returns the ones that failed. Files that do
/// not exist count as recycled.
pub(crate) fn recycle<K>(files: Vec<(K, PathBuf)>) -> Vec<(K, Error)> {
    let gone = |(key, path): (K, PathBuf)| {
        let result = path.exists().then(|| bin::put(&path));
        result?.err().map(|error| (key, error))
    };
    files.into_iter().filter_map(gone).collect()
}

/// Restores files from the recycle bin and returns the ones that failed. If there
/// are several with the same path, the one deleted last is restored.
pub(crate) fn unrecycle<K>(files: Vec<(K, PathBuf)>) -> Vec<(K, Error)> {
    let gone = files.into_iter().filter(|(_, path)| !path.exists());
    let gone: Vec<_> = gone.collect();
    if gone.is_empty() {
        return Vec::new();
    }
    bin::take(gone)
}

/// Creates the directory of a file to restore. It may have been empty and removed
/// since.
fn make_way(path: &Path) -> Result<(), Error> {
    let dir = path.parent().map_or(Ok(()), fs::create_dir_all);
    dir.map_err(storage)
}

fn not_in_the_bin() -> Error {
    Error::new(ErrorKind::NotFound, "not in the recycle bin")
}

mod real_bin {
    use super::*;

    pub fn put(path: &Path) -> Result<(), Error> {
        trash::delete(path).map_err(storage)
    }

    pub fn take<K>(files: Vec<(K, PathBuf)>) -> Vec<(K, Error)> {
        let mut items = match trash::os_limited::list() {
            Ok(items) => items,
            Err(error) => {
                let error = storage(error);
                let failed = files.into_iter().map(|(key, _)| (key, error.clone()));
                return failed.collect();
            }
        };
        items.sort_by_key(|item| item.time_deleted);
        let mut last: HashMap<_, _> = items
            .into_iter()
            .map(|item| (key(&item.original_path()), item))
            .collect();
        let take = |(of, path): (K, PathBuf)| {
            let item = last.remove(&key(&path)).ok_or_else(not_in_the_bin);
            // Restored one at a time, because a failure aborts the whole call.
            let taken = item.and_then(|item| {
                make_way(&path)?;
                trash::os_limited::restore_all([item]).map_err(storage)
            });
            taken.err().map(|error| (of, error))
        };
        files.into_iter().filter_map(take).collect()
    }
}

#[cfg(not(test))]
use real_bin as bin;

/// Keeps tests out of the real recycle bin.
#[cfg(test)]
mod bin {
    use std::sync::{LazyLock, Mutex};

    use super::*;

    static FILES: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Mutex::default);

    pub fn put(path: &Path) -> Result<(), Error> {
        let bytes = fs::read(path).map_err(storage)?;
        fs::remove_file(path).map_err(storage)?;
        FILES.lock().unwrap().insert(key(path), bytes);
        Ok(())
    }

    pub fn take<K>(files: Vec<(K, PathBuf)>) -> Vec<(K, Error)> {
        let take = |(of, path): (K, PathBuf)| {
            let bytes = FILES.lock().unwrap().remove(&key(&path));
            let taken = bytes.ok_or_else(not_in_the_bin).and_then(|bytes| {
                make_way(&path)?;
                fs::write(&path, bytes).map_err(storage)
            });
            taken.err().map(|error| (of, error))
        };
        files.into_iter().filter_map(take).collect()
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
    }

    /// `cargo test -p lapis-files -- --ignored bin`
    #[test]
    #[ignore = "uses the recycle bin of the system"]
    fn the_recycle_bin_gives_back_what_was_put_there() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lapis test.txt");
        fs::write(&path, "content").unwrap();
        // The file is open, as during playback.
        let mut playing = fs::File::open(&path).unwrap();
        real_bin::put(&path).unwrap();
        assert!(!path.exists());
        let mut text = String::new();
        std::io::Read::read_to_string(&mut playing, &mut text).unwrap();
        assert_eq!(text, "content");
        drop(playing);
        let other = dir.path().join("other");
        let failed = real_bin::take(vec![("other", other), ("it", path.clone())]);
        assert_eq!(fs::read(&path).unwrap(), b"content");
        assert_eq!((failed.len(), failed[0].0), (1, "other"));
    }

    #[test]
    fn ids_only_grow() {
        // The clock may have been set back.
        let mut last = u64::MAX >> 1;
        assert_eq!(next_id(&mut last), (u64::MAX >> 1) + 1);
    }
}
