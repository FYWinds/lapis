//! The files on this machine as the pages list them. It outlives the pages: they
//! open with everything in place, and what was begun on one of them goes on when
//! it is left.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use lapis_files::{Downloaded, DownloadsState, FileState, Format, Item, LibraryState, LocalSong};
use lapis_model::{Block, ErrorKind, FileId, FolderId, Playability, Quality, Song, Track};
use lapis_ui::{IconName, Toast, toast};

use crate::data::days;
use crate::playing::now::quality_name;
use crate::services::services;
use crate::song_list::{Entry, File, Moves};
use crate::text::{common, files, files_local, files_matching};
use crate::words;

/// A song that is still the same need not be made again.
type Made = HashMap<FileId, (Arc<LocalSong>, Arc<Song>)>;

/// The user asked for a scan and waits to hear what came of it.
struct Asked {
    /// The newest song there was.
    last: FileId,
    /// How many there were. Those of a folder that was here before are known,
    /// and none of them is new.
    count: usize,
    /// There was no folder before.
    first: bool,
    since: i64,
    /// It was seen going on.
    began: bool,
}

/// Songs without a name, on their way through the service.
struct Naming {
    songs: Vec<FileId>,
    asking: Task<()>,
}

pub struct Shelf {
    local: Arc<LibraryState>,
    songs: Arc<[Entry]>,
    made: Arc<Made>,
    /// The list was made at least once.
    is_ready: bool,
    making: Option<Task<()>>,
    is_stale: bool,
    asked: Option<Asked>,
    naming: Option<Naming>,

    downloads: Arc<DownloadsState>,
    downloaded: Arc<[Entry]>,
    episodes: Arc<[Entry]>,
}

/// Which of the lists is another one now.
pub enum Renewed {
    /// They jump to their places while a scan adds to them.
    Songs(Moves),
    Downloads,
}

impl EventEmitter<Renewed> for Shelf {}

struct Installed(Entity<Shelf>);

impl Global for Installed {}

pub fn shelf(cx: &mut App) -> Entity<Shelf> {
    if let Some(Installed(shelf)) = cx.try_global() {
        return shelf.clone();
    }
    let shelf = cx.new(Shelf::new);
    cx.set_global(Installed(shelf.clone()));
    shelf
}

pub fn format_name(format: Format) -> &'static str {
    match format {
        Format::Mp3 => "MP3",
        Format::M4a => "M4A",
        Format::Flac => "FLAC",
        Format::Wav => "WAV",
        Format::Aac => "AAC",
        Format::Ogg => "OGG",
        Format::Opus => "OPUS",
        Format::Ape => "APE",
        Format::Wma => "WMA",
        Format::Amr => "AMR",
        Format::Midi => "MIDI",
        Format::Other => files::other_format(),
    }
}

/// What is not there now must not get into the queue.
fn blocked(mut song: Song) -> Song {
    song.access.play = Playability::Blocked(Block::Unknown);
    song
}

fn given(track: Track, song: Arc<Song>) -> Entry {
    Entry {
        song: Some(song),
        ..Entry::new(track)
    }
}

fn local_entry(song: &Arc<LocalSong>, made: &Made) -> (Entry, Arc<Song>) {
    let shown = match made.get(&song.id) {
        Some((same, shown)) if Arc::ptr_eq(same, song) => shown.clone(),
        _ => {
            let shown = song.song();
            Arc::new(if song.state == FileState::Here {
                shown
            } else {
                blocked(shown)
            })
        }
    };
    let entry = Entry {
        at: Some(song.added_at),
        file: Some(File {
            size: song.size,
            format: format_name(song.format).into(),
            rank: song.format as u32 * 10_000 + (song.bitrate / 1000).min(9_999),
        }),
        ..given(Track::File(song.id), shown.clone())
    };
    (entry, shown)
}

