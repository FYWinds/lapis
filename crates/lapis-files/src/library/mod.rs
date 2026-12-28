//! The user's own music, from the folders they chose.

mod core;
mod scan;
mod song;
mod state;
#[cfg(test)]
mod tests;

use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use async_io::Timer;
use blocking::unblock;
use lapis_disk::Watch;
use lapis_model::{
    Answer, Catalog, Error, ErrorKind, FileId, FolderId, LyricSheet, Quality, Result, SongId,
};
use lapis_store::{
    Database, Opened, Preferences, Schema,
    rusqlite::{self, Connection},
};

pub use song::{CuePart, FileState, LocalSong, MatchedBy, Online, OnlineSong};
pub use state::{Folder, Group, LibraryState, Scan, Songs, find_groups};

pub(crate) use scan::is_listed;

use self::core::{Core, Message};
use crate::{
    ncm::AudioFile,
    paths, records,
    signal::Shown,
    tags,
    walk::{LOOK, SETTLE, Stamp},
};

/// The tables of [`Library`].
pub const SCHEMA: Schema = Schema {
    name: "library",
    steps: &[
        |file| {
            file.execute_batch(
                "CREATE TABLE library_folders (
                    id INTEGER NOT NULL PRIMARY KEY,
                    record TEXT NOT NULL
                );
                CREATE TABLE library_files (
                    id INTEGER NOT NULL PRIMARY KEY,
                    record TEXT NOT NULL
                );
                CREATE TABLE library_ids (id INTEGER NOT NULL);",
            )
        },
        |file| records::without_zeros(file, "library_files"),
        |file| read_again(file, "'ogg', 'm4a'"),
        // HE-AAC could not be decoded before.
        |file| read_again(file, "'aac', 'm4a'"),
    ],
};

/// Causes files of these formats that were unsupported before to be read again.
fn read_again(file: &Connection, formats: &str) -> rusqlite::Result<()> {
    file.execute_batch(&format!(
        r#"WITH parsed AS (
            SELECT id, CASE WHEN json_valid(record) THEN record END AS record
            FROM library_files
        ), found AS (
            SELECT record ->> '$.path' AS path FROM parsed
            WHERE record ->> '$.content.Song.info.problem' = 'unsupported'
                AND record ->> '$.content.Song.info.format' IN ({formats})
        )
        UPDATE library_files SET record = json_set(record, '$.modified', 0)
        WHERE id IN (
            SELECT id FROM parsed
            WHERE record ->> '$.path' IN (SELECT path FROM found)
        )"#
    ))
}

/// Number of songs per identification request.
const BATCH: usize = 50;
/// Number of consecutive failed requests after which identification stops.
const FAILURES: u32 = 3;

/// Delays, which are shorter in tests.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// How long files must stay unchanged before they are read.
    settle: Duration,
    /// How often the lists are updated during a scan.
    show: Duration,
    /// How often to check whether folders appeared or disappeared.
    look: Duration,
    /// Delay between identification requests.
    gap: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            settle: SETTLE,
            show: Duration::from_millis(250),
            look: LOOK,
            gap: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryOptions {
    /// Shorter files are left out. Zero includes all files.
    pub min_duration: Duration,
    /// Whether to watch the folders for changes. Otherwise, changes appear after
    /// the next scan.
    pub watch: bool,
    /// Folders that are managed elsewhere, such as the download folder.
    pub excluded: Vec<PathBuf>,
    /// Files that are managed elsewhere, in any folder.
    pub taken: Vec<Arc<Path>>,
    /// Files in an excluded folder that still belong to the library. While this is
    /// `None`, the files from the last time are used.
    pub loose: Option<Loose>,
}

/// See [`LibraryOptions::loose`]. The library does not search for these files
/// itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    /// Contains all of the files. Not included in [`LibraryState::folders`].
    pub folder: PathBuf,
    pub files: Arc<[Arc<Path>]>,
}

