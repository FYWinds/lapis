//! Files in the folder that nobody downloaded with this program: the service's
//! own client did, or the user put them there. The ones that say which song they
//! are count as downloads like all others.
//!
//! They are only read. What is known about them is written down, so that most of
//! them need not be read again at the next start.

use std::{
    collections::{HashMap, HashSet},
    fs, io,
    path::Path,
    rc::Rc,
    sync::{Arc, Mutex, PoisonError, atomic::AtomicBool},
    time::Instant,
};

use async_io::Timer;
use blocking::unblock;
use futures_lite::future;
use lapis_model::{Access, Quality, Song, Track};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

use super::{
    hub::{FILES, Hub, Lists},
    job::{DownloadId, Downloaded, Item},
    mover::Step,
    transfer::PARTS,
};
use crate::{
    library::is_listed,
    note::Note,
    paths, records,
    tags::{self, FileInfo},
    walk::{self, Change, LOOK, PATIENCE, Stamp},
};

pub(super) const FOUND: &str = "download_found";

/// The kinds of files that the service's client looks into.
const NOTED: [&str; 6] = ["mp3", "flac", "mp4", "aac", "m4a", "ncm"];

/// A file in the folder that is no download. Records of older versions have to
/// stay readable: whatever is added here needs a default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Found {
    pub path: Arc<Path>,
    pub stamp: Stamp,
    /// What it would be as one, if it says which song it is: there is a better
    /// file of that, or the user does not want it.
    pub file: Option<Downloaded>,
    /// The user took it off the list.
    #[serde(default)]
    pub hidden: bool,
}

/// What there is in the folder.
#[derive(Default)]
pub(super) struct Look {
    /// The folder itself is there. Otherwise nothing is known about its files.
    here: bool,
    seen: HashSet<String>,
    /// Directories that could not be read.
    unread: Vec<String>,
    /// The new and changed ones.
    found: Vec<Found>,
}

fn is_noted(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        let mut all = NOTED.iter();
        all.any(|other| extension.eq_ignore_ascii_case(other))
    })
}

/// Goes through the folder and reads what is not `known`: files by their keys,
/// and as they were then. Those without a stamp are not looked at.
///
/// Only reads, while the caller waits.
pub(super) fn look(folder: &Path, known: &HashMap<String, Option<Stamp>>) -> Look {
    let mut look = Look::default();
    if !folder.is_dir() {
        return look;
    }
    look.here = true;
    let parts = folder.join(PARTS);
    let mut files = Vec::new();
    walk::walk(
        folder.to_path_buf(),
        |dir| dir != parts,
        |dir| look.unread.push(paths::key(dir)),
        |path, meta| {
            // It is written down as text.
            if !(is_noted(&path) || is_listed(&path)) || !meta.is_file() || path.to_str().is_none()
            {
                return;
            }
            let (key, stamp) = (paths::key(&path), Stamp::of(meta));
            let is_known = known
                .get(&key)
                .is_some_and(|before| before.is_none_or(|before| before == stamp));
            look.seen.insert(key);
            if !is_known {
                files.push((path, stamp));
            }
        },
    );
    let found = Mutex::new(Vec::with_capacity(files.len()));
    walk::each(&files, &AtomicBool::new(false), |(path, stamp)| {
        match read(path, *stamp) {
            Ok(Some(file)) => {
                let mut found = found.lock().unwrap_or_else(PoisonError::into_inner);
                found.push(file);
            }
            Ok(None) => {}
            // Whoever writes it is not done, and that is another change.
            Err(error) => log::warn!("a file in the folder cannot be read: {error}"),
        }
    });
    look.found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
    look
}

/// `None` for what is no music at all.
fn read(path: &Path, stamp: Stamp) -> io::Result<Option<Found>> {
    let file = if is_noted(path) {
        noted(path, stamp, &tags::read(path)?)?
    } else {
        None
    };
    // A video without a note is a video.
    Ok((file.is_some() || is_listed(path)).then(|| Found {
        path: path.into(),
        stamp,
        file,
        hidden: false,
    }))
}

