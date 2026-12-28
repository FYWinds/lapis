//! Loudness of local files. Hardly any file contains this information itself.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs, io,
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use async_channel::{Receiver, Sender};
use futures_lite::future::block_on;
use lapis_audio::{ByteSource, Loudness, Measured, Measurement, Part};
use lapis_store::{
    Database, Schema,
    rusqlite::{self, Connection, params},
};
use windows_sys::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END,
    THREAD_PRIORITY_BELOW_NORMAL,
};

use crate::{ncm::AudioFile, paths, walk::Stamp};

/// The table of [`Meter`]. Files without a loudness could not be measured. The
/// course has one byte per tenth of a second; see [`packed`].
pub const SCHEMA: Schema = Schema {
    name: "loudness",
    steps: &[
        |file| {
            file.execute_batch(
                "CREATE TABLE loudness (
                    path TEXT NOT NULL PRIMARY KEY,
                    size INTEGER NOT NULL,
                    modified INTEGER NOT NULL,
                    method INTEGER NOT NULL,
                    integrated REAL,
                    peak REAL,
                    true_peak REAL,
                    course BLOB
                )",
            )
        },
        // HE-AAC could not be decoded before.
        |file| file.execute_batch("DELETE FROM loudness WHERE integrated IS NULL"),
    ],
};

/// Increase this when files would get different values than before, so that all
/// are measured again. If only files that could not be measured before are
/// affected, delete those in a new step of [`SCHEMA`] instead.
const METHOD: u32 = 1;

/// The list of files changes often during a folder scan. It is processed at most
/// this often.
const SETTLE: Duration = Duration::from_secs(2);

/// The loudness of a file, as far as it is known.
pub enum Known {
    /// `None` if it cannot be determined.
    Loudness(Option<Loudness>),
    /// The file is being measured with priority. The channel closes without a
    /// value if the loudness cannot be determined.
    Soon(Receiver<Loudness>),
}

/// Measures files one at a time while the computer is idle and saves the results.
/// Files that are about to be played have priority.
///
/// There is no notification when a file is done. Players ask for the loudness of
/// the file they play.
pub struct Meter {
    shared: Arc<Shared>,
    database: Database,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// Whether the saved records have been loaded.
    loaded: bool,
    closed: bool,
    /// Keyed by [`paths::key`].
    known: HashMap<String, Entry>,
    /// Requests with priority, the most urgent one last.
    urgent: Vec<Request>,
    /// A new list of files that the thread has not processed yet.
    files: Option<Vec<Arc<Path>>>,
    /// Files whose audio is the same although their stamp has changed, with the
    /// old and the new stamp. A measurement that began before still has the old
    /// one.
    restamped: HashMap<String, (Stamp, Stamp)>,
}

#[derive(Clone, Copy)]
struct Entry {
    stamp: Stamp,
    method: u32,
    loudness: Option<Loudness>,
}

impl Entry {
    fn is_final(&self) -> bool {
        self.method == METHOD
    }
}

struct Request {
    what: What,
    answer: Sender<Loudness>,
}

