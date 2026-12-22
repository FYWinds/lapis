//! Looking for files and reading what they say, on threads of its own.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

use super::{
    core::{Content, Inbox, Message},
    song::{CuePart, FolderId},
};
use crate::{
    cue::CueSheet,
    paths,
    tags::{self, FileInfo, Problem, Tags},
};

/// Kinds of files that are music, whether or not they play.
const EXTENSIONS: [&str; 13] = [
    "mp3", "flac", "m4a", "aac", "wav", "ogg", "opus", "ape", "wma", "amr", "mid", "midi", "ncm",
];
const SHEET: &str = "cue";

/// Files are read this many at a time: more helps no disk.
const READERS: usize = 4;

/// Something to look through.
pub(super) struct Job {
    pub folder: FolderId,
    pub root: Arc<Path>,
    pub what: What,
    /// Size and time of the files that were read before, by their keys.
    pub known: HashMap<String, Stamp>,
    /// Keys of places that belong to somebody else.
    pub skip: Arc<[String]>,
    pub stop: Arc<AtomicBool>,
    pub to: Inbox,
}

pub(super) enum What {
    All,
    /// Only these. With a true, everything in it if it is a directory.
    Paths(Vec<(PathBuf, bool)>),
}

/// A file that has the same as before has not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Stamp {
    pub size: u64,
    pub modified: i64,
}

/// A new or changed file.
pub(super) struct Found {
    pub path: PathBuf,
    pub stamp: Stamp,
    /// More than one for a sheet: itself and the songs in it. `None` if the
    /// file could not be opened.
    pub contents: Option<Vec<Content>>,
}

/// What there is.
#[derive(Default)]
pub(super) struct Listing {
    /// The folder itself is there. Otherwise nothing is known about its files.
    pub here: bool,
    /// Places that were looked at. A file below one of these is there if it is
    /// in `seen`, and only then.
    pub covered: Vec<String>,
    pub seen: HashSet<String>,
    /// Directories that could not be read.
    pub unread: Vec<String>,
    /// It was not stopped.
    pub complete: bool,
}

pub(super) fn start(job: Job) {
    let to = job.to.clone();
    let folder = job.folder;
    let run = move || {
        let listing = run(&job);
        let _ = job.to.send(Message::Scanned(job.folder, listing));
    };
    let started = thread::Builder::new().name("lapis scan".into()).spawn(run);
    if let Err(error) = started {
        log::error!("no scan: {error}");
        let _ = to.send(Message::Scanned(folder, Listing::default()));
    }
}

fn run(job: &Job) -> Listing {
    let mut listing = Listing::default();
    if !job.root.is_dir() {
        return listing;
    }
    listing.here = true;
    let mut files = Vec::new();
    match &job.what {
        What::All => {
            listing.covered.push(paths::key(&job.root));
            walk(job, job.root.to_path_buf(), &mut listing, &mut files);
        }
        What::Paths(paths) => {
            for (path, whole) in paths {
                let key = paths::key(path);
                match fs::metadata(path) {
                    Ok(meta) if meta.is_dir() => {
                        if *whole {
                            listing.covered.push(key);
                            walk(job, path.clone(), &mut listing, &mut files);
                        }
                    }
                    Ok(meta) => {
                        listing.covered.push(key);
                        take(path.clone(), &meta, &mut listing, &mut files);
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {
                        listing.covered.push(key);
                    }
                    // Whoever writes it is not done, or does not share it.
                    Err(_) => {}
                }
            }
        }
    }
    files.retain(|(path, stamp)| job.known.get(&paths::key(path)) != Some(stamp));
    let _ = job.to.send(Message::ToRead(files.len()));

    let next = AtomicUsize::new(0);
    thread::scope(|scope| {
        for _ in 0..READERS.min(files.len()) {
            scope.spawn(|| {
                while !job.stop.load(Ordering::Relaxed)
                    && let Some((path, stamp)) = files.get(next.fetch_add(1, Ordering::Relaxed))
                {
                    let found = Found {
                        path: path.clone(),
                        stamp: *stamp,
                        contents: read(path),
                    };
                    if job.to.send(Message::Found(job.folder, found)).is_err() {
                        break;
                    }
                }
            });
        }
    });
    listing.complete = !job.stop.load(Ordering::Relaxed);
    listing
}

fn walk(job: &Job, from: PathBuf, listing: &mut Listing, files: &mut Vec<(PathBuf, Stamp)>) {
    let mut dirs = vec![from];
    while let Some(dir) = dirs.pop() {
        if job.stop.load(Ordering::Relaxed) {
            return;
        }
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                log::warn!("a directory cannot be read: {error}");
                listing.unread.push(paths::key(&dir));
                continue;
            }
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                // Links to directories are not followed: they can lead in
                // circles.
                if !job.skip.contains(&paths::key(&path)) {
                    dirs.push(path);
                }
            } else if let Ok(meta) = entry.metadata() {
                take(path, &meta, listing, files);
            }
        }
    }
}

