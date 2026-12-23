//! Where the service's own client puts what it downloads. It does not say so in
//! a file that others could read, but its records give it away: one has whole
//! paths of music files, the other the paths of the downloads from that folder
//! on.
//!
//! The records are its own. They are only read, and left alone when they are in
//! use.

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

/// Below the directory for the data of programs.
const RECORDS: &str = r"NetEase\CloudMusic\Library";
/// How long to wait for somebody who writes to them.
const WAIT: Duration = Duration::from_millis(200);
/// So many downloads tell which folder it is.
const SAMPLE: usize = 64;

/// The folder that the service's own client downloads into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficialFolder {
    pub path: PathBuf,
    /// How many of its downloads are there.
    pub songs: usize,
}

/// `None` if that client was never here or downloaded nothing, if it uses its
/// records right now, or if the disk of the folder is not connected.
pub fn official_folder() -> impl Future<Output = Option<OfficialFolder>> {
    unblock(|| {
        let data = env::var_os("LOCALAPPDATA")?;
        find(&Path::new(&data).join(RECORDS))
    })
}

fn find(records: &Path) -> Option<OfficialFolder> {
    let dirs = open(&records.join("library.dat"))
        .and_then(|file| texts(&file, "SELECT DISTINCT parentdir FROM track").ok())?;
    let file = open(&records.join("webdb.dat"))?;
    let downloads = [
        // An index has all of this. The rows themselves are large.
        "SELECT newRelativePath FROM offlineTrack ORDER BY newRelativePath",
        // Of the versions before 3.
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
        // Nothing goes into the root of a disk.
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

/// `None` when nothing can be read without changing anything.
fn open(path: &Path) -> Option<Connection> {
    /// Where the header says that there is a log beside the file. Whoever reads
    /// one of those makes files, too.
    const LOGGED: usize = 18;
    let mut head = [0; 20];
    File::open(path).ok()?.read_exact(&mut head).ok()?;
    if head[LOGGED] != 1 {
        return None;
    }
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let file = Connection::open_with_flags(path, flags).ok()?;
    file.busy_timeout(WAIT).ok()?;
    Some(file)
}

/// The first column, without what is empty.
fn texts(file: &Connection, query: &str) -> Result<Vec<String>> {
    let mut statement = file.prepare(query)?;
    let rows = statement.query_map([], |row| row.get::<_, Option<String>>(0))?;
    let texts = rows.collect::<Result<Vec<_>>>()?.into_iter().flatten();
    Ok(texts.filter(|text| !text.is_empty()).collect())
}

/// The records have some paths in lower case.
fn as_written(folder: &Path) -> PathBuf {
    let real = fs::canonicalize(folder).ok();
    let real = real.and_then(|real| Some(PathBuf::from(real.to_str()?.strip_prefix(r"\\?\")?)));
    // It may lead to another place.
    real.filter(|real| paths::key(real) == paths::key(folder))
        .unwrap_or_else(|| folder.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn records(dir: &Path, folder: &Path, downloads: &[&str]) {
        let library = Connection::open(dir.join("library.dat")).unwrap();
        library
            .execute_batch("CREATE TABLE track (parentdir TEXT)")
            .unwrap();
        let elsewhere = dir.join("elsewhere").display().to_string();
        let inside = folder.join("VipSongsDownload").display().to_string();
        for parent in [elsewhere, inside.to_lowercase()] {
            library
                .execute("INSERT INTO track VALUES (?)", [parent])
                .unwrap();
        }
        let web = Connection::open(dir.join("webdb.dat")).unwrap();
        web.execute_batch("CREATE TABLE offlineTrack (newRelativePath TEXT)")
            .unwrap();
        for path in downloads {
            web.execute("INSERT INTO offlineTrack VALUES (?)", [path])
                .unwrap();
        }
    }

    #[test]
    fn the_folder_is_where_most_of_the_downloads_are() {
        let dir = tempfile::tempdir().unwrap();
        // It may be given in the short form that Windows has for long names.
        let dir = fs::canonicalize(dir.path()).unwrap();
        let dir = Path::new(dir.to_str().unwrap().trim_start_matches(r"\\?\"));
        assert_eq!(find(dir), None);
        let folder = dir.join("Music");
        fs::create_dir_all(folder.join("VipSongsDownload")).unwrap();
        for name in ["a.mp3", r"VipSongsDownload\b.ncm"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let downloads = ["a.mp3", r"VipSongsDownload\b.ncm", "gone.mp3", ""];
        records(dir, &folder, &downloads);
        let found = find(dir).unwrap();
        assert_eq!((&found.path, found.songs), (&folder, 2));

        // Its client is at work.
        let client = Connection::open(dir.join("webdb.dat")).unwrap();
        client.execute_batch("BEGIN EXCLUSIVE").unwrap();
        assert_eq!(find(dir), None);
        client.execute_batch("COMMIT").unwrap();
        assert!(find(dir).is_some());

        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(find(dir), None);
    }

    /// `cargo test -p lapis-files -- --ignored --nocapture the_client_of_this_machine`
    #[test]
    #[ignore = "only tells what is on this machine"]
    fn the_client_of_this_machine() {
        let begun = std::time::Instant::now();
        let found = futures_lite::future::block_on(official_folder());
        println!("{found:?} in {:?}", begun.elapsed());
    }
}
