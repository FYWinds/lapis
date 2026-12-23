//! The user's own music: what is in the folders they chose.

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
        // HE-AAC.
        |file| read_again(file, "'aac', 'm4a'"),
    ],
};

/// For files of these formats that did not play before, and do now.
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

/// How many songs the service is asked about at once.
const BATCH: usize = 50;
/// Answers that fail in a row before it is left alone.
const FAILURES: u32 = 3;

/// Waiting times, shorter in tests.
#[derive(Debug, Clone, Copy)]
struct Pace {
    /// How long files have to be left alone before they are read.
    settle: Duration,
    /// How often the lists are renewed while songs are found.
    show: Duration,
    /// How often to look whether folders came or went.
    look: Duration,
    /// Until the service is asked about more songs.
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
    /// Files that play for less are left out. Zero takes all of them.
    pub min_duration: Duration,
    /// Follow changes in the folders as they happen. Otherwise they show after
    /// the next scan.
    pub watch: bool,
    /// Places that belong to somebody else, like the folder of the downloads.
    pub excluded: Vec<PathBuf>,
    /// Files that do, wherever they are.
    pub taken: Vec<Arc<Path>>,
    /// Files in an excluded place that are the library's all the same. `None`
    /// as long as nobody knows: then they are the ones of the last time.
    pub loose: Option<Loose>,
}

/// See [`LibraryOptions::loose`]. Whoever tells of them looks for them, too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loose {
    /// All of them are in here. It is not one of the [`LibraryState::folders`].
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

/// A song that is about to be played.
pub struct LocalSound {
    pub file: AudioFile,
    pub path: Arc<Path>,
    /// The song is only this part of the file. Without an end it goes on until
    /// that of the file.
    pub start: Duration,
    pub end: Option<Duration>,
    /// Its number in the service's catalogue, if that is known.
    pub online: Option<SongId>,
    /// Of the song.
    pub duration: Option<Duration>,
    /// Bits per second; zero when unknown.
    pub bitrate: u32,
    pub quality: Quality,
    /// Loudness correction in dB, and the loudest sample; as in
    /// [`Media`](lapis_model::Media).
    pub gain: Option<f32>,
    pub peak: Option<f32>,
}

/// Finds the songs in some folders and keeps up with them.
///
/// All calls return at once, and what they ask for happens in the background,
/// whether or not anybody waits for the answer. [`Library::watch`] tells when
/// something came of it.
pub struct Library {
    shown: Arc<Shown<LibraryState>>,
    gap: Duration,
    inbox: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl Library {
    /// `database` has to be opened with [`SCHEMA`]. Which folders there are is
    /// in the `preferences`, which are changed from here, so it is known even
    /// if the database is lost. Looks for changes in all of them right away.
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
            .expect("a thread");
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

    /// Tells about changes of the state from now on.
    pub fn watch(&self) -> Watch {
        self.shown.watch()
    }

    pub fn set_options(&self, options: LibraryOptions) {
        self.tell(move |core| core.set_options(options));
    }

    // Folders.

    /// Fails with [`Duplicate`](ErrorKind::Duplicate) if it is there already,
    /// and with [`Refused`](ErrorKind::Refused) in an excluded place. In one
    /// that is inside another, the songs belong to the inner one.
    pub fn add_folder(&self, path: impl Into<PathBuf>) -> Answer<FolderId> {
        let path = path.into();
        self.ask(move |core| core.add_folder(&path))
    }

    /// Only leaves it alone from now on; no file is touched.
    pub fn remove_folder(&self, folder: FolderId) {
        self.tell(move |core| core.remove_folder(folder));
    }

    /// Takes it back, with everything that was known. Works until the next
    /// start.
    pub fn restore_folder(&self, folder: FolderId) -> Answer<()> {
        self.ask(move |core| core.restore_folder(folder))
    }

    /// Looks for changes, in all folders if none is named.
    pub fn scan(&self, folder: Option<FolderId>) {
        self.tell(move |core| core.scan(folder));
    }

    /// What was found stays.
    pub fn stop_scan(&self) {
        self.tell(Core::stop_scan);
    }

    // Songs.

    /// Takes songs off the lists; no scan brings them back. With `recycle`
    /// their files go into the recycle bin, except for those that hold several
    /// songs. Answers with the ones that could not go, which are still on the
    /// lists.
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

    /// Takes back [`Library::remove`]. The files come out of the recycle bin.
    /// Answers with the ones that did not, whose songs are missing then.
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

    /// The user found the file of a song that was missing.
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

    /// Everything it takes to play a song. Fails with
    /// [`NotFound`](ErrorKind::NotFound) if it is not there.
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

    /// For [`Artwork::File`](lapis_model::Artwork::File).
    pub fn cover(&self, song: FileId) -> Answer<Option<Vec<u8>>> {
        match self.state().songs.get(song) {
            Some(song) => song.cover(),
            None => Box::pin(async { Ok(None) }),
        }
    }

    /// The lyrics that lie beside a song.
    pub fn lyrics(&self, song: FileId) -> Answer<Option<LyricSheet>> {
        match self.state().songs.get(song) {
            Some(song) => song.lyrics(),
            None => Box::pin(async { Ok(None) }),
        }
    }

    // Which songs they are.

    /// What the user decided. The state from before undoes it.
    pub fn set_online(&self, matches: Vec<(FileId, Online)>) {
        self.tell(move |core| core.set_online(matches));
    }

    /// Asks the service which songs these are, a few at a time; the answers show
    /// as they come. Answers with how many it knew. When the answer is dropped,
    /// what was not asked yet is left out. Ends early, with an error, if the
    /// service fails to answer several times in a row.
    ///
    /// Leaves alone what the user or the files themselves say.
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
                    // It may only be about these songs.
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

/// Does something in the background, whether or not anybody waits for it.
fn run<T: Send + 'static>(work: impl Future<Output = Result<T>> + Send + 'static) -> Answer<T> {
    let (sender, answer) = async_channel::bounded(1);
    unblock(move || {
        let _ = sender.try_send(futures_lite::future::block_on(work));
    })
    .detach();
    Box::pin(async move {
        let answer = answer.recv().await;
        answer.unwrap_or_else(|_| Err(paths::storage("the work was given up")))
    })
}