enum What {
    File(Arc<Path>),
    Source(Arc<dyn ByteSource>),
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state());
        self.changed.notify_all();
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Meter {
    /// `database` must be opened with [`SCHEMA`].
    pub fn open(database: Database) -> Self {
        Self::build(database, SETTLE)
    }

    fn build(database: Database, settle: Duration) -> Self {
        let shared = Arc::new(Shared::default());
        let worker = Worker {
            shared: shared.clone(),
            database: database.clone(),
            settle,
            queue: VecDeque::new(),
            looked: None,
            is_background: false,
        };
        let thread = thread::Builder::new()
            .name("lapis loudness".into())
            .spawn(move || worker.run())
            .expect("failed to spawn a thread");
        Self {
            shared,
            database,
            thread: Some(thread),
        }
    }

    /// Sets the list of all files to measure, including those that are currently
    /// unavailable. Records of other files are deleted. Call this whenever a file
    /// may have changed.
    pub fn set_files(&self, files: Vec<Arc<Path>>) {
        self.shared.change(|state| state.files = Some(files));
    }

    /// Returns the loudness of a file that is about to be played. Reads from disk
    /// and blocks the caller.
    pub fn loudness(&self, path: &Path) -> Known {
        let Ok(stamp) = stamp(path) else {
            return Known::Loudness(None);
        };
        let mut state = self.shared.state();
        while !state.loaded {
            state = self.shared.wait(state);
        }
        match state.known.get(&paths::key(path)) {
            Some(entry)
                if entry.stamp == stamp && (entry.is_final() || entry.loudness.is_some()) =>
            {
                Known::Loudness(entry.loudness)
            }
            _ => {
                drop(state);
                Known::Soon(self.ask(What::File(path.into())))
            }
        }
    }

    /// Returns the loudness of a file if it was measured already, or minus
    /// infinity if that found no sound. Uses the saved records without checking
    /// the file.
    pub fn known(&self, path: &Path) -> Option<Loudness> {
        let state = self.shared.state();
        let entry = state.known.get(&paths::key(path))?;
        let silence = Loudness {
            integrated: f32::NEG_INFINITY,
            peak: Some(0.0),
        };
        entry.loudness.or(entry.is_final().then_some(silence))
    }

    /// Keeps the loudness of a file that is about to be replaced with a copy with
    /// the same audio. If that fails, call this again with the stamps swapped.
    pub(crate) fn keep(&self, path: &Path, old: Stamp, new: Stamp) {
        if old == new {
            return;
        }
        let key = paths::key(path);
        self.shared.change(|state| {
            if let Some(entry) = state.known.get_mut(&key).filter(|it| it.stamp == old) {
                entry.stamp = new;
            }
            state.restamped.insert(key.clone(), (old, new));
        });
        drop(self.database.run(move |file| restamp(file, &key, old, new)));
    }

    /// Measures audio that is being played and is not a file of the user. All of
    /// its bytes must be available. Stops when the receiver is dropped. The
    /// channel closes without a value if the loudness cannot be determined.
    pub fn measure(&self, source: Arc<dyn ByteSource>) -> Receiver<Loudness> {
        self.ask(What::Source(source))
    }

    fn ask(&self, what: What) -> Receiver<Loudness> {
        let (answer, answered) = async_channel::bounded(1);
        self.shared
            .change(|state| state.urgent.push(Request { what, answer }));
        answered
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.shared.change(|state| {
            state.closed = true;
            state.urgent.clear();
        });
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    shared: Arc<Shared>,
    database: Database,
    settle: Duration,
    queue: VecDeque<Arc<Path>>,
    /// When the list of files was processed last.
    looked: Option<Instant>,
    is_background: bool,
}

enum Task {
    Urgent(Request),
    Files(Vec<Arc<Path>>),
    File(Arc<Path>),
}

/// The result of measuring a file.
enum Outcome {
    Done(Option<Loudness>),
    Stopped,
}

impl Worker {
    fn run(mut self) {
        set_priority(THREAD_PRIORITY_BELOW_NORMAL);
        // If the database is lost while this runs, everything is measured again
        // after the next start.
        let known = block_on(self.database.run(|file| load(file))).unwrap_or_default();
        self.shared.change(|state| {
            state.known = known;
            state.loaded = true;
        });
        while let Some(task) = self.next() {
            self.go_to_background(!matches!(task, Task::Urgent(_)));
            match task {
                Task::Urgent(request) => self.answer(&request),
                Task::Files(files) => self.take(files),
                Task::File(path) => {
                    let shared = self.shared.clone();
                    let go_on = move || {
                        let state = shared.state();
                        !state.closed && state.urgent.is_empty()
                    };
                    if matches!(self.measure_file(&path, go_on), Outcome::Stopped) {
                        self.queue.push_front(path);
                    }
                }
            }
        }
    }

    /// Waits for the next task. Returns `None` when the meter is closed.
    fn next(&mut self) -> Option<Task> {
        let mut state = self.shared.state();
        loop {
            if state.closed {
                return None;
            }
            if let Some(request) = state.urgent.pop() {
                return Some(Task::Urgent(request));
            }
            let due = self.looked.map(|looked| looked + self.settle);
            let wait = due.map(|due| due.saturating_duration_since(Instant::now()));
            let wait = wait.filter(|wait| !wait.is_zero());
            if wait.is_none()
                && let Some(files) = state.files.take()
            {
                self.looked = Some(Instant::now());
                return Some(Task::Files(files));
            }
            if let Some(path) = self.queue.pop_front() {
                return Some(Task::File(path));
            }
            state = match wait {
                Some(wait) if state.files.is_some() => {
                    let changed = &self.shared.changed;
                    let woken = changed.wait_timeout(state, wait);
                    woken.unwrap_or_else(PoisonError::into_inner).0
                }
                _ => self.shared.wait(state),
            };
        }
    }

    fn take(&mut self, files: Vec<Arc<Path>>) {
        // Several songs can share one file.
        let mut keys = HashSet::new();
        self.queue = files
            .into_iter()
            .filter(|path| keys.insert(paths::key(path)))
            .collect();
        let mut gone = Vec::new();
        self.shared.change(|state| {
            state.known.retain(|key, _| {
                let stays = keys.contains(key);
                if !stays {
                    gone.push(key.clone());
                }
                stays
            });
        });
        if !gone.is_empty() {
            drop(self.database.run(move |file| forget(file, &gone)));
        }
    }

    fn answer(&self, request: &Request) {
        let outcome = match &request.what {
            What::File(path) => {
                let shared = self.shared.clone();
                self.measure_file(path, move || !shared.state().closed)
            }
            What::Source(source) => {
                let go_on = || !request.answer.is_closed() && !self.shared.state().closed;
                match lapis_audio::measure(source.clone(), Part::default(), go_on) {
                    Ok(Measured::Sound(sound)) => Outcome::Done(Some(loudness(&sound))),
                    Ok(Measured::Nothing) => Outcome::Done(None),
                    Ok(Measured::Stopped) => Outcome::Stopped,
                    Err(error) => {
                        log::warn!("the current track could not be measured: {error}");
                        Outcome::Done(None)
                    }
                }
            }
        };
        if let Outcome::Done(Some(loudness)) = outcome {
            // Fails if the receiver was dropped.
            let _ = request.answer.try_send(loudness);
        }
    }

    /// Measures a file unless its loudness is already known.
    fn measure_file(&self, path: &Arc<Path>, go_on: impl FnMut() -> bool) -> Outcome {
        // Taken before reading, so that a change in the meantime is noticed later.
        let Ok(stamp) = stamp(path) else {
            return Outcome::Done(None);
        };
        let key = paths::key(path);
        let known = self.shared.state().known.get(&key).copied();
        if let Some(entry) = known.filter(|entry| entry.stamp == stamp && entry.is_final()) {
            return Outcome::Done(entry.loudness);
        }
        let measured = match AudioFile::open(path) {
            Ok(file) => lapis_audio::measure(Arc::new(file), Part::default(), go_on),
            Err(error) => Err(error.into()),
        };
        let sound = match measured {
            Ok(Measured::Sound(sound)) => Some(sound),
            Ok(Measured::Nothing) => None,
            Ok(Measured::Stopped) => return Outcome::Stopped,
            // The file may be readable later, so nothing is saved.
            Err(lapis_audio::Error::Source(error))
                if error.kind() != io::ErrorKind::InvalidData =>
            {
                log::warn!("a file could not be read to measure its loudness: {error}");
                return Outcome::Done(None);
            }
            Err(error) => {
                log::info!("the loudness of a file could not be measured: {error}");
                None
            }
        };
        let mut entry = Entry {
            stamp,
            method: METHOD,
            loudness: sound.as_ref().map(loudness),
        };
        self.shared.change(|state| {
            if let Some((_, new)) = state.restamped.get(&key).filter(|(old, _)| *old == stamp) {
                entry.stamp = *new;
            }
            state.known.insert(key.clone(), entry);
        });
        drop(
            self.database
                .run(move |file| save(file, &key, entry.stamp, sound)),
        );
        Outcome::Done(entry.loudness)
    }

    /// In background mode, other programs have priority for the CPU and the disk.
    fn go_to_background(&mut self, is_background: bool) {
        if self.is_background != is_background {
            self.is_background = is_background;
            set_priority(match is_background {
                true => THREAD_MODE_BACKGROUND_BEGIN,
                false => THREAD_MODE_BACKGROUND_END,
            });
        }
    }
}

fn stamp(path: &Path) -> io::Result<Stamp> {
    Ok(Stamp::of(&fs::metadata(path)?))
}

fn set_priority(priority: i32) {
    // SAFETY: the call only affects the current thread and takes a number.
    if unsafe { SetThreadPriority(GetCurrentThread(), priority) } == 0 {
        log::warn!(
            "the thread priority could not be set: {}",
            io::Error::last_os_error()
        );
    }
}

fn loudness(sound: &Measurement) -> Loudness {
    Loudness {
        integrated: sound.integrated,
        peak: Some(sound.peak),
    }
}

/// Packs each value into a byte. Zero is silence. Values from 1 are steps of
/// 0.3 LU above -70 LUFS, the threshold below which sound is ignored.
fn packed(course: &[f32]) -> Vec<u8> {
    let pack = |loudness: &f32| match (loudness + 70.0) / 0.3 {
        above if above >= 0.0 => (above.round() + 1.0).min(255.0) as u8,
        _ => 0,
    };
    course.iter().map(pack).collect()
}

fn load(file: &Connection) -> rusqlite::Result<HashMap<String, Entry>> {
    let mut all =
        file.prepare("SELECT path, size, modified, method, integrated, peak FROM loudness")?;
    let rows = all.query_map([], |row| {
        let peak = row.get(5)?;
        let loudness = |integrated| Loudness { integrated, peak };
        let entry = Entry {
            stamp: Stamp {
                size: row.get::<_, i64>(1)? as u64,
                modified: row.get(2)?,
            },
            method: row.get(3)?,
            loudness: row.get::<_, Option<f32>>(4)?.map(loudness),
        };
        Ok((row.get(0)?, entry))
    })?;
    rows.collect()
}

fn save(
    file: &Connection,
    key: &str,
    stamp: Stamp,
    sound: Option<Measurement>,
) -> rusqlite::Result<()> {
    let sound = sound.as_ref();
    file.prepare_cached("REPLACE INTO loudness VALUES (?, ?, ?, ?, ?, ?, ?, ?)")?
        .execute(params![
            key,
            stamp.size as i64,
            stamp.modified,
            METHOD,
            sound.map(|sound| sound.integrated),
            sound.map(|sound| sound.peak),
            sound.map(|sound| sound.true_peak),
            sound.map(|sound| packed(&sound.course)),
        ])?;
    Ok(())
}

fn restamp(file: &Connection, key: &str, old: Stamp, new: Stamp) -> rusqlite::Result<()> {
    file.prepare_cached(
        "UPDATE loudness SET size = ?, modified = ?
         WHERE path = ? AND size = ? AND modified = ?",
    )?
    .execute(params![
        new.size as i64,
        new.modified,
        key,
        old.size as i64,
        old.modified,
    ])?;
    Ok(())
}

fn forget(file: &mut Connection, keys: &[String]) -> rusqlite::Result<()> {
    let change = file.transaction()?;
    for key in keys {
        change
            .prepare_cached("DELETE FROM loudness WHERE path = ?")?
            .execute([key])?;
    }
    change.commit()
}

#[cfg(test)]
mod tests;
