//! Finds the download folder of the official client. The client does not store
//! the setting in a file that others can read, but its databases reveal it: one
//! has absolute paths of music files, the other has the paths of the downloads
//! relative to the folder.
//!
//! The databases belong to the client. They are only read, and skipped while they
//! are in use.

use std::{
    collections::BTreeMap,
    env,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

use blocking::unblock;
use lapis_store::rusqlite::{Connection, OpenFlags, Result};

use crate::paths;

/// Relative to the local application data directory.
const RECORDS: &str = r"NetEase\CloudMusic\Library";
/// How long to wait while the client writes to a database.
const WAIT: Duration = Duration::from_millis(200);
/// Number of downloads that are checked to identify the folder.
const SAMPLE: usize = 64;

/// The download folder of the official client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialFolder {
    pub path: PathBuf,
    /// Number of the client's downloads that are in the folder.
    pub songs: usize,
}

/// Returns `None` if the client was never installed or has no downloads, if its
/// databases are in use, or if the disk of the folder is not connected.
pub fn official_folder() -> impl Future<Output = Option<OfficialFolder>> {
    unblock(|| {
        let data = env::var_os("LOCALAPPDATA")?;
        find(&Path::new(&data).join(RECORDS), WAIT)
    })
}

fn find(records: &Path, wait: Duration) -> Option<OfficialFolder> {
    let dirs = open(&records.join("library.dat"), wait)
        .and_then(|file| texts(&file, "SELECT DISTINCT parentdir FROM track").ok())?;
    let file = open(&records.join("webdb.dat"), wait)?;
    let downloads = [
        // Covered by an index. The rows themselves are large.
        "SELECT newRelativePath FROM offlineTrack ORDER BY newRelativePath",
        // Used by versions before 3.
        "SELECT relative_path FROM web_offline_track",
    ];
    let downloads = downloads
        .iter()
        .filter_map(|query| texts(&file, query).ok())
        .find(|paths| !paths.is_empty())?;
    drop(file);

    let mut folders = BTreeMap::new();
    for dir in &dirs {
        let around = Path::new(dir).ancestors();
        // The root of a disk is never used as the download folder.
        for folder in around.filter(|dir| dir.is_absolute() && dir.parent().is_some()) {
            folders.entry(paths::key(folder)).or_insert(folder);
        }
    }
    let step = downloads.len().div_ceil(SAMPLE);
    let has = |folder: &Path, step: usize| {
        let some = downloads.iter().step_by(step);
        some.filter(|path| folder.join(path).is_file()).count()
    };
    let counted = folders.values().map(|folder| (has(folder, step), folder));
    let (count, folder) = counted.max_by_key(|(count, _)| *count)?;
    (count > 0).then(|| OfficialFolder {
        path: as_written(folder),
        songs: has(folder, 1),
    })
}

/// Returns `None` if the file cannot be read without changing anything.
fn open(path: &Path, wait: Duration) -> Option<Connection> {
    /// Offset of the header byte that tells whether the database uses a
    /// write-ahead log. Even reading such a database creates files.
    const LOGGED: usize = 18;
    let mut head = [0; 20];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    if head[LOGGED] != 1 {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let file = Connection::open_with_flags(path, flags).ok()?;
    file.busy_timeout(wait).ok()?;
    Some(file)
}

/// Returns the non-empty values of the first column.
fn texts(file: &Connection, query: &str) -> Result<Vec<String>> {
    let mut statement = file.prepare(query)?;
    let rows = statement.query_map([], |row| row.get::<_, Option<String>>(0))?;
    let texts = rows.collect::<Result<Vec<_>>>()?.into_iter().flatten();
    Ok(texts.filter(|text| !text.is_empty()).collect())
}

/// Restores the actual case of a path. Some paths in the databases are lowercase.
fn as_written(folder: &Path) -> PathBuf {
    let real = fs::canonicalize(folder).ok();
    let real = real.and_then(|real| Some(PathBuf::from(real.to_str()?.strip_prefix(r"\\?\")?)));
    // A link resolves to a different path.
    real.filter(|real| paths::key(real) == paths::key(folder))
        .unwrap_or_else(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_is_where_most_of_the_downloads_are() {
        let dir = tempfile::tempdir().unwrap();
        // The path may be in the short form (8.3) of Windows.
        let dir = fs::canonicalize(dir.path()).unwrap();
        let dir = Path::new(dir.to_str().unwrap().trim_start_matches(r"\\?\"));
        assert_eq!(find(dir, Duration::ZERO), None);
        let folder = dir.join("Music");
        fs::create_dir_all(folder.join("VipSongsDownload")).unwrap();
        for name in ["a.mp3", r"VipSongsDownload\b.ncm"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let open = |name| {
            let file = Connection::open(dir.join(name)).unwrap();
            file.pragma_update(None, "synchronous", "OFF").unwrap();
            file
        };
        let library = open("library.dat");
        let tables = format!(
            "BEGIN; CREATE TABLE track (parentdir TEXT);
            INSERT INTO track VALUES ('{}'), ('{}'); COMMIT",
            dir.join("elsewhere").display(),
            // Some paths are lowercase.
            folder.join("vipsongsdownload").display(),
        );
        library.execute_batch(&tables).unwrap();
        let client = open("webdb.dat");
        let tables = r"BEGIN; CREATE TABLE offlineTrack (newRelativePath TEXT);
            INSERT INTO offlineTrack
            VALUES ('a.mp3'), ('VipSongsDownload\b.ncm'), ('gone.mp3'), (''); COMMIT";
        client.execute_batch(tables).unwrap();
        let found = find(dir, Duration::ZERO).unwrap();
        assert_eq!((&found.path, found.songs), (&folder, 2));

        // The client is running and writing.
        client.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert_eq!(find(dir, Duration::ZERO), None);
        client.execute_batch("COMMIT").unwrap();
        // Reading a database with a write-ahead log would create files.
        client.execute_batch("PRAGMA journal_mode = WAL").unwrap();
        assert_eq!(find(dir, Duration::ZERO), None);
    }
}
