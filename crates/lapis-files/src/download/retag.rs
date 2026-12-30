//! Adds tags to finished files. A file is either replaced completely or stays as
//! it was.

use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, File, FileTimes},
    io,
    os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
    time::{Duration, SystemTime},
};

use blocking::unblock;
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_SYSTEM,
};

use super::{
    hub::Hub,
    job::{DownloadId, Downloaded, FailureKind, Item},
    mover::has_room,
    transfer::PARTS,
};
use crate::{
    Failure,
    beside::lyrics_text,
    extra::{Extra, ExtraTags},
    label::{self, LabelError},
    loudness::Meter,
    ncm::read_full,
    paths,
    tags::Format,
    walk::{self, Stamp},
    worker::Hub as _,
};

/// The extension of the copies that are being made.
const COPY: &str = "tags";
/// The attributes that a changed file keeps. Windows sets the archive attribute of
/// every changed file.
const KEPT: u32 =
    FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED;
/// Changes of many files are shown together.
const SHOWN_AFTER: Duration = Duration::from_secs(1);

type Outcome<T> = Result<T, Failure>;

/// The additional tags that a file does not have.
#[derive(Debug, Clone, PartialEq)]
pub struct Untagged {
    pub id: DownloadId,
    pub missing: HashSet<Extra>,
    /// The text of the lyrics file that was saved with the song, if it is needed.
    pub lyrics: Option<Arc<str>>,
}

impl Untagged {
    /// Whether the lyrics can add something: the credits are in the same text.
    pub fn needs_lyrics(&self) -> bool {
        let credits = [Extra::Composer, Extra::Lyricist, Extra::Arranger];
        self.missing.contains(&Extra::Lyrics)
            || credits.iter().all(|credit| self.missing.contains(credit))
    }
}

impl Downloaded {
    /// Whether additional tags can be written into the file: it is a song from
    /// the catalog in a format that every player can read.
    pub fn takes_tags(&self) -> bool {
        let is_song = match &*self.item {
            Item::Song(_) => true,
            Item::Cloud(file) => file.matched,
            Item::Episode(_) => false,
        };
        let is_open = matches!(self.format, Format::Mp3 | Format::Flac | Format::M4a);
        is_song && is_open && !self.sealed && !self.missing
    }
}

impl Hub {
    /// Reads which additional tags the files do not have. Files that have all of
    /// them are left out.
    pub async fn untagged(
        self: Rc<Self>,
        ids: Vec<DownloadId>,
    ) -> Vec<(DownloadId, Outcome<Untagged>)> {
        let ids: HashSet<_> = ids.into_iter().collect();
        let files: Vec<_> = {
            let lists = self.lists();
            let files = lists.files.list.iter();
            files
                .filter(|file| ids.contains(&file.id))
                .cloned()
                .collect()
        };
        unblock(move || {
            let found = Mutex::new(Vec::with_capacity(files.len()));
            walk::each(&files, &AtomicBool::new(false), |file| {
                let missing = look(file);
                if !matches!(&missing, Ok(it) if it.missing.is_empty()) {
                    let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                    found.push((file.id, missing));
                }
            });
            let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
            found.sort_by_key(|(id, _)| *id);
            found
        })
        .await
    }