fn noted(path: &Path, stamp: Stamp, info: &FileInfo) -> io::Result<Option<Downloaded>> {
    let note = info.note.as_deref().and_then(Note::parse);
    let item = note.and_then(|note| match note.song() {
        Some(song) => Some(Item::Song(Song {
            id: song.id,
            title: song.title,
            subtitle: None,
            artists: song.artists,
            album: song.album,
            // The one that it says is that of the song.
            duration: Some(song.duration)
                .filter(|length| !length.is_zero())
                .or(info.duration)
                .unwrap_or_default(),
            disc: info.tags.disc,
            number: info.tags.number,
            released_at: None,
            in_cloud: false,
            loudness: None,
            access: Access::FREE,
        })),
        None => note.episode().map(Item::Episode),
    });
    let Some(item) = item else {
        return Ok(None);
    };
    // When it was loaded. It may have got its tags later.
    let created = fs::metadata(path)?.created().map(paths::millis);
    Ok(Some(Downloaded {
        id: DownloadId(0),
        item: Arc::new(item),
        quality: info.quality(),
        path: path.into(),
        size: stamp.size,
        format: info.format,
        sealed: info.sealed,
        bitrate: info.bitrate,
        gain: info.gain,
        peak: info.peak,
        finished_at: created.unwrap_or(stamp.modified),
        untagged: false,
        // Whoever made one put it there with the song.
        lyrics: true,
        root: None,
        moving: None,
        found: Some(stamp.modified),
        old: None,
        quiet: false,
        missing: false,
    }))
}

/// What has to be written down.
#[derive(Default)]
struct Changes {
    files: Vec<Arc<Downloaded>>,
    lost: Vec<DownloadId>,
    found: HashSet<u64>,
    gone: Vec<u64>,
}

impl Downloaded {
    /// Nobody downloaded it with this program.
    pub fn is_found(&self) -> bool {
        self.found.is_some()
    }

    /// It is here because the user asked for it.
    pub fn is_asked_for(&self) -> bool {
        !self.is_found() && !self.quiet
    }

    fn stamp(&self) -> Option<Stamp> {
        let size = self.size;
        self.found.map(|modified| Stamp { size, modified })
    }

    /// As something that is in the folder and not on the list.
    fn set_aside(&self, hidden: bool) -> Found {
        let stamp = self.stamp().unwrap_or(Stamp {
            size: self.size,
            // It is read again.
            modified: 0,
        });
        Found {
            path: self.path.clone(),
            stamp,
            file: Some(Self {
                found: Some(stamp.modified),
                old: None,
                quiet: false,
                ..self.clone()
            }),
            hidden,
        }
    }
}

impl Hub {
    /// Follows what happens in the folder for as long as the program runs.
    pub async fn follow_folder(self: Rc<Self>) {
        let mut stirred = self.stirred.watch();
        loop {
            self.look_through().await;
            loop {
                let stirs = async { stirred.changed().await };
                let time = async {
                    Timer::after(LOOK).await;
                    false
                };
                if future::or(stirs, time).await || self.is_out_of_step().await {
                    break;
                }
            }
            // Not while somebody is at it.
            let begun = Instant::now();
            while !self.hurry.take() && begun.elapsed() < self.pace.settle * PATIENCE {
                let stirs = async { stirred.changed().await };
                let quiet = async {
                    Timer::after(self.pace.settle).await;
                    false
                };
                if !future::or(stirs, quiet).await {
                    break;
                }
            }
        }
    }

    /// The folder is another one.
    pub fn look_now(&self) {
        self.hurry.set(true);
        self.stirred.notify();
    }

    /// Whether something is to be done although nothing is known to have
    /// changed.
    async fn is_out_of_step(&self) -> bool {
        let folder = self.settings().folder;
        let is_watched = self.watching.borrow().is_some();
        let has_old = self
            .lists()
            .files
            .list
            .iter()
            .any(|file| file.old.is_some());
        let is_there = unblock(move || folder.is_dir()).await;
        has_old || is_there != is_watched
    }

    fn watch_folder(&self, folder: &Path) {
        let mut watching = self.watching.borrow_mut();
        let is_same = watching.as_ref().is_some_and(|(of, _)| of == folder);
        if is_same && folder.is_dir() {
            return;
        }
        *watching = None;
        let (stirred, parts) = (self.stirred.clone(), paths::key(&folder.join(PARTS)));
        let watcher = walk::watcher(move |change| {
            // What is on its way here changes all the time.
            let is_part = matches!(&change, Change::At(path, _) if paths::is_within(&paths::key(path), &parts));
            if !is_part {
                stirred.notify();
            }
        });
        let watcher = watcher.and_then(|mut watcher: RecommendedWatcher| {
            watcher.watch(folder, RecursiveMode::Recursive).ok()?;
            Some(watcher)
        });
        *watching = watcher.map(|watcher| (folder.to_path_buf(), watcher));
    }

