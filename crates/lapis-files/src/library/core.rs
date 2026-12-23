//! What the library knows, on a thread of its own.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    mem,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use futures_lite::future::block_on;
use lapis_model::{Error, ErrorKind, FileId, FolderId, Result};
use lapis_store::{Database, Opened, Preferences, rusqlite};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

use super::{
    LibraryOptions,
    scan::{self, Found, Job, Listing, What},
    song::{CuePart, FileState, LocalSong, MatchedBy, Online, OnlineSong},
    state::{Folder, LibraryState, Scan, Songs},
};
use crate::{
    note::Note,
    paths,
    records::{self, Records},
    signal::Shown,
    tags::{FileInfo, Tags},
    walk::{self, Change, LOOK, PATIENCE, Stamp},
};

/// The lists are renewed this often while songs are found.
const SHOW: Duration = Duration::from_millis(250);
/// Songs written in one go.
const PORTION: usize = 500;
/// Two lengths that differ by less are of the same song.
const SAME_LENGTH: Duration = Duration::from_secs(2);

pub(super) type Inbox = Sender<Message>;

pub(super) enum Message {
    Do(Box<dyn FnOnce(&mut Core) + Send>),
    /// How many files the scan is going to read.
    ToRead(usize),
    Found(FolderId, Found),
    Scanned(FolderId, Listing),
    Changed(Change),
    Here(Vec<(FolderId, bool)>),
}

/// What a file is, or a part of it.
#[expect(clippy::large_enum_variant, reason = "nearly all of them are songs")]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) enum Content {
    Song {
        info: FileInfo,
        /// The audio file, which part of it, and the bytes of that.
        cue: Option<(Arc<Path>, CuePart, u64)>,
    },
    /// The songs in it are written down beside it.
    Sheet,
}

/// What is written down about a file or a song in a sheet. Records of older
/// versions have to stay readable: whatever is added here, or to what is in
/// here, needs a default.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Row {
    folder: FolderId,
    path: Arc<Path>,
    /// Zero for a file, otherwise which song of the sheet.
    part: usize,
    size: u64,
    modified: i64,
    added_at: i64,
    /// Taken off the list by the user.
    hidden: bool,
    missing: bool,
    content: Content,
    online: Online,
    asked: bool,
}

impl Row {
    fn stamp(&self) -> Stamp {
        Stamp {
            size: self.size,
            modified: self.modified,
        }
    }
}

struct Entry {
    row: Row,
    key: String,
    /// The key of the audio file of a song in a sheet.
    audio: Option<String>,
    /// How it is shown; made when needed.
    song: Option<Arc<LocalSong>>,
}