    /// Adds the tags that a file does not have. Returns whether there were any.
    pub async fn add_tags(self: Rc<Self>, id: DownloadId, tags: ExtraTags) -> Outcome<bool> {
        let file = {
            let mut lists = self.lists();
            let file = lists.files.list.iter().find(|file| file.id == id).cloned();
            let file = file.ok_or_else(not_there)?;
            let mut entries = lists.queue.entries.iter();
            let is_leaving = entries.any(|it| it.now.finishing && it.row.what.replaces == Some(id));
            if file.moving.is_some() || is_leaving || !lists.held.insert(id) {
                let detail = "the file is being moved or replaced";
                return Err(Failure::new(FailureKind::InUse, detail));
            }
            file
        };
        let root = file.root().to_path_buf();
        self.worked_in.borrow_mut().insert(root.clone());
        let meter = self.config.meter.clone();
        let changed = {
            let path = file.path.clone();
            unblock(move || {
                let parts = root.join(PARTS);
                fs::create_dir_all(&parts)?;
                let copy = parts.join(format!("{}.{COPY}", id.0));
                add_tags(&path, &copy, &tags, &meter)
            })
            .await
        };
        let changed = changed.map(|new| {
            let mut lists = self.lists();
            let mut files = lists.files.edit().iter_mut();
            let file = files.find(|file| file.id == id).zip(new);
            file.map(|(file, new)| {
                let file = Arc::make_mut(file);
                file.size = new.size;
                // The file is the same as before, so it is not read again.
                if let Some(modified) = &mut file.found {
                    *modified = new.modified;
                }
                Arc::new(file.clone())
            })
        });
        self.release(id);
        let changed = changed?;
        self.save_files(changed.as_slice());
        if changed.is_some() && !self.is_showing.replace(true) {
            self.spawn(async move |hub| {
                hub.clock.after(SHOWN_AFTER).await;
                hub.is_showing.set(false);
                hub.show();
            });
        }
        Ok(changed.is_some())
    }

    /// Lets others use a file again that was added to [`Lists::held`].
    ///
    /// [`Lists::held`]: super::hub::Lists::held
    pub fn release(&self, id: DownloadId) {
        self.lists().held.remove(&id);
        self.let_go.notify();
    }

    /// Waits until none of these files is held, or no file at all if `ids` is
    /// `None`.
    pub async fn wait_for_held(&self, ids: Option<&HashSet<DownloadId>>) {
        loop {
            let mut let_go = {
                let held = &self.lists().held;
                if ids.map_or(held.is_empty(), |ids| ids.is_disjoint(held)) {
                    return;
                }
                self.let_go.watch()
            };
            #[cfg(test)]
            self.held_up.notify();
            let_go.changed().await;
        }
    }

    /// Removes the copies that were left when the program was stopped.
    pub async fn sweep(self: Rc<Self>) {
        let current = self.settings().folder;
        let folders: BTreeSet<PathBuf> = {
            let lists = self.lists();
            let files = lists.files.list.iter();
            let roots = files.map(|file| file.root().to_path_buf());
            roots.chain([current]).collect()
        };
        let swept = unblock(move || {
            let mut swept = folders;
            swept.retain(|folder| {
                let files = fs::read_dir(folder.join(PARTS)).into_iter().flatten();
                let copies = files.flatten().map(|file| file.path());
                let copies = copies.filter(|path| path.extension().is_some_and(|it| it == COPY));
                // Fails if another process is writing the copy.
                copies.filter(|path| fs::remove_file(path).is_ok()).count() > 0
            });
            swept
        })
        .await;
        self.worked_in.borrow_mut().extend(swept);
    }
}

impl From<LabelError> for Failure {
    fn from(error: LabelError) -> Self {
        let kind = error.io().map_or(FailureKind::Damaged, FailureKind::of);
        Self::new(kind, error.to_string())
    }
}

fn not_there() -> Failure {
    Failure::new(FailureKind::NoFolder, "the file does not exist")
}

fn open(path: &Path) -> Outcome<File> {
    File::open(path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => not_there(),
        _ => error.into(),
    })
}

fn look(file: &Downloaded) -> Outcome<Untagged> {
    let present = label::extras_of(&open(&file.path)?)?;
    let missing = present.map_or_else(HashSet::new, |present| {
        // A file without a peak is complete, because it may not be known.
        let all = Extra::ALL.into_iter();
        all.filter(|extra| *extra != Extra::Peak && !present.contains(extra))
            .collect()
    });
    let mut untagged = Untagged {
        id: file.id,
        missing,
        lyrics: None,
    };
    if file.lyrics && untagged.needs_lyrics() {
        let text = lyrics_text(&file.path.with_extension("lrc"));
        untagged.lyrics = text.ok().flatten().map(Into::into);
    }
    Ok(untagged)
}