    async fn look_through(self: &Rc<Self>) {
        self.clone().check_files().await;
        self.recycle_old().await;
        let folder = self.settings().folder;
        // Before it is read, so that no change is missed.
        self.watch_folder(&folder);
        let known = self.lists().known();
        let look = {
            let folder = folder.clone();
            unblock(move || look(&folder, &known)).await
        };
        // Otherwise it is looked through again.
        if self.settings().folder != folder {
            return;
        }
        let changes = {
            let mut lists = self.lists();
            let mut changes = Changes::default();
            if look.here {
                lists.take_in(&folder, look, &mut changes);
                lists.promote(&folder, &mut changes);
            }
            lists.looked = Some(folder);
            changes
        };
        self.write_down(changes);
        self.show();
    }

    fn write_down(&self, changes: Changes) {
        let files = records::texts(changes.files.iter().map(|file| (file.id.0, &**file)));
        let found = {
            let mut lists = self.lists();
            lists.others = lists.list_others();
            let found = changes.found.iter();
            records::texts(found.filter_map(|id| Some((*id, lists.found.get(id)?))))
        };
        if files.is_empty()
            && found.is_empty()
            && changes.lost.is_empty()
            && changes.gone.is_empty()
        {
            return;
        }
        drop(self.config.database.run(move |file| {
            let change = file.transaction()?;
            for (id, record) in &files {
                records::put(&change, FILES, *id, record)?;
            }
            for id in changes.lost {
                records::delete(&change, FILES, id.0)?;
            }
            for (id, record) in &found {
                records::put(&change, FOUND, *id, record)?;
            }
            for id in changes.gone {
                records::delete(&change, FOUND, id)?;
            }
            change.commit()
        }));
    }

    /// Tries once more to be rid of files that a new one took the place of.
    async fn recycle_old(&self) {
        let old: Vec<_> = {
            let lists = self.lists();
            let files = lists.files.list.iter();
            files
                .filter_map(|file| Some((file.id, file.old.clone()?)))
                .collect()
        };
        if old.is_empty() {
            return;
        }
        let stays = {
            let files = old.iter().map(|(id, path)| (*id, path.to_path_buf()));
            let files = files.collect();
            unblock(move || paths::recycle(files)).await
        };
        let mut changed = Vec::new();
        for file in self.lists().files.edit() {
            let went = old
                .iter()
                .any(|(id, path)| *id == file.id && file.old.as_ref() == Some(path))
                && !stays.iter().any(|(id, _)| *id == file.id);
            if went {
                Arc::make_mut(file).old = None;
                changed.push(file.clone());
            }
        }
        self.save_files(&changed);
    }

    /// These are not to come up again although their files stay.
    pub fn hide(&self, files: &[Arc<Downloaded>]) {
        let mut changes = Changes::default();
        {
            let mut lists = self.lists();
            for file in files.iter().filter(|file| !file.missing) {
                let id = lists.queue.next_number();
                lists.found.insert(id, file.set_aside(true));
                changes.found.insert(id);
            }
        }
        self.write_down(changes);
    }

    /// Their files are gone, or they are back on the list.
    pub fn unhide(&self, files: &[Arc<Downloaded>]) {
        let mut changes = Changes::default();
        {
            let mut lists = self.lists();
            let keys: HashSet<_> = files.iter().map(|file| paths::key(&file.path)).collect();
            lists.found.retain(|id, found| {
                let is_one = keys.contains(&paths::key(&found.path));
                if is_one {
                    changes.gone.push(*id);
                }
                !is_one
            });
            // It may have been found meanwhile.
            let ids: HashSet<_> = files.iter().map(|file| file.id).collect();
            let is_twin = |file: &mut Arc<Downloaded>| {
                file.is_found() && !ids.contains(&file.id) && keys.contains(&paths::key(&file.path))
            };
            let twins = lists.files.edit().extract_if(.., is_twin);
            changes.lost.extend(twins.map(|file| file.id));
        }
        self.write_down(changes);
    }

    /// A song was downloaded that somebody else did, too, meanwhile. This one
    /// is on the list then.
    pub fn set_aside_twins(&self, new: &Downloaded) {
        let mut changes = Changes::default();
        {
            let mut lists = self.lists();
            let is_twin = |file: &mut Arc<Downloaded>| {
                file.is_found() && file.id != new.id && file.item.track() == new.item.track()
            };
            let twins: Vec<_> = lists.files.edit().extract_if(.., is_twin).collect();
            for twin in twins {
                changes.lost.push(twin.id);
                let id = lists.queue.next_number();
                lists.found.insert(id, twin.set_aside(false));
                changes.found.insert(id);
            }
        }
        self.write_down(changes);
    }