/// The songs, the one added last first. Those on a disk that is not connected
/// are among them. The files that are back since `made` come last.
fn local_entries(state: &LibraryState, made: &Made) -> (Arc<[Entry]>, Made, Vec<FileId>) {
    let (mut here, mut away) = (
        state.songs.all().iter().rev().peekable(),
        state.songs.away().iter().rev().peekable(),
    );
    let mut new = Made::with_capacity(state.songs.all().len());
    let mut entries = Vec::with_capacity(state.songs.all().len() + state.songs.away().len());
    let mut back = Vec::new();
    loop {
        let next = match (here.peek(), away.peek()) {
            (Some(one), Some(other)) if one.id < other.id => away.next(),
            (None, _) => away.next(),
            _ => here.next(),
        };
        let Some(song) = next else {
            return (entries.into(), new, back);
        };
        let was = made.get(&song.id).map(|(was, _)| was.state);
        if song.state == FileState::Here && was.is_some_and(|was| was != FileState::Here) {
            back.push(song.id);
        }
        let (entry, shown) = local_entry(song, made);
        new.insert(song.id, (song.clone(), shown));
        entries.push(entry);
    }
}

fn downloaded_entry(file: &Downloaded) -> Entry {
    let access_of = |song: Song| if file.missing { blocked(song) } else { song };
    let entry = match &*file.item {
        Item::Song(song) => given(file.item.track(), Arc::new(access_of(song.clone()))),
        Item::Cloud(cloud) => given(file.item.track(), Arc::new(access_of(cloud.song.clone()))),
        Item::Episode(episode) => {
            let mut entry = Entry::from(episode);
            if file.missing {
                entry.song = entry.song.map(|song| Arc::new(blocked((*song).clone())));
            }
            entry
        }
    };
    Entry {
        at: Some(file.finished_at),
        file: Some(File {
            size: file.size,
            format: quality_name(file.quality).into(),
            rank: file.quality as u32,
        }),
        ..entry
    }
}

impl Shelf {
    fn new(cx: &mut Context<Self>) -> Self {
        let engine = &services(cx).engine;
        let (mut local, mut downloads) = (engine.local().watch(), engine.downloads().watch());
        let mut this = Self {
            local: engine.local().state(),
            songs: Arc::new([]),
            made: Arc::default(),
            is_ready: false,
            making: None,
            is_stale: false,
            asked: None,
            naming: None,
            downloads: engine.downloads().state(),
            downloaded: Arc::new([]),
            episodes: Arc::new([]),
        };
        this.make(cx);
        this.list_downloads();
        cx.spawn(
            async move |this, cx| {
                while local.changed().await && this.update(cx, Self::local_changed).is_ok() {}
            },
        )
        .detach();
        cx.spawn(async move |this, cx| {
            while downloads.changed().await && this.update(cx, Self::downloads_changed).is_ok() {}
        })
        .detach();
        this
    }

    // The music library.