impl Entry {
    fn new(row: Row) -> Self {
        let audio = match &row.content {
            Content::Song {
                cue: Some((audio, ..)),
                ..
            } => Some(paths::key(audio)),
            _ => None,
        };
        Self {
            key: paths::key(&row.path),
            audio,
            row,
            song: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FolderRow {
    path: Arc<Path>,
    scanned_at: Option<i64>,
    /// No longer used. It stays until the next start, for the user to change
    /// their mind.
    removed: bool,
    /// It is not the user's choice but there for [`LibraryOptions::loose`].
    #[serde(default, skip_serializing_if = "is_false")]
    loose: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl FolderRow {
    fn new(path: PathBuf) -> Self {
        Self {
            path: path.into(),
            scanned_at: None,
            removed: false,
            loose: false,
        }
    }

    fn is_used(&self) -> bool {
        !self.removed && !self.loose
    }
}

struct FolderEntry {
    row: FolderRow,
    key: String,
    here: bool,
    watched: bool,
}

struct Scanning {
    folder: FolderId,
    whole: bool,
    stop: Arc<AtomicBool>,
    read: usize,
    found: usize,
}

/// What belongs to somebody else, by keys.
#[derive(Default)]
struct Others {
    places: Vec<String>,
    files: HashSet<String>,
}

impl Others {
    fn new(options: &LibraryOptions) -> Self {
        let key = |path: &Path| paths::tidy(path).ok().map(|path| paths::key(&path));
        let places = options.excluded.iter().filter_map(|path| key(path));
        Self {
            places: places.collect(),
            files: options.taken.iter().filter_map(|path| key(path)).collect(),
        }
    }

    fn have(&self, key: &str) -> bool {
        self.has_place(key) || self.files.contains(key)
    }

    fn has_place(&self, key: &str) -> bool {
        let mut places = self.places.iter();
        places.any(|root| paths::is_within(key, root))
    }
}

pub(super) struct Core {
    database: Database,
    preferences: Arc<Preferences>,
    shown: Arc<Shown<LibraryState>>,
    options: LibraryOptions,
    others: Others,
    /// How long files have to be left alone before they are read.
    settle: Duration,
    inbox: Inbox,
    opened: Opened,
    folders: BTreeMap<FolderId, FolderEntry>,
    entries: BTreeMap<FileId, Entry>,
    /// All that is known of a file, by its key.
    by_path: HashMap<String, Vec<FileId>>,
    last_id: u64,
    // To be written.
    dirty: HashSet<FileId>,
    dead: Vec<FileId>,
    // Scanning.
    scanning: Option<Scanning>,
    to_scan: VecDeque<FolderId>,
    /// Songs that were not there before the scans that are going on.
    fresh: Vec<FileId>,
    /// Of the database, when everything was in it.
    generation: u64,
    watcher: Option<RecommendedWatcher>,
    changed: HashMap<PathBuf, bool>,
    /// When to read them, and when at the latest.
    due: Option<(Instant, Instant)>,
    look_at: Instant,
    looking: bool,
    /// The state that is shown is an old one, and since when.
    stale: Option<Instant>,
    songs: Arc<Songs>,
    songs_stale: bool,
    closed: bool,
}

type Loaded = (Records, Records, u64);

fn load(file: &mut rusqlite::Connection) -> rusqlite::Result<Loaded> {
    let folders = records::all(file, "library_folders")?;
    let files = records::all(file, "library_files")?;
    let last = file.query_row("SELECT ifnull(max(id), 0) FROM library_ids", [], |row| {
        row.get::<_, i64>(0)
    })?;
    Ok((folders, files, last as u64))
}

impl Core {
    pub fn new(
        database: Database,
        preferences: Arc<Preferences>,
        shown: Arc<Shown<LibraryState>>,
        options: LibraryOptions,
        settle: Duration,
        inbox: Inbox,
    ) -> Self {
        Self {
            database,
            preferences,
            shown,
            others: Others::new(&options),
            options,
            settle,
            inbox,
            opened: Opened::AsLeft,
            folders: BTreeMap::new(),
            entries: BTreeMap::new(),
            by_path: HashMap::new(),
            last_id: 0,
            dirty: HashSet::new(),
            dead: Vec::new(),
            scanning: None,
            to_scan: VecDeque::new(),
            fresh: Vec::new(),
            generation: 0,
            watcher: None,
            changed: HashMap::new(),
            due: None,
            look_at: Instant::now() + LOOK,
            looking: false,
            stale: None,
            songs: Arc::default(),
            songs_stale: true,
            closed: false,
        }
    }

    pub fn run(mut self, messages: &Receiver<Message>) {
        self.load();
        self.show();
        self.watch_folders();
        self.scan_folders(self.used_folders());
        self.take_loose();
        while !self.closed {
            let now = Instant::now();
            let shows = self.stale.map(|since| since + SHOW);
            // It has to wait for the end of the scan, which is a message.
            let due = self.due.filter(|_| self.scanning.is_none());
            let due = due.map(|(quiet, latest)| quiet.min(latest));
            let next = [shows, due, Some(self.look_at)].into_iter().flatten().min();
            let wait = next.map_or(LOOK, |next| next.saturating_duration_since(now));
            match messages.recv_timeout(wait) {
                Ok(message) => self.take(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            let now = Instant::now();
            if self
                .due
                .is_some_and(|(quiet, latest)| quiet.min(latest) <= now)
                && self.scanning.is_none()
            {
                self.read_changed();
            }
            if self.look_at <= now {
                self.look_at = now + LOOK;
                self.save();
                self.look_for_folders();
            }
            if self.stale.is_some_and(|since| since + SHOW <= now) {
                self.save();
                self.show();
            }
        }
    }

    #[cfg(test)]
    pub fn database(&self) -> &Database {
        &self.database
    }

    /// Ends the thread.
    pub fn close(&mut self) {
        self.stop_scan();
        self.save();
        self.closed = true;
    }

    fn take(&mut self, message: Message) {
        match message {
            Message::Do(work) => work(self),
            Message::ToRead(count) => {
                if let Some(scanning) = &mut self.scanning {
                    scanning.found = count;
                    self.touch_scan();
                }
            }
            Message::Found(folder, found) => {
                if let Some(scanning) = &mut self.scanning {
                    scanning.read += 1;
                }
                self.take_in(folder, found);
                self.touch();
            }
            Message::Scanned(folder, listing) => self.finish_scan(folder, &listing),
            Message::Changed(Change::Missed) => self.scan_folders(self.used_folders()),
            Message::Changed(Change::At(path, whole)) => {
                *self.changed.entry(path).or_default() |= whole;
                let now = Instant::now();
                let latest = self.due.map(|(_, latest)| latest);
                let latest = latest.unwrap_or(now + self.settle * PATIENCE);
                self.due = Some((now + self.settle, latest));
            }
            Message::Here(found) => {
                self.looking = false;
                for (id, here) in found {
                    let entry = self.folders.get(&id).filter(|folder| !folder.row.removed);
                    let is_other = |folder: &FolderEntry| {
                        folder.here != here || here && !folder.watched && !folder.row.loose
                    };
                    if entry.is_some_and(is_other) {
                        self.scan_folders([id]);
                    }
                }
            }
        }
    }

    /// The lists are no longer right.
    pub fn touch(&mut self) {
        self.songs_stale = true;
        self.touch_scan();
    }

    fn touch_scan(&mut self) {
        self.stale.get_or_insert_with(Instant::now);
    }

    /// The user did something and wants to see it.
    pub fn show_now(&mut self) {
        self.touch();
        self.save();
        self.show();
    }

    // What is written down.

    fn load(&mut self) {
        let (loaded, opened) = block_on(records::load(&self.database, load));
        self.opened = opened;
        let (folders, files, last) = loaded.unwrap_or_default();
        self.last_id = last;
        self.generation = self.database.generation();
        let unread = self.load_folders(folders);
        for (id, record) in files {
            self.last_id = self.last_id.max(id);
            let row = records::parse::<Row>(id, &record);
            let Some(row) = row.filter(|row| !unread.contains(&row.folder)) else {
                continue;
            };
            let id = FileId(id);
            // What the user put away and is gone will not come back.
            let is_over = !self.folders.contains_key(&row.folder) || row.hidden && row.missing;
            // It was read anew while the first record was not understood.
            let others = self.by_path.get(&paths::key(&row.path));
            let mut others = others.into_iter().flatten();
            if is_over || others.any(|other| self.entries[other].row.part == row.part) {
                self.dead.push(id);
            } else {
                self.put(id, row);
            }
        }
        self.dirty.clear();
        self.save_folders();
    }

    /// Which folders there are is a setting; here is what else is known.
    /// Returns the ones whose record is not understood.
    fn load_folders(&mut self, folders: Records) -> HashSet<FolderId> {
        // Some of them may not have been readable any more, or not yet.
        let damaged = self.preferences.backup().is_some() || self.preferences.unread().is_some();
        let (mut unread, mut gone) = (HashSet::new(), Vec::new());
        let mut known = HashSet::new();
        let mut listed = BTreeMap::new();
        for path in &self.preferences.get().library.folders {
            if let Ok(path) = paths::tidy(path)
                && path.has_root()
            {
                listed.insert(paths::key(&path), path);
            }
        }
        for (id, record) in folders {
            self.last_id = self.last_id.max(id);
            let Some(mut row) = records::parse::<FolderRow>(id, &record) else {
                unread.insert(FolderId(id));
                continue;
            };
            if row.loose {
                self.folders.insert(FolderId(id), FolderEntry::new(row));
                continue;
            }
            let key = paths::key(&row.path);
            let is_listed = listed.remove(&key).is_some();
            if !is_listed && row.removed || !known.insert(key) {
                gone.push(id);
                continue;
            }
            if !is_listed && damaged {
                self.list_folder(&row.path, true);
            }
            // If the settings are only wrong today, everything is still there
            // for the next start.
            row.removed = !is_listed && !damaged;
            self.folders.insert(FolderId(id), FolderEntry::new(row));
        }
        for path in listed.into_values() {
            let id = FolderId(self.next_id());
            self.folders
                .insert(id, FolderEntry::new(FolderRow::new(path)));
        }
        drop(records::forget(&self.database, "library_folders", gone));
        unread
    }

    /// Puts a folder into the settings, or takes it out.
    fn list_folder(&self, path: &Path, used: bool) {
        let key = paths::key(path);
        self.preferences.update(|settings| {
            let folders = &mut settings.library.folders;
            folders
                .retain(|other| paths::tidy(other).map_or(true, |other| paths::key(&other) != key));
            if used {
                folders.push(path.into());
            }
        });
    }

    /// Never the same twice, whatever happens to the records.
    fn next_id(&mut self) -> u64 {
        paths::next_id(&mut self.last_id)
    }

    fn put(&mut self, id: FileId, row: Row) {
        let entry = Entry::new(row);
        let ids = self.by_path.entry(entry.key.clone()).or_default();
        if !ids.contains(&id) {
            ids.push(id);
        }
        self.entries.insert(id, entry);
        self.dirty.insert(id);
    }

    fn drop_entry(&mut self, id: FileId) -> Option<Entry> {
        let entry = self.entries.remove(&id)?;
        if let Some(ids) = self.by_path.get_mut(&entry.key) {
            ids.retain(|other| *other != id);
            if ids.is_empty() {
                self.by_path.remove(&entry.key);
            }
        }
        self.dirty.remove(&id);
        self.dead.push(id);
        Some(entry)
    }

    /// Changes what is written down about a song.
    fn edit(&mut self, id: FileId, change: impl FnOnce(&mut Row)) {
        if let Some(entry) = self.entries.get_mut(&id) {
            change(&mut entry.row);
            entry.song = None;
            self.dirty.insert(id);
        }
    }

    fn save_folders(&self) {
        let rows = self.folders.iter().map(|(id, it)| (id.0, &it.row));
        let rows = records::texts(rows);
        // They are few.
        drop(records::save(&self.database, "library_folders", rows));
    }

    fn save(&mut self) {
        // A second time if it turned out to be damaged only now.
        for _ in 0..2 {
            let generation = self.database.generation();
            if generation != self.generation {
                // There is another file, without what was written before.
                self.generation = generation;
                self.dirty = self.entries.keys().copied().collect();
                self.save_folders();
                self.opened = block_on(self.database.opened()).unwrap_or(Opened::AsLeft);
                self.touch_scan();
            }
            let (dead, dirty) = (mem::take(&mut self.dead), mem::take(&mut self.dirty));
            let Err(error) = self.try_save(&dead, &dirty) else {
                return;
            };
            log::error!("the library is not written down: {error}");
            // The next time, then.
            self.dead.extend(dead);
            self.dirty.extend(dirty);
        }
    }

    fn try_save(&self, dead: &[FileId], dirty: &HashSet<FileId>) -> Result<()> {
        if dead.is_empty() && dirty.is_empty() {
            return Ok(());
        }
        let entries = dirty
            .iter()
            .filter_map(|id| Some((id, self.entries.get(id)?)));
        let rows = records::texts(entries.map(|(id, entry)| (id.0, &entry.row)));
        let last = self.last_id as i64;
        let dead = dead.to_vec();
        block_on(self.database.run(move |file| {
            let change = file.transaction()?;
            // Ids of songs that are gone may still be known to others.
            change.execute("DELETE FROM library_ids", [])?;
            change.execute("INSERT INTO library_ids VALUES (?)", [last])?;
            for id in dead {
                records::delete(&change, "library_files", id.0)?;
            }
            change.commit()
        }))?;
        let mut rows = rows.into_iter();
        loop {
            // Others wait for the database, too.
            let portion: Vec<_> = rows.by_ref().take(PORTION).collect();
            if portion.is_empty() {
                return Ok(());
            }
            block_on(records::save(&self.database, "library_files", portion))?;
        }
    }

    // What is shown.

    fn show(&mut self) {
        self.stale = None;
        if mem::take(&mut self.songs_stale) {
            self.songs = Arc::new(self.list());
        }
        // One in an excluded place has nothing, until that is elsewhere.
        let mut folders: Vec<_> = self
            .folders
            .iter()
            .filter(|(_, folder)| {
                folder.row.loose || folder.row.is_used() && !self.others.has_place(&folder.key)
            })
            .map(|(id, folder)| Folder {
                id: *id,
                path: folder.row.path.clone(),
                here: folder.here,
                scanned_at: folder.row.scanned_at,
                songs: 0,
                duration: Duration::ZERO,
                size: 0,
            })
            .collect();
        for entry in self.entries.values() {
            let Some(song) = entry.song.as_ref().filter(|song| listed(song)) else {
                continue;
            };
            let at = folders.binary_search_by_key(&song.folder, |folder| folder.id);
            if let Some(folder) = at.ok().and_then(|at| folders.get_mut(at)) {
                folder.songs += 1;
                folder.duration += song.duration.unwrap_or_default();
                folder.size += song.size;
            }
        }
        let loose = self.loose_folder();
        let loose = folders.extract_if(.., |folder| Some(folder.id) == loose);
        let loose = loose.last().filter(|folder| folder.songs > 0);
        self.shown.set(LibraryState {
            loaded: true,
            loose,
            opened: self.opened.clone(),
            folders: folders.into(),
            songs: self.songs.clone(),
            scan: self
                .scanning
                .as_ref()
                .filter(|scanning| scanning.whole)
                .map(|scanning| Scan {
                    folder: scanning.folder,
                    read: scanning.read,
                    found: scanning.found,
                }),
        });
    }

    fn list(&mut self) -> Songs {
        // A file that a sheet cuts into songs is not a song itself.
        let in_sheets = self.entries.values().filter(|entry| !entry.row.missing);
        let cut: HashSet<String> = in_sheets.filter_map(|entry| entry.audio.clone()).collect();
        let gone: HashSet<FileId> = {
            let entries = self.entries.iter();
            let gone = entries.filter(|(_, entry)| {
                entry.row.missing || entry.audio.as_ref().is_some_and(|key| self.is_missing(key))
            });
            gone.map(|(id, _)| *id).collect()
        };
        let (mut all, mut unplayable, mut away) = (Vec::new(), Vec::new(), Vec::new());
        for (id, entry) in &mut self.entries {
            let row = &entry.row;
            let Content::Song { info, cue } = &row.content else {
                continue;
            };
            let folder = self.folders.get(&row.folder);
            let Some(folder) = folder.filter(|folder| !folder.row.removed) else {
                entry.song = None;
                continue;
            };
            let short = info.duration.is_some_and(|d| d < self.options.min_duration);
            let is_out = !folder.row.loose && self.others.have(&entry.key);
            if row.hidden || cue.is_none() && (short || cut.contains(&entry.key)) || is_out {
                entry.song = None;
                continue;
            }
            let is_gone = gone.contains(id);
            // Nobody misses what could not be played.
            if info.problem.is_some() && (!folder.here || is_gone) {
                entry.song = None;
                continue;
            }
            let state = if !folder.here {
                FileState::Away
            } else if is_gone {
                FileState::Missing
            } else if let Some(problem) = info.problem {
                FileState::Unplayable(problem)
            } else {
                FileState::Here
            };
            let song = match &mut entry.song {
                Some(song) => song,
                none => none.insert(Arc::new(shown(*id, row, info, cue.as_ref()))),
            };
            if song.state != state {
                Arc::make_mut(song).state = state;
            }
            match state {
                FileState::Here | FileState::Missing => all.push(song.clone()),
                FileState::Unplayable(_) => unplayable.push(song.clone()),
                FileState::Away => away.push(song.clone()),
            }
        }
        Songs::new(all, unplayable, away)
    }

    fn is_missing(&self, key: &str) -> bool {
        let entries = self.by_path.get(key).into_iter().flatten();
        entries
            .filter_map(|id| self.entries.get(id))
            .any(|entry| entry.row.missing)
    }

    // Folders.

    fn used_folders(&self) -> Vec<FolderId> {
        let folders = self.folders.iter();
        let used = folders.filter(|(_, folder)| folder.row.is_used());
        used.map(|(id, _)| *id).collect()
    }

    pub fn set_options(&mut self, options: LibraryOptions) {
        let old = mem::replace(&mut self.options, options);
        if old.watch != self.options.watch {
            self.watch_folders();
        }
        if old.excluded != self.options.excluded || old.taken != self.options.taken {
            self.others = Others::new(&self.options);
        }
        if old.excluded != self.options.excluded {
            // What is no longer left out was never read.
            self.scan_folders(self.used_folders());
        }
        if old.loose != self.options.loose {
            self.take_loose();
        }
        self.show_now();
    }

    fn loose_folder(&self) -> Option<FolderId> {
        let mut folders = self.folders.iter();
        let loose = folders.find(|(_, folder)| folder.row.loose);
        loose.map(|(id, _)| *id)
    }

    /// Has the loose files read that are told of now.
    fn take_loose(&mut self) {
        let Some(loose) = &self.options.loose else {
            return;
        };
        let row = FolderRow {
            loose: true,
            ..FolderRow::new(loose.folder.clone())
        };
        let id = match self.loose_folder() {
            Some(id) => id,
            None if loose.files.is_empty() => return,
            None => FolderId(self.next_id()),
        };
        let is_same = |folder: &FolderEntry| folder.row.path == row.path;
        if !self.folders.get(&id).is_some_and(is_same) {
            self.folders.insert(id, FolderEntry::new(row));
            self.save_folders();
        }
        self.scan_folders([id]);
    }

    /// The ones that are gone, or are somebody else's now. One that was taken
    /// off the list may still be put back.
    fn drop_loose(&mut self) {
        let Some(folder) = self.loose_folder() else {
            return;
        };
        let entries = self.entries.iter();
        let gone = entries.filter(|(_, entry)| {
            entry.row.folder == folder && entry.row.missing && !entry.row.hidden
        });
        for id in gone.map(|(id, _)| *id).collect::<Vec<_>>() {
            self.drop_entry(id);
        }
    }

    pub fn add_folder(&mut self, path: &Path) -> Result<FolderId> {
        let path = paths::tidy(path).map_err(paths::storage)?;
        if path.to_str().is_none() {
            return Err(Error::new(ErrorKind::Refused, "not a name in Unicode"));
        }
        let key = paths::key(&path);
        if self.others.has_place(&key) {
            return Err(Error::new(
                ErrorKind::Refused,
                "songs are kept there by somebody else",
            ));
        }
        let old = self.folders.iter().find(|(_, folder)| folder.key == key);
        let id = match old.map(|(id, folder)| (*id, folder.row.removed)) {
            Some((_, false)) => {
                return Err(Error::new(
                    ErrorKind::Duplicate,
                    "the folder is there already",
                ));
            }
            Some((id, true)) => id,
            None => FolderId(self.next_id()),
        };
        self.folders
            .insert(id, FolderEntry::new(FolderRow::new(path)));
        self.start_folder(id);
        Ok(id)
    }

    fn start_folder(&mut self, id: FolderId) {
        if let Some(folder) = self.folders.get(&id) {
            self.list_folder(&folder.row.path, true);
        }
        self.save_folders();
        self.watch_folders();
        self.scan_folders([id]);
        self.show_now();
    }

    pub fn remove_folder(&mut self, id: FolderId) {
        let Some(folder) = self.folders.get_mut(&id).filter(|f| !f.row.removed) else {
            return;
        };
        folder.row.removed = true;
        let (path, key) = (folder.row.path.clone(), folder.key.clone());
        if mem::take(&mut folder.watched)
            && let Some(watcher) = &mut self.watcher
        {
            let _ = watcher.unwatch(&path);
        }
        self.list_folder(&path, false);
        self.to_scan.retain(|other| *other != id);
        if let Some(scanning) = self.scanning.as_ref().filter(|s| s.folder == id) {
            scanning.stop.store(true, Ordering::Relaxed);
        }
        self.save_folders();
        // Its songs may be in another folder that is around it.
        if let Some(around) = self.innermost(&key) {
            self.scan_folders([around]);
        }
        self.show_now();
    }

    pub fn restore_folder(&mut self, id: FolderId) -> Result<()> {
        let folder = self.folders.get_mut(&id);
        let folder = folder.ok_or_else(|| Error::new(ErrorKind::NotFound, "no such folder"))?;
        folder.row.removed = false;
        self.start_folder(id);
        Ok(())
    }

    /// The folder that a file belongs to.
    fn innermost(&self, key: &str) -> Option<FolderId> {
        let folders = self.folders.iter();
        let around = folders.filter(|(_, f)| f.row.is_used() && paths::is_within(key, &f.key));
        around.max_by_key(|(_, f)| f.key.len()).map(|(id, _)| *id)
    }

    fn watch_folders(&mut self) {
        if !self.options.watch {
            self.watcher = None;
            for folder in self.folders.values_mut() {
                folder.watched = false;
            }
            return;
        }
        if self.watcher.is_none() {
            let to = self.inbox.clone();
            self.watcher = walk::watcher(move |change| {
                let _ = to.send(Message::Changed(change));
            });
        }
        let Some(watcher) = &mut self.watcher else {
            return;
        };
        for folder in self.folders.values_mut() {
            if folder.watched || !folder.row.is_used() || !folder.here {
                continue;
            }
            match watcher.watch(&folder.row.path, RecursiveMode::Recursive) {
                Ok(()) => folder.watched = true,
                Err(error) => log::warn!("a folder is not watched: {error}"),
            }
        }
    }

    /// Asking for a folder on another computer can take long.
    fn look_for_folders(&mut self) {
        if self.looking || !self.options.watch {
            return;
        }
        let folders: Vec<_> = self
            .used_folders()
            .into_iter()
            .chain(self.loose_folder())
            .map(|id| (id, self.folders[&id].row.path.clone()))
            .collect();
        let to = self.inbox.clone();
        let look = move || {
            let here = folders.into_iter().map(|(id, path)| (id, path.is_dir()));
            let _ = to.send(Message::Here(here.collect()));
        };
        let thread = thread::Builder::new().name("lapis folders".into());
        self.looking = thread.spawn(look).is_ok();
    }

    // Scanning.

    pub fn scan_folders(&mut self, folders: impl IntoIterator<Item = FolderId>) {
        for id in folders {
            if !self.to_scan.contains(&id) {
                self.to_scan.push_back(id);
            }
        }
        self.scan_next();
    }

    pub fn scan(&mut self, folder: Option<FolderId>) {
        match folder {
            Some(folder) => self.scan_folders([folder]),
            None => self.scan_folders(self.used_folders()),
        }
        self.show_now();
    }

    pub fn stop_scan(&mut self) {
        self.to_scan.clear();
        if let Some(scanning) = &self.scanning {
            scanning.stop.store(true, Ordering::Relaxed);
        }
    }

    fn scan_next(&mut self) {
        while self.scanning.is_none()
            && let Some(id) = self.to_scan.pop_front()
        {
            self.start_scan(id, What::All);
        }
    }

    fn start_scan(&mut self, id: FolderId, mut what: What) {
        let Some(folder) = self.folders.get(&id).filter(|folder| !folder.row.removed) else {
            return;
        };
        if folder.row.loose {
            let Some(loose) = &self.options.loose else {
                return;
            };
            let files = loose.files.iter();
            what = What::Paths(files.map(|path| (path.to_path_buf(), false)).collect());
        }
        let again = match &mut what {
            What::All => HashSet::new(),
            What::Paths(paths) => self.add_sheets(id, paths),
        };
        let known = |(id, entry): (&FileId, &Entry)| {
            let is_first = self.by_path.get(&entry.key)?.first() == Some(id);
            // The audio of a sheet may have come after it.
            let is_known = is_first && !self.is_bare_sheet(entry) && !again.contains(&entry.key);
            is_known.then(|| (entry.key.clone(), entry.row.stamp()))
        };
        let others = self
            .folders
            .iter()
            .filter(|(other, folder)| **other != id && folder.row.is_used());
        let mut skip = self.others.places.clone();
        skip.extend(others.map(|(_, folder)| folder.key.clone()));
        let stop = Arc::new(AtomicBool::new(false));
        let whole = matches!(what, What::All);
        scan::start(Job {
            folder: id,
            root: folder.row.path.clone(),
            what,
            known: self.entries.iter().filter_map(known).collect(),
            skip: skip.into(),
            stop: stop.clone(),
            to: self.inbox.clone(),
        });
        self.scanning = Some(Scanning {
            folder: id,
            whole,
            stop,
            read: 0,
            found: 0,
        });
        if whole {
            self.touch_scan();
        }
    }

    /// No songs were found in it.
    fn is_bare_sheet(&self, entry: &Entry) -> bool {
        entry.row.content == Content::Sheet
            && self
                .by_path
                .get(&entry.key)
                .is_some_and(|all| all.len() == 1)
    }

    /// Adds the sheets to some changed files that may say something else now:
    /// those that cut one of them, and those whose audio may have come. Returns
    /// the keys of the sheets.
    fn add_sheets(&self, folder: FolderId, paths: &mut Vec<(PathBuf, bool)>) -> HashSet<String> {
        let changed: HashSet<String> = paths.iter().map(|(path, _)| paths::key(path)).collect();
        let is_near = |sheet: &Path| {
            let dir = paths::key(sheet.parent().unwrap_or(sheet));
            changed.iter().any(|key| paths::is_within(key, &dir))
        };
        let mut sheets = HashSet::new();
        for entry in self.entries.values().filter(|e| e.row.folder == folder) {
            let is_cut = entry
                .audio
                .as_ref()
                .is_some_and(|key| changed.contains(key));
            if (is_cut || self.is_bare_sheet(entry) && is_near(&entry.row.path))
                && sheets.insert(entry.key.clone())
                && !changed.contains(&entry.key)
            {
                paths.push((entry.row.path.to_path_buf(), false));
            }
        }
        sheets
    }

    /// Something in the folders changed and has been quiet since.
    fn read_changed(&mut self) {
        self.due = None;
        let mut by_folder: HashMap<FolderId, Vec<_>> = HashMap::new();
        for (path, whole) in mem::take(&mut self.changed) {
            let key = paths::key(&path);
            if !self.others.has_place(&key)
                && let Some(folder) = self.innermost(&key)
            {
                by_folder.entry(folder).or_default().push((path, whole));
            }
        }
        let mut folders = by_folder.into_iter();
        if let Some((folder, paths)) = folders.next() {
            self.start_scan(folder, What::Paths(paths));
        }
        // One after the other.
        for (path, whole) in folders.flat_map(|(_, paths)| paths) {
            self.changed.insert(path, whole);
            self.due = Some((Instant::now(), Instant::now()));
        }
    }

    /// Puts what a file says in the place of what it said before.
    fn take_in(&mut self, folder: FolderId, found: Found) {
        let key = paths::key(&found.path);
        let contents = match found.contents {
            Some(contents) => contents,
            // It is read again along with its audio, once somebody is done with
            // that.
            None if scan::is_sheet(&found.path) && !self.by_path.contains_key(&key) => {
                vec![Content::Sheet]
            }
            None => return,
        };
        let mut old: Vec<FileId> = self.by_path.get(&key).cloned().unwrap_or_default();
        let path: Arc<Path> = found.path.into();
        for (part, content) in contents.into_iter().enumerate() {
            let at = old.iter().position(|id| self.entries[id].row.part == part);
            let before = at.map(|at| old.swap_remove(at));
            let noted = match &content {
                Content::Song { info, .. } => info.note.as_deref().and_then(Note::parse),
                Content::Sheet => None,
            };
            let noted = noted.and_then(|note| note.song());
            let mut row = Row {
                folder,
                path: path.clone(),
                part,
                size: found.stamp.size,
                modified: found.stamp.modified,
                added_at: paths::now(),
                hidden: false,
                missing: false,
                content,
                online: Online::Unknown,
                asked: false,
            };
            let id = match before {
                Some(id) => {
                    let old = &self.entries[&id].row;
                    row.added_at = old.added_at;
                    row.hidden = old.hidden;
                    if same_song(&old.content, &row.content) {
                        row.online = old.online.clone();
                        row.asked = old.asked;
                    }
                    id
                }
                None => {
                    let id = FileId(self.next_id());
                    self.fresh.push(id);
                    id
                }
            };
            let decided = match &row.online {
                Online::Song(song) => song.by == MatchedBy::User,
                Online::Nothing => true,
                Online::Unknown => false,
            };
            if let Some(noted) = noted
                && !decided
            {
                row.online = Online::Song(OnlineSong::noted(noted));
            }
            self.put(id, row);
        }
        // Songs that are no longer in the sheet.
        for id in old {
            self.drop_entry(id);
        }
    }

    fn finish_scan(&mut self, id: FolderId, listing: &Listing) {
        let whole = self.scanning.take().is_some_and(|scanning| scanning.whole);
        if let Some(folder) = self.folders.get_mut(&id) {
            let came = listing.here && !folder.here;
            folder.here = listing.here;
            if !listing.here
                && mem::take(&mut folder.watched)
                && let Some(watcher) = &mut self.watcher
            {
                let _ = watcher.unwatch(&folder.row.path);
            }
            if listing.complete && whole {
                folder.row.scanned_at = Some(paths::now());
                self.save_folders();
            }
            if came {
                self.watch_folders();
            }
        }
        if listing.here && listing.complete {
            self.compare(id, listing);
        }
        self.touch();
        self.scan_next();
        if self.scanning.is_none() {
            self.follow_moved();
            self.drop_loose();
            self.save();
            self.show();
        }
    }

    /// Finds out which files are gone and which came back.
    fn compare(&mut self, folder: FolderId, listing: &Listing) {
        let within = |key: &str, roots: &[String]| {
            // Often there are many, and nearly all of them files.
            roots.iter().any(|root| paths::is_within(key, root))
        };
        // Of the loose ones, these are all there are.
        let is_loose = self.loose_folder() == Some(folder);
        let changes: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| {
                let row = &entry.row;
                if listing.seen.contains(&entry.key) {
                    let same = !row.missing && row.folder == folder;
                    return (!same).then_some((*id, false));
                }
                let gone = row.folder == folder
                    && !row.missing
                    && (is_loose || within(&entry.key, &listing.covered))
                    && !within(&entry.key, &listing.unread);
                gone.then_some((*id, true))
            })
            .collect();
        for (id, missing) in changes {
            self.edit(id, |row| {
                row.missing = missing;
                if !missing {
                    row.folder = folder;
                }
            });
        }
    }

    /// A file that is gone and one just like it that is new are the same, moved
    /// or renamed. It keeps what is known about it.
    fn follow_moved(&mut self) {
        let fresh = mem::take(&mut self.fresh);
        if fresh.is_empty() {
            return;
        }
        let mut gone: HashMap<(Stamp, usize), Vec<FileId>> = HashMap::new();
        for (id, entry) in &self.entries {
            if entry.row.missing {
                let same = (entry.row.stamp(), entry.row.part);
                gone.entry(same).or_default().push(*id);
            }
        }
        for new in fresh {
            let Some(entry) = self.entries.get(&new).filter(|entry| !entry.row.missing) else {
                continue;
            };
            let same = (entry.row.stamp(), entry.row.part);
            // With more than one, nobody can tell which it was.
            let Some([old]) = gone.get(&same).map(Vec::as_slice) else {
                continue;
            };
            let old = *old;
            if !same_song(&self.entries[&old].row.content, &entry.row.content) {
                continue;
            }
            gone.remove(&same);
            let (Some(old_entry), Some(new_entry)) = (self.drop_entry(old), self.drop_entry(new))
            else {
                continue;
            };
            // It lives on.
            self.dead.retain(|id| *id != old);
            let row = Row {
                added_at: old_entry.row.added_at,
                hidden: old_entry.row.hidden,
                online: old_entry.row.online,
                asked: old_entry.row.asked,
                ..new_entry.row
            };
            self.put(old, row);
        }
    }

    // Songs.

    /// Files of songs that can go into the recycle bin. A part of a file
    /// cannot go without the rest.
    pub fn hide(&mut self, ids: &[FileId]) -> Vec<(FileId, PathBuf)> {
        let mut files = Vec::new();
        for id in ids {
            self.edit(*id, |row| {
                row.hidden = true;
                if row.part == 0 {
                    files.push((*id, row.path.to_path_buf()));
                }
            });
        }
        self.show_now();
        files
    }

    pub fn unhide(&mut self, ids: &[FileId]) {
        let mut paths = Vec::new();
        for id in ids {
            self.edit(*id, |row| {
                row.hidden = false;
                paths.push((row.path.to_path_buf(), false));
            });
        }
        // The files may have been away meanwhile.
        self.changed.extend(paths);
        self.due = Some((Instant::now(), Instant::now()));
        self.take_loose();
        self.show_now();
    }

    pub fn file_of(&self, id: FileId) -> Option<PathBuf> {
        let row = &self.entries.get(&id)?.row;
        (row.part == 0).then(|| row.path.to_path_buf())
    }

    pub fn set_online(&mut self, matches: Vec<(FileId, Online)>) {
        for (id, online) in matches {
            self.edit(id, |row| {
                row.asked |= matches!(&online, Online::Song(song) if song.by == MatchedBy::Service);
                row.online = online;
            });
        }
        self.show_now();
    }

    /// What the service said. The user may have decided meanwhile.
    pub fn set_identified(&mut self, answers: Vec<(FileId, Option<OnlineSong>)>) {
        for (id, answer) in answers {
            self.edit(id, |row| {
                row.asked = true;
                if let Some(song) = answer
                    && row.online == Online::Unknown
                {
                    row.online = Online::Song(song);
                }
            });
        }
        self.show_now();
    }

    /// The file of a song is another one now. It has been read already.
    pub fn relocate(
        &mut self,
        id: FileId,
        path: PathBuf,
        stamp: Stamp,
        info: FileInfo,
    ) -> Result<()> {
        let key = paths::key(&path);
        let Some(old) = self.entries.get(&id).filter(|entry| entry.row.part == 0) else {
            return Err(Error::new(ErrorKind::NotFound, "no such song"));
        };
        let row = Row {
            // It can be anywhere, though then nobody watches it.
            folder: self.innermost(&key).unwrap_or(old.row.folder),
            path: path.into(),
            size: stamp.size,
            modified: stamp.modified,
            missing: false,
            hidden: false,
            content: Content::Song { info, cue: None },
            ..old.row.clone()
        };
        // It may have been found there as another song.
        for other in self.by_path.get(&key).cloned().unwrap_or_default() {
            self.drop_entry(other);
        }
        self.drop_entry(id);
        self.dead.retain(|dead| *dead != id);
        self.put(id, row);
        self.show_now();
        Ok(())
    }
}

impl FolderEntry {
    fn new(row: FolderRow) -> Self {
        Self {
            key: paths::key(&row.path),
            row,
            // Until somebody has looked.
            here: true,
            watched: false,
        }
    }
}

fn listed(song: &LocalSong) -> bool {
    !matches!(song.state, FileState::Unplayable(_))
}

/// Whether a changed file still has the song that it had.
fn same_song(a: &Content, b: &Content) -> bool {
    match (a, b) {
        (Content::Song { info: a, .. }, Content::Song { info: b, .. }) => {
            let (from, to) = (
                a.duration.unwrap_or_default(),
                b.duration.unwrap_or_default(),
            );
            a.tags.title == b.tags.title
                && a.tags.artists == b.tags.artists
                && from.abs_diff(to) <= SAME_LENGTH
        }
        (Content::Sheet, Content::Sheet) => true,
        _ => false,
    }
}

fn shown(
    id: FileId,
    row: &Row,
    info: &FileInfo,
    cue: Option<&(Arc<Path>, CuePart, u64)>,
) -> LocalSong {
    let path = cue.map_or(&row.path, |(audio, ..)| audio).clone();
    let unnamed = info.tags.title.is_empty() && info.tags.artists.is_empty();
    let title = match &*info.tags.title {
        "" => path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        _ => info.tags.title.clone(),
    };
    let tags = Tags {
        title,
        ..info.tags.clone()
    };
    LocalSong {
        id,
        folder: row.folder,
        cue: cue.map(|(_, part, _)| part.clone()),
        unnamed,
        duration: info.duration,
        bitrate: info.bitrate,
        quality: info.quality(),
        gain: info.gain,
        peak: info.peak,
        size: cue.map_or(row.size, |(.., size)| *size),
        format: info.format,
        sealed: info.sealed,
        added_at: row.added_at,
        state: FileState::Here,
        online: row.online.clone(),
        asked: row.asked,
        tags,
        path,
    }
}