    /// Puts files back on the list that the user took off it and wants again
    /// now. Says which songs that were.
    pub fn bring_back(&self, wanted: &HashSet<Track>) -> HashSet<Track> {
        let folder = self.settings().folder;
        let mut changes = Changes::default();
        let mut back = HashSet::new();
        {
            let mut lists = self.lists();
            for (id, found) in &mut lists.found {
                let track = found.file.as_ref().map(|file| file.item.track());
                if let Some(track) = track.filter(|track| found.hidden && wanted.contains(track)) {
                    found.hidden = false;
                    changes.found.insert(*id);
                    back.insert(track);
                }
            }
            if back.is_empty() {
                return back;
            }
            lists.promote(&folder, &mut changes);
        }
        self.write_down(changes);
        back
    }
}

impl Lists {
    /// What need not be read again.
    fn known(&self) -> HashMap<String, Option<Stamp>> {
        let files = self.files.list.iter();
        let files = files.map(|file| (paths::key(&file.path), file.stamp()));
        let found = self.found.values();
        let found = found.map(|found| (paths::key(&found.path), Some(found.stamp)));
        files.chain(found).collect()
    }

    /// Files that somebody here is busy with, or has a plan for.
    fn ours(&self) -> HashSet<String> {
        let entries = self.queue.entries.iter();
        let steps = entries.filter_map(|entry| entry.row.what.last_step.as_ref());
        let steps = steps.map(|file| &file.path);
        let files = self.files.list.iter().flat_map(|file| {
            let to = match &file.moving {
                Some(Step::To(to)) => Some(to),
                _ => None,
            };
            to.into_iter().chain(&file.old)
        });
        steps.chain(files).map(|path| paths::key(path)).collect()
    }

    fn take_in(&mut self, folder: &Path, look: Look, changes: &mut Changes) {
        let (root, ours) = (paths::key(folder), self.ours());
        let is_gone = |path: &Path| {
            let key = paths::key(path);
            paths::is_within(&key, &root)
                && !look.seen.contains(&key)
                && !look.unread.iter().any(|dir| paths::is_within(&key, dir))
        };
        let found = look.found.into_iter();
        let mut read: HashMap<_, _> = found
            .map(|found| (paths::key(&found.path), found))
            .collect();
        read.retain(|key, _| !ours.contains(key));

        let files = self.files.edit();
        files.retain_mut(|file| {
            let key = paths::key(&file.path);
            if file.moving.is_some() || !file.is_found() {
                read.remove(&key);
                return true;
            }
            if is_gone(&file.path) {
                changes.lost.push(file.id);
                return false;
            }
            let Some(new) = read.get(&key) else {
                return true;
            };
            let same = new.file.as_ref();
            let same = same.filter(|new| new.item.track() == file.item.track());
            let Some(new) = same else {
                // It says something else now, or nothing.
                changes.lost.push(file.id);
                return false;
            };
            *file = Arc::new(Downloaded {
                id: file.id,
                finished_at: file.finished_at,
                root: file.root.clone(),
                old: file.old.clone(),
                ..new.clone()
            });
            changes.files.push(file.clone());
            read.remove(&key);
            true
        });

        // One that the user put away stays that under another name.
        let mut put_away = HashSet::new();
        self.found.retain(|id, found| {
            if let Some(new) = read.remove(&paths::key(&found.path)) {
                *found = Found {
                    hidden: found.hidden,
                    ..new
                };
                changes.found.insert(*id);
                return true;
            }
            if !is_gone(&found.path) {
                return true;
            }
            if let Some(file) = found.file.as_ref().filter(|_| found.hidden) {
                put_away.insert((found.stamp, file.item.track()));
            }
            changes.gone.push(*id);
            false
        });
        let mut new: Vec<_> = read.into_values().collect();
        new.sort_by(|a, b| a.path.cmp(&b.path));
        for mut found in new {
            let track = found.file.as_ref().map(|file| file.item.track());
            found.hidden = track.is_some_and(|track| put_away.contains(&(found.stamp, track)));
            let id = self.queue.next_number();
            self.found.insert(id, found);
            changes.found.insert(id);
        }
    }