    fn local_changed(&mut self, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.local, services(cx).engine.local().state());
        if !Arc::ptr_eq(&before.songs, &self.local.songs) || !before.loaded {
            self.make(cx);
        }
        self.heard_of_scan(cx);
        cx.notify();
    }

    /// Makes the list anew, away from the interface.
    fn make(&mut self, cx: &mut Context<Self>) {
        if self.making.is_some() {
            self.is_stale = true;
            return;
        }
        self.is_stale = false;
        let (state, made) = (self.local.clone(), self.made.clone());
        let work = cx.background_spawn(async move { local_entries(&state, &made) });
        let is_loaded = self.local.loaded;
        self.making = Some(cx.spawn(async move |this, cx| {
            let (songs, made, back) = work.await;
            let _ = this.update(cx, |this, cx| {
                // This is the end of that task, which must not be dropped while
                // it runs.
                this.making.take().into_iter().for_each(Task::detach);
                let old = std::mem::replace(&mut this.made, Arc::new(made));
                cx.background_spawn(async move { drop(old) }).detach();
                this.songs = songs;
                if !back.is_empty() {
                    let artwork = services(cx).artwork.clone();
                    artwork.update(cx, |artwork, _| artwork.retry(&back));
                }
                this.is_ready = is_loaded;
                this.tell_player(cx);
                let moves = match this.local.scan {
                    Some(_) => Moves::Jump,
                    None => Moves::Slide,
                };
                cx.emit(Renewed::Songs(moves));
                cx.notify();
                if this.is_stale {
                    this.make(cx);
                }
            });
        }));
    }

    /// Files of the queue may have gone, or be back.
    fn tell_player(&self, cx: &App) {
        let player = services(cx).engine.player();
        let queued: HashSet<Track> = {
            let queue = player.snapshot().queue;
            let tracks = queue.upcoming().chain(queue.line());
            tracks.map(|entry| entry.track).collect()
        };
        let files = queued.iter().filter_map(|track| match track {
            Track::File(id) => Some((*id, &*self.made.get(id)?.1)),
            _ => None,
        });
        player.learn_files(files);
    }

    pub fn local(&self) -> &Arc<LibraryState> {
        &self.local
    }

    /// Whether the list is there, and not only on its way.
    pub fn is_ready(&self) -> bool {
        self.is_ready && self.local.loaded
    }

    pub fn songs(&self) -> &Arc<[Entry]> {
        &self.songs
    }

    /// The entries of some of the songs, in the order of these.
    pub fn entries_of(&self, songs: &[Arc<LocalSong>]) -> Arc<[Entry]> {
        songs
            .iter()
            .map(|song| local_entry(song, &self.made).0)
            .collect()
    }

    pub fn song(&self, id: FileId) -> Option<&Arc<LocalSong>> {
        self.local.songs.get(id)
    }

    // Scanning.

    fn ask(&mut self, first: bool) {
        let songs = &self.local.songs;
        let last = |songs: &[Arc<LocalSong>]| songs.last().map_or(FileId(0), |song| song.id);
        self.asked = Some(Asked {
            last: last(songs.all()).max(last(songs.away())),
            count: songs.all().len(),
            first,
            since: days::stamp(),
            began: false,
        });
    }

    /// Looks through a folder, or all of them, and says what came of it.
    pub fn scan(&mut self, folder: Option<FolderId>, cx: &mut Context<Self>) {
        self.ask(false);
        services(cx).engine.local().scan(folder);
    }

    pub fn stop_scan(&mut self, cx: &mut Context<Self>) {
        self.asked = None;
        services(cx).engine.local().stop_scan();
        toast(cx, Toast::new(files_local::scan_stopped()));
    }

    fn heard_of_scan(&mut self, cx: &mut Context<Self>) {
        let Some(asked) = &mut self.asked else {
            return;
        };
        if self.local.scan.is_some() {
            asked.began = true;
            return;
        }
        // A short one may be over before anybody looks.
        let scanned = self.local.folders.iter().filter_map(|it| it.scanned_at);
        if !asked.began && scanned.max().is_none_or(|at| at < asked.since) {
            return;
        }
        let songs = self.local.songs.all();
        let new = songs.len() - songs.partition_point(|song| song.id <= asked.last);
        let new = new.max(songs.len().saturating_sub(asked.count));
        let said = match (asked.first, new) {
            (_, 0) => files_local::scan_nothing_new().to_owned(),
            (true, new) => files_local::scan_found(new),
            (false, new) => files_local::scan_added(new),
        };
        self.asked = None;
        toast(cx, Toast::new(said).icon(IconName::Check));
    }

    /// Takes a folder into the library, or says why not.
    pub fn add_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let key = |path: &std::path::Path| {
            PathBuf::from(path.to_string_lossy().replace('/', "\\").to_lowercase())
        };
        let name = super::name_of(&path);
        let new = key(&path);
        let around = (self.local.folders.iter()).find(|folder| new.starts_with(key(&folder.path)));
        if let Some(folder) = around {
            let said = if key(&folder.path) == new {
                common::folder_known(name)
            } else {
                let outer = super::name_of(&folder.path);
                files_local::inside_added(name, outer)
            };
            return toast(cx, Toast::new(said).icon(IconName::Folder));
        }
        let before = self.asked.take();
        self.ask(self.local.folders.is_empty());
        let answer = services(cx).engine.local().add_folder(path);
        cx.spawn(async move |this, cx| {
            let Err(error) = answer.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.asked = before;
                let said = match error.kind {
                    ErrorKind::Refused => Toast::new(files_local::is_downloads())
                        .icon(IconName::Download)
                        .action(files_local::is_downloads_see(), |_, cx| {
                            super::go_to_downloads(cx);
                        }),
                    ErrorKind::Duplicate => {
                        Toast::new(common::folder_known(name)).icon(IconName::Folder)
                    }
                    _ => words::failed(files_local::not_added(), &error),
                };
                toast(cx, said);
            });
        })
        .detach();
    }

    // Asking the service what files without a name are.

    /// How many of them were asked about, and how many there are.
    pub fn naming(&self) -> Option<(usize, usize)> {
        let naming = self.naming.as_ref()?;
        let is_done = |id: &&FileId| {
            let song = self.song(**id);
            song.is_none_or(|song| song.asked || song.online.song().is_some())
        };
        let done = naming.songs.iter().filter(is_done).count();
        Some((done, naming.songs.len()))
    }

    pub fn name_all(&mut self, songs: &[Arc<LocalSong>], cx: &mut Context<Self>) {
        if self.naming.is_some() || songs.is_empty() {
            return;
        }
        let engine = &services(cx).engine;
        let answer = engine.ask(|it| engine.local().identify(it.clone(), songs));
        let count = songs.len();
        let asking = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(naming) = this.naming.take() {
                    naming.asking.detach();
                }
                let said = match answer {
                    Ok(known) if known == count => Toast::new(files_matching::all_matched(known)),
                    Ok(known) => Toast::new(files_matching::some_matched(known, count - known)),
                    Err(error) => {
                        return toast(cx, words::failed(files_matching::not_matched(), &error));
                    }
                };
                toast(cx, said.icon(IconName::Check));
                cx.notify();
            });
        });
        self.naming = Some(Naming {
            songs: songs.iter().map(|song| song.id).collect(),
            asking,
        });
        cx.notify();
    }

    // The downloads.

    fn downloads_changed(&mut self, cx: &mut Context<Self>) {
        let now = services(cx).engine.downloads().state();
        let before = std::mem::replace(&mut self.downloads, now);
        if !Arc::ptr_eq(before.files(), self.downloads.files()) {
            self.list_downloads();
            cx.emit(Renewed::Downloads);
        }
        cx.notify();
    }

    fn list_downloads(&mut self) {
        let files = self.downloads.files().iter().rev();
        let is_episode = |file: &&Arc<Downloaded>| matches!(*file.item, Item::Episode(_));
        let list = |episodes: bool| {
            files
                .clone()
                .filter(|file| is_episode(file) == episodes)
                .map(|file| downloaded_entry(file))
                .collect()
        };
        (self.downloaded, self.episodes) = (list(false), list(true));
    }

    pub fn downloads(&self) -> &Arc<DownloadsState> {
        &self.downloads
    }

    pub fn downloaded(&self) -> &Arc<[Entry]> {
        &self.downloaded
    }

    pub fn episodes(&self) -> &Arc<[Entry]> {
        &self.episodes
    }

    /// How many are not here yet.
    pub fn pending(&self) -> usize {
        self.downloads.jobs.len()
    }
}

/// What a download is probably going to weigh, until the service says.
pub fn guess_size(quality: Quality, length: Duration) -> u64 {
    let per_second = match quality {
        Quality::Standard => 16_000,
        Quality::Higher => 24_000,
        Quality::ExHigh => 40_000,
        Quality::Lossless => 110_000,
        Quality::JyEffect => 375_000,
        Quality::JyMaster => 650_000,
        _ => 260_000,
    };
    length.as_secs() * per_second
}
