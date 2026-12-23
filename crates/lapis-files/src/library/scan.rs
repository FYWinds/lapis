//! Finds files and reads their tags, on separate threads.

use std::{
    collections::{HashMap, HashSet, hash_map::Entry},
    fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use lapis_model::FolderId;

use super::{
    core::{Content, Inbox, Message},
    song::CuePart,
};
use crate::{
    cue::CueSheet,
    paths,
    tags::{self, FileInfo, Problem, Tags},
    walk::{self, Stamp},
};

const SHEET: &str = "cue";

/// A scan to run.
pub(super) struct Job {
    pub folder: FolderId,
    pub root: Arc<Path>,
    pub what: What,
    /// Stamps of the files that were read before, by their keys.
    pub known: HashMap<String, Stamp>,
    /// Keys of folders that must not be entered.
    pub skip: Arc<[String]>,
    pub stop: Arc<AtomicBool>,
    pub to: Inbox,
}

pub(super) enum What {
    All,
    /// Only these paths. True means that a directory is scanned with everything
    /// in it.
    Paths(Vec<(PathBuf, bool)>),
}

/// A new or changed file.
pub(super) struct Found {
    pub path: PathBuf,
    pub stamp: Stamp,
    /// For a sheet, this contains the sheet and its songs. `None` if the file, or
    /// the audio of a sheet, could not be opened.
    pub contents: Option<Vec<Content>>,
}

/// The result of a scan.
#[derive(Default)]
pub(super) struct Listing {
    /// Whether the folder exists. If not, nothing is known about its files.
    pub here: bool,
    /// Paths that were scanned. A file at or below one of them exists if and only
    /// if it is in `seen`.
    pub covered: Vec<String>,
    pub seen: HashSet<String>,
    /// Directories that could not be read.
    pub unread: Vec<String>,
    /// Whether the scan ran to the end.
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
        log::error!("a scan could not be started: {error}");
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
                    // Another program is still writing or has locked the file.
                    Err(_) => {}
                }
            }
        }
    }
    files.retain(|(path, stamp)| job.known.get(&paths::key(path)) != Some(stamp));
    let _ = job.to.send(Message::ToRead(files.len()));

    walk::each(&files, &job.stop, |(path, stamp)| {
        let found = Found {
            path: path.clone(),
            stamp: *stamp,
            contents: read(path),
        };
        // Fails only when the library is closed.
        let _ = job.to.send(Message::Found(job.folder, found));
    });
    listing.complete = !job.stop.load(Ordering::Relaxed);
    listing
}

fn walk(job: &Job, from: PathBuf, listing: &mut Listing, files: &mut Vec<(PathBuf, Stamp)>) {
    let mut unread = Vec::new();
    walk::walk(
        from,
        |dir| !job.stop.load(Ordering::Relaxed) && !job.skip.contains(&paths::key(dir)),
        |dir| unread.push(paths::key(dir)),
        |path, meta| take(path, meta, listing, files),
    );
    listing.unread.extend(unread);
}

fn take(
    path: PathBuf,
    meta: &fs::Metadata,
    listing: &mut Listing,
    files: &mut Vec<(PathBuf, Stamp)>,
) {
    // The path is saved as text, so it must be valid Unicode.
    if !is_listed(&path) || !meta.is_file() || path.to_str().is_none() {
        return;
    }
    listing.seen.insert(paths::key(&path));
    files.push((path, Stamp::of(meta)));
}

/// Whether the library supports files of this type.
pub(crate) fn is_listed(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(tags::is_music) || is_sheet(path)
}

pub(super) fn is_sheet(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(SHEET))
}

fn read(path: &Path) -> Option<Vec<Content>> {
    let contents = if is_sheet(path) {
        read_sheet(path)
    } else {
        tags::read(path).map(|info| vec![Content::Song { info, cue: None }])
    };
    contents
        .inspect_err(|error| log::warn!("a file cannot be read: {error}"))
        .ok()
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
        let found = match audio.entry(&track.file) {
            Entry::Occupied(found) => found.into_mut(),
            Entry::Vacant(place) => {
                let info = CueSheet::find_audio(path, &track.file)
                    .map(|file| tags::read(&file).map(|info| (file.into(), info)));
                place.insert(info.transpose()?)
            }
        };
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
                // The note describes the whole file.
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

/// Estimates how many bytes of a file belong to a part of it.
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