    /// Has the best file of each song be the one on the list.
    fn promote(&mut self, folder: &Path, changes: &mut Changes) {
        let root = paths::key(folder);
        let mut best: HashMap<Track, (u64, Rank)> = HashMap::new();
        for (id, found) in &self.found {
            if let Some(file) = found.file.as_ref().filter(|_| !found.hidden)
                && paths::is_within(&paths::key(&found.path), &root)
            {
                let new = (*id, rank(file));
                let old = best.entry(file.item.track()).or_insert(new);
                if new.1 > old.1 {
                    *old = new;
                }
            }
        }
        if best.is_empty() {
            return;
        }
        // The best one that is on the list already.
        let mut listed: HashMap<Track, usize> = HashMap::new();
        for (at, file) in self.files.list.iter().enumerate() {
            let place = listed.entry(file.item.track()).or_insert(at);
            if rank(file) > rank(&self.files.list[*place]) {
                *place = at;
            }
        }
        let mut leaves = HashSet::new();
        for (track, (id, rank_of_new)) in best {
            if let Some(at) = listed.get(&track) {
                let old = self.files.list[*at].clone();
                if old.moving.is_some() || rank(&old) >= rank_of_new {
                    continue;
                }
                leaves.insert(old.id);
                changes.lost.push(old.id);
                if !old.missing {
                    let id = self.queue.next_number();
                    self.found.insert(id, old.set_aside(false));
                    changes.found.insert(id);
                }
            }
            let Some(Found {
                file: Some(mut file),
                ..
            }) = self.found.remove(&id)
            else {
                continue;
            };
            changes.found.remove(&id);
            changes.gone.push(id);
            file.id = DownloadId(self.queue.next_number());
            file.root = Some(folder.into());
            let file = Arc::new(file);
            changes.files.push(file.clone());
            self.files.edit().push(file);
        }
        self.files.edit().retain(|file| !leaves.contains(&file.id));
        self.sort_files();
    }

    /// Music in the folder that is no download.
    fn list_others(&self) -> Option<Arc<[Arc<Path>]>> {
        let root = paths::key(self.looked.as_deref()?);
        let found = self.found.values().filter(|found| !found.hidden);
        let found = found.map(|found| &found.path);
        let mut others: Vec<_> = found
            .filter(|path| paths::is_within(&paths::key(path), &root))
            .cloned()
            .collect();
        others.sort();
        Some(others.into())
    }
}

/// Which of several files of a song is the best one. One that is not there is
/// worse than any.
type Rank = (bool, Quality);

fn rank(file: &Downloaded) -> Rank {
    (!file.missing, file.quality)
}

/// Prints what there is in a folder, without changing anything.
#[cfg(test)]
pub(super) fn tell(folder: &Path) {
    use std::collections::BTreeMap;

    let begun = Instant::now();
    let first = look(folder, &HashMap::new());
    let took = begun.elapsed();
    let mut kinds: BTreeMap<String, [usize; 2]> = BTreeMap::new();
    let mut known = HashMap::new();
    let mut songs = HashSet::new();
    let mut qualities: BTreeMap<_, usize> = BTreeMap::new();
    let mut why: BTreeMap<&str, usize> = BTreeMap::new();
    for found in &first.found {
        let extension = found.path.extension().unwrap_or_default();
        let kind = kinds
            .entry(extension.to_string_lossy().to_lowercase())
            .or_default();
        kind[usize::from(found.file.is_some())] += 1;
        known.insert(paths::key(&found.path), Some(found.stamp));
        if let Some(file) = &found.file {
            songs.insert(file.item.track());
            *qualities.entry(file.quality).or_default() += 1;
            continue;
        }
        let reason = match tags::read(&found.path) {
            _ if !is_noted(&found.path) => "a kind that has none",
            Ok(info) if info.problem.is_some() => "damaged, or does not play",
            Ok(FileInfo { note: Some(_), .. }) => "a note that is not understood",
            Ok(_) => "no note",
            Err(_) => "cannot be read",
        };
        *why.entry(reason).or_default() += 1;
    }
    let begun = Instant::now();
    let second = look(folder, &known);
    println!("{} files, {} songs", first.seen.len(), songs.len());
    println!("without and with a note: {kinds:?}");
    println!("{qualities:?}");
    println!("why not: {why:?}");
    println!(
        "{took:?}, then {:?} for {} more",
        begun.elapsed(),
        second.found.len()
    );
}