fn take(
    path: PathBuf,
    meta: &fs::Metadata,
    listing: &mut Listing,
    files: &mut Vec<(PathBuf, Stamp)>,
) {
    let extension = path.extension().and_then(|extension| extension.to_str());
    let wanted = extension.is_some_and(|extension| {
        let is = |other: &&str| extension.eq_ignore_ascii_case(other);
        is(&SHEET) || EXTENSIONS.iter().any(is)
    });
    // It is written down as text.
    if !wanted || !meta.is_file() || path.to_str().is_none() {
        return;
    }
    listing.seen.insert(paths::key(&path));
    let stamp = Stamp {
        size: meta.len(),
        modified: meta.modified().map_or(0, paths::millis),
    };
    files.push((path, stamp));
}

fn read(path: &Path) -> Option<Vec<Content>> {
    let is_sheet = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(SHEET));
    let contents = if is_sheet {
        read_sheet(path)
    } else {
        read_info(path).map(|info| vec![Content::Song { info, cue: None }])
    };
    contents
        .inspect_err(|error| log::warn!("a file cannot be read: {error}"))
        .ok()
}

/// The files are what they are, and the parsers of all these formats are not
/// ours. One file must not end the scan of all others.
pub(super) fn read_info(path: &Path) -> io::Result<FileInfo> {
    panic::catch_unwind(AssertUnwindSafe(|| tags::read(path))).unwrap_or_else(|_| {
        log::error!("reading a file failed badly");
        Ok(FileInfo::damaged(path))
    })
}

fn read_sheet(path: &Path) -> io::Result<Vec<Content>> {
    let mut contents = vec![Content::Sheet];
    let sheet = match CueSheet::read(path) {
        Ok(sheet) => sheet,
        Err(error) if error.kind() == io::ErrorKind::InvalidData => return Ok(contents),
        Err(error) => return Err(error),
    };
    let mut audio: HashMap<&str, Option<(Arc<Path>, FileInfo)>> = HashMap::new();
    for track in &sheet.tracks {
        let found = audio.entry(&track.file).or_insert_with(|| {
            let file = CueSheet::find_audio(path, &track.file)?;
            let info = read_info(&file).ok()?;
            Some((file.into(), info))
        });
        let Some((file, whole)) = found else {
            continue;
        };
        let end = track.end.or(whole.duration);
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        let title = match &*track.title {
            "" => format!("{name} {:02}", track.number),
            title => title.into(),
        };
        let artist = Some(&*track.performer).filter(|name| !name.is_empty());
        contents.push(Content::Song {
            info: FileInfo {
                tags: Tags {
                    title: title.into(),
                    artists: artist.map(Arc::from).into_iter().collect(),
                    album: match &*sheet.title {
                        "" => whole.tags.album.clone(),
                        title => title.into(),
                    },
                    album_artist: sheet.performer.as_str().into(),
                    disc: whole.tags.disc,
                    number: track.number,
                },
                duration: end.map(|end| end.saturating_sub(track.start)),
                // It is about the whole file.
                note: None,
                problem: whole.problem.or_else(|| {
                    let beyond = whole.duration.is_some_and(|length| track.start >= length);
                    beyond.then_some(Problem::Damaged)
                }),
                ..whole.clone()
            },
            cue: Some((
                file.clone(),
                CuePart {
                    sheet: path.into(),
                    start: track.start,
                    end: track.end,
                },
                share(file, track.start, end, whole.duration),
            )),
        });
    }
    Ok(contents)
}

/// How many bytes of a file belong to a part of it, more or less.
fn share(file: &Path, start: Duration, end: Option<Duration>, whole: Option<Duration>) -> u64 {
    let size = fs::metadata(file).map_or(0, |file| file.len());
    match (end, whole) {
        (Some(end), Some(whole)) if !whole.is_zero() => {
            let share = end.saturating_sub(start).as_secs_f64() / whole.as_secs_f64();
            (size as f64 * share.min(1.0)) as u64
        }
        _ => size,
    }
}