impl Default for LibraryOptions {
    fn default() -> Self {
        Self {
            min_duration: Duration::from_secs(30),
            watch: true,
            excluded: Vec::new(),
            taken: Vec::new(),
            loose: None,
        }
    }
}

/// A song opened for playback.
pub struct LocalSound {
    pub file: AudioFile,
    pub path: Arc<Path>,
    /// Where the song starts and ends in the file. Without `end`, it lasts until
    /// the end of the file.
    pub start: Duration,
    pub end: Option<Duration>,
    /// Its id in the catalog of the service, if known.
    pub online: Option<SongId>,
    /// The duration of the song, even if the file is longer.
    pub duration: Option<Duration>,
    /// Bits per second. Zero if unknown.
    pub bitrate: u32,
    pub quality: Quality,
    /// Loudness correction in dB, and the peak sample value, as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
}

/// Finds the songs in the chosen folders and keeps the lists up to date.
///
/// All methods return immediately and their work happens in the background,
/// whether or not the answer is awaited. [`Library::watch`] reports when the
/// state changes.
pub struct Library {
    shown: Arc<Shown<LibraryState>>,
    gap: Duration,
    inbox: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Library {
    /// `database` must be opened with [`SCHEMA`]. The list of folders is stored in
    /// `preferences`, so it survives the loss of the database. Starts by scanning
    /// all folders for changes.
    pub fn open(
        database: Database,
        preferences: Arc<Preferences>,
        options: LibraryOptions,
    ) -> Self {
        Self::build(database, preferences, options, Pace::default())
    }

    fn build(
        database: Database,
        preferences: Arc<Preferences>,
        options: LibraryOptions,
        pace: Pace,
    ) -> Self {
        let shown = Arc::new(Shown::new(LibraryState {
            loaded: false,
            opened: Opened::AsLeft,
            loose: None,
            folders: Arc::default(),
            songs: Arc::default(),
            scan: None,
        }));
        let (inbox, messages) = mpsc::channel();
        let core = Core::new(
            database,
            preferences,
            shown.clone(),
            options,
            pace,
            inbox.clone(),
        );
        let thread = thread::Builder::new()
            .name("lapis library".into())
            .spawn(move || core.run(&messages))
            .expect("failed to spawn a thread");
        Self {
            shown,
            gap: pace.gap,
            inbox,
            thread: Some(thread),
        }
    }

    pub fn state(&self) -> Arc<LibraryState> {
        self.shown.get()
    }

    /// Notifies about changes to the state from now on.
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    pub fn set_options(&self, options: LibraryOptions) {
        self.tell(move |core| core.set_options(options));
    }

    // Folders.

    /// Fails with [`Duplicate`](ErrorKind::Duplicate) if the folder was already
    /// added, and with [`Refused`](ErrorKind::Refused) if it is in an excluded
    /// place. If one folder contains another, its songs belong to the inner one.
    pub fn add_folder(&self, path: impl Into<PathBuf>) -> Answer<FolderId> {
        let path = path.into();
        self.ask(move |core| core.add_folder(&path))
    }

    /// Removes a folder from the library. No files are changed.
    pub fn remove_folder(&self, folder: FolderId) {
        self.tell(move |core| core.remove_folder(folder));
    }

    /// Restores a removed folder with everything that was known about it. Works
    /// until the next start.
    pub fn restore_folder(&self, folder: FolderId) -> Answer<()> {
        self.ask(move |core| core.restore_folder(folder))
    }

    /// Scans a folder for changes, or all folders if `folder` is `None`.
    pub fn scan(&self, folder: Option<FolderId>) {
        self.tell(move |core| core.scan(folder));
    }

    /// Stops scanning. Songs that were already found are kept.
    pub fn stop_scan(&self) {
        self.tell(Core::stop_scan);
    }

    // Songs.

    /// Removes songs from the lists. Scans do not bring them back. With `recycle`,
    /// their files are moved to the recycle bin, except files that contain several
    /// songs. Returns the songs whose files could not be recycled, which stay on
    /// the lists.
    pub fn remove(&self, songs: Vec<FileId>, recycle: bool) -> Answer<Vec<(FileId, Error)>> {
        let hidden = self.ask(move |core| Ok(core.hide(&songs)));
        let inbox = self.inbox.clone();
        let work = async move {
            let files = hidden.await?;
            if !recycle {
                return Ok(Vec::new());
            }
            let kept = unblock(move || paths::recycle(files)).await;
            let back: Vec<_> = kept.iter().map(|(id, _)| *id).collect();
            if !back.is_empty() {
                let _ = inbox.send(Message::Do(Box::new(move |core| core.unhide(&back))));
            }
            Ok(kept)
        };
        run(work)
    }

    /// Undoes [`Library::remove`] and restores the files from the recycle bin.
    /// Returns the ones that could not be restored, which are then listed as
    /// missing.
    pub fn restore(&self, songs: Vec<FileId>) -> Answer<Vec<(FileId, Error)>> {
        let ids = songs.clone();
        let files = self.ask(move |core| {
            let files = ids.iter().filter_map(|id| Some((*id, core.file_of(*id)?)));
            Ok(files.collect::<Vec<_>>())
        });
        let inbox = self.inbox.clone();
        run(async move {
            let files = files.await?;
            let failed = unblock(move || paths::unrecycle(files)).await;
            let _ = inbox.send(Message::Do(Box::new(move |core| core.unhide(&songs))));
            Ok(failed)
        })
    }

    /// Sets the new location of a missing file.
    pub fn relocate(&self, song: FileId, path: impl Into<PathBuf>) -> Answer<()> {
        let path = path.into();
        let inbox = self.inbox.clone();
        run(async move {
            let (path, stamp, info) = unblock(move || {
                let path = paths::tidy(&path)?;
                let meta = fs::metadata(&path)?;
                let stamp = Stamp::of(&meta);
                let info = tags::read(&path)?;
                Ok::<_, std::io::Error>((path, stamp, info))
            })
            .await
            .map_err(paths::storage)?;
            ask(&inbox, move |core| core.relocate(song, path, stamp, info)).await
        })
    }

    /// Opens a song for playback. Fails with [`NotFound`](ErrorKind::NotFound) if
    /// the file does not exist.
    pub fn sound(&self, song: FileId) -> Answer<LocalSound> {
        let song = self.state().songs.get(song).cloned();
        Box::pin(async move {
            let song = song.ok_or_else(|| Error::new(ErrorKind::NotFound, "no such song"))?;
            let path = song.path.clone();
            let file = unblock(move || AudioFile::open(&path)).await;
            let file = file.map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => Error::new(ErrorKind::NotFound, error.to_string()),
                _ => paths::storage(error),
            })?;
            let (start, end) = match &song.cue {
                Some(cue) => (cue.start, cue.end),
                None => (Duration::ZERO, None),
            };
            Ok(LocalSound {
                file,
                path: song.path.clone(),
                start,
                end,
                online: song.online.song().map(|online| online.id),
                duration: song.duration,
                bitrate: song.bitrate,
                quality: song.quality,
                gain: song.gain,
                peak: song.peak,
            })
        })
    }

    /// Loads the picture for [`Artwork::File`](lapis_model::Artwork::File).
    pub fn cover(&self, song: FileId) -> Answer<Option<Vec<u8>>> {
        match self.state().songs.get(song) {
            Some(song) => song.cover(),
            None => Box::pin(async { Ok(None) }),
        }
    }

    /// Returns the lyrics from a file next to a song.
    pub fn lyrics(&self, song: FileId) -> Answer<Option<LyricSheet>> {
        match self.state().songs.get(song) {
            Some(song) => song.lyrics(),
            None => Box::pin(async { Ok(None) }),
        }
    }

    /// Returns the lyrics from the tags of a file.
    pub fn embedded_lyrics(&self, song: FileId) -> Answer<Option<LyricSheet>> {
        match self.state().songs.get(song) {
            Some(song) => song.embedded_lyrics(),
            None => Box::pin(async { Ok(None) }),
        }
    }

    // Matching songs with the catalog.

    /// Applies matches chosen by the user. Pass the old values to undo this.
    pub fn set_online(&self, matches: Vec<(FileId, Online)>) {
        self.tell(move |core| core.set_online(matches));
    }

    /// Asks the service to identify songs, a few at a time. The results appear in
    /// the state as they arrive. Returns how many songs were recognized. Dropping
    /// the answer cancels the remaining requests. Stops with an error if several
    /// requests in a row fail.
    ///
    /// Skips songs that were already matched by the user or by their files.
    pub fn identify(&self, catalog: Arc<dyn Catalog>, songs: &[Arc<LocalSong>]) -> Answer<usize> {
        let unknown = songs.iter().filter(|song| song.online == Online::Unknown);
        let songs: Vec<_> = unknown.map(|song| (song.id, song.file_tags())).collect();
        let (inbox, gap) = (self.inbox.clone(), self.gap);
        Box::pin(async move {
            let (mut known, mut failed, mut in_a_row) = (0, None, 0);
            for (batch, songs) in songs.chunks(BATCH).enumerate() {
                if batch > 0 {
                    Timer::after(gap).await;
                }
                let tags = songs.iter().map(|(_, tags)| tags.clone()).collect();
                let found = match catalog.identify(tags).await {
                    Ok(found) => found,
                    // The error may only concern these songs.
                    Err(error) if matches!(error.kind, ErrorKind::Server | ErrorKind::Protocol) => {
                        in_a_row += 1;
                        if in_a_row == FAILURES {
                            return Err(error);
                        }
                        failed = Some(error);
                        continue;
                    }
                    Err(error) => return Err(error),
                };
                in_a_row = 0;
                let ids = songs.iter().map(|(id, _)| *id);
                let answers: Vec<_> = ids
                    .zip(found)
                    .map(|(id, song)| (id, song.map(|s| OnlineSong::new(&s, MatchedBy::Service))))
                    .collect();
                known += answers.iter().filter(|(_, song)| song.is_some()).count();
                let _ = inbox.send(Message::Do(Box::new(|core| core.set_identified(answers))));
            }
            match failed {
                Some(error) if known == 0 => Err(error),
                _ => Ok(known),
            }
        })
    }

    fn tell(&self, work: impl FnOnce(&mut Core) + Send + 'static) {
        let _ = self.inbox.send(Message::Do(Box::new(work)));
    }

    fn ask<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Core) -> Result<T> + Send + 'static,
    ) -> Answer<T> {
        ask(&self.inbox, work)
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        self.tell(Core::close);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.shown.close();
    }
}

fn ask<T: Send + 'static>(
    inbox: &Sender<Message>,
    work: impl FnOnce(&mut Core) -> Result<T> + Send + 'static,
) -> Answer<T> {
    let (sender, answer) = async_channel::bounded(1);
    let work = move |core: &mut Core| {
        let _ = sender.try_send(work(core));
    };
    let _ = inbox.send(Message::Do(Box::new(work)));
    Box::pin(async move {
        let answer = answer.recv().await;
        answer.unwrap_or_else(|_| Err(paths::storage("the library is closed")))
    })
}

/// Runs work in the background, whether or not the answer is awaited.
fn run<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Answer<T> {
    let (sender, answer) = async_channel::bounded(1);
    unblock(move || {
        let _ = sender.try_send(futures_lite::future::block_on(work));
    })
    .detach();
    Box::pin(async move {
        let answer = answer.recv().await;
        answer.unwrap_or_else(|_| Err(paths::storage("the work was cancelled")))
    })
}