/// Adds the tags that a file does not have and returns its new stamp. `None` if it
/// has all of them. The audio, all other tags, the creation time and the attributes
/// such as hidden stay the same, and `meter` keeps its loudness. The modification
/// time changes, because other programs only read the file again if it does. Not
/// kept are permissions set for this file alone, alternate data streams, and
/// whether NTFS compresses or encrypts it. A read-only file is refused.
///
/// The copy is made at `temporary`, which must be on the same disk. It is gone
/// when this returns. Blocks the caller.
fn add_tags(
    path: &Path,
    temporary: &Path,
    tags: &ExtraTags,
    meter: &Meter,
) -> Outcome<Option<Stamp>> {
    let from = open(path)?;
    let meta = from.metadata()?;
    let present = label::extras_of(&from)?;
    let gaps = present.map_or_else(Vec::new, |present| tags.gaps(&present));
    if gaps.is_empty() {
        return Ok(None);
    }
    let (free, _) = paths::disk_space(temporary)?;
    has_room(meta.len(), free)?;

    if meta.permissions().readonly() {
        let detail = "the file is read-only";
        return Err(Failure::new(FailureKind::NoPermission, detail));
    }

    let old = Stamp::of(&meta);
    let copied = (|| -> Outcome<Stamp> {
        // Another process must not remove the copy; see [`Hub::sweep`].
        let to = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(0)
            .open(temporary)?;
        label::fill(&from, &to, &gaps)?;
        if !has_same_sound(&from, &to)? {
            let detail = "the audio of the copy differs from the original";
            return Err(Failure::new(FailureKind::Damaged, detail));
        }
        let times = FileTimes::new()
            .set_created(meta.created()?)
            .set_modified(SystemTime::now());
        to.set_times(times)?;
        paths::set_attributes(temporary, meta.file_attributes() & KEPT)?;
        to.sync_all()?;
        Ok(Stamp::of(&to.metadata()?))
    })();
    drop(from);
    let replaced = copied.and_then(|new| {
        if Stamp::of(&fs::metadata(path)?) != old {
            let detail = "the file was changed in the meantime";
            return Err(Failure::new(FailureKind::InUse, detail));
        }
        meter.keep(path, old, new);
        // Replaces the file in one step. A program that is reading it can go on
        // with the old one.
        fs::rename(temporary, path).map_err(|error| {
            meter.keep(path, new, old);
            // The folder is writable, so another program does not share the file.
            match error.kind() {
                io::ErrorKind::PermissionDenied => {
                    Failure::new(FailureKind::InUse, error.to_string())
                }
                _ => error.into(),
            }
        })?;
        Ok(Some(new))
    });
    if replaced.is_err() {
        let _ = fs::remove_file(temporary);
    }
    replaced
}

/// Reads the audio of both files from disk and compares it.
fn has_same_sound(one: &File, other: &File) -> Outcome<bool> {
    const PIECE: usize = 1 << 20;
    let (parts, others) = (label::sound_of(one)?, label::sound_of(other)?);
    if parts.len() != others.len() {
        return Ok(false);
    }
    let (mut piece, mut other_piece) = (vec![0; PIECE], vec![0; PIECE]);
    for (part, other_part) in parts.into_iter().zip(others) {
        let length = part.end - part.start;
        if other_part.end - other_part.start != length {
            return Ok(false);
        }
        let mut done = 0;
        while done < length {
            let count = PIECE.min(usize::try_from(length - done).unwrap_or(PIECE));
            let (piece, other_piece) = (&mut piece[..count], &mut other_piece[..count]);
            let read = read_full(one, part.start + done, piece)?;
            let other_read = read_full(other, other_part.start + done, other_piece)?;
            if read < count || other_read < count || piece != other_piece {
                return Ok(false);
            }
            done += count as u64;
        }
    }
    Ok(true)
}
