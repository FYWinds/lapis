//! One download, from asking for its address to the finished file.

use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    ops::Range,
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use async_io::Timer;
use blocking::unblock;
use futures_lite::{StreamExt, future};
use lapis_model::{
    Artwork, AudioRequest, AudioStream, Container, Download, ErrorKind, Media, Purpose, Song,
};
use lapis_store::settings::Subfolders;
use md5::{Digest, Md5};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;

use super::{
    Loaded,
    hub::{self, Entry, Hub},
    job::{DownloadId, Downloaded, FailureKind, Item, JobId},
    naming::{self, Names},
};
use crate::{
    Failure,
    label::{NewTags, label, sniff},
    ncm,
    note::{FileFacts, Note, nominal_bitrate},
    paths,
    tags::{self, Format, joined},
    text,
};

/// What is not finished is in here, so that nobody takes it for a song.
pub(super) const PARTS: &str = ".lapis";
/// A transfer that breaks is taken up again this many times in a row.
const RETRIES: u32 = 5;
/// Bytes after which a transfer counts as having worked.
const STEADY: u64 = 256 * 1024;
/// New addresses in a row that do not work.
const ADDRESSES: u32 = 3;
/// An address is not used in its last moments.
const MARGIN: Duration = Duration::from_secs(60);
/// The disk should not be filled to the last byte.
pub(super) const SPARE: u64 = 32 << 20;
/// No song is longer than this, so the service must be wrong.
const LARGEST: u64 = 1 << 40;
/// Covers and lyrics are not worth more.
const EXTRAS: Duration = Duration::from_secs(30);

type Outcome<T> = Result<T, Failure>;

pub(super) async fn run(hub: &Rc<Hub>, id: JobId) -> Outcome<Downloaded> {
    let folder = hub.settings().folder;
    // Before the service is asked, which may count.
    let (parts, lock) = {
        let folder = folder.clone();
        unblock(move || {
            let parts = Parts(prepare(&folder)?.join(format!("{}.part", id.0)));
            let lock = parts.lock()?;
            Ok::<_, Failure>((parts, lock))
        })
        .await?
    };
    let transfer = Transfer {
        hub,
        id,
        folder: &folder,
        parts: &parts,
    };
    let result = transfer.run().await;
    let failed = result.is_err();
    unblock(move || {
        if failed {
            parts.remove_copies();
        }
        drop(lock);
    })
    .await;
    result
}

/// The files of a download that is not finished, by the one with what has come
/// so far.
#[derive(Clone, PartialEq)]
pub(super) struct Parts(pub PathBuf);

impl Parts {
    /// With everything that belongs into it. Only its name is missing.
    fn ready(&self) -> PathBuf {
        self.0.with_extension("new")
    }

    /// What goes into a sealed file.
    fn inside(&self) -> PathBuf {
        self.0.with_extension("inside")
    }

    /// As long as this is open, no other process works with the same download.
    /// They would write into the same file.
    fn lock(&self) -> Outcome<File> {
        /// This process may not be done yet with letting go of it.
        const TRIES: u32 = 20;
        const PAUSE: Duration = Duration::from_millis(50);
        let path = self.0.with_extension("lock");
        let mut options = File::options();
        let options = options
            .write(true)
            .create(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_DELETE_ON_CLOSE);
        for _ in 0..TRIES {
            match options.open(&path) {
                Ok(file) => return Ok(file),
                Err(error) => match FailureKind::of(&error) {
                    FailureKind::InUse | FailureKind::NoPermission => thread::sleep(PAUSE),
                    _ => return Err(error.into()),
                },
            }
        }
        let detail = "another process is loading this";
        Err(Failure::new(FailureKind::Disk, detail))
    }

    fn remove_copies(&self) {
        for copy in [self.ready(), self.inside()] {
            let _ = fs::remove_file(copy);
        }
    }

    fn remove(&self) {
        let _ = fs::remove_file(&self.0);
        self.remove_copies();
    }

    /// The same for a download that was cancelled. It may have been taken back
    /// since and have begun again.
    pub fn discard(&self) {
        if let Ok(_lock) = self.lock() {
            self.remove();
        }
    }
}

/// Makes sure that files can be written in the folder, and returns where the
/// unfinished ones go.
pub(super) fn prepare(folder: &Path) -> Outcome<PathBuf> {
    let missing = || Failure::new(FailureKind::NoFolder, "the folder is not there");
    if folder.parent().is_none() || !folder.is_absolute() {
        let detail = "songs do not go into the root of a disk";
        return Err(Failure::new(FailureKind::NoPermission, detail));
    }
    // A folder that was never there is made, but not a disk.
    if !folder.ancestors().last().is_some_and(Path::is_dir) {
        return Err(missing());
    }
    let parts = folder.join(PARTS);
    fs::create_dir_all(&parts).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => missing(),
        _ => error.into(),
    })?;
    // Rights and write protection only show when something is written.
    let test = parts.join(format!("{}.test", fastrand::u64(..)));
    File::create(&test)?.write_all(&[0])?;
    fs::remove_file(test)?;
    Ok(parts)
}

pub(super) fn has_parts_dir(folder: &Path) -> bool {
    folder.join(PARTS).is_dir()
}

/// The directory of the unfinished files goes, too, if there are none. Not while
/// others may be about to use it.
pub(super) fn remove_parts_dir(folder: &Path) {
    let _ = fs::remove_dir(folder.join(PARTS));
}

fn gone() -> Failure {
    Failure::new(FailureKind::Service, "the download was given up")
}

enum Trouble {
    /// The address does not work any more.
    Expired,
    Failed(Failure),
}

impl<T: Into<Failure>> From<T> for Trouble {
    fn from(error: T) -> Self {
        Self::Failed(error.into())
    }
}

impl Trouble {
    fn of(error: lapis_model::Error) -> Self {
        match error.kind {
            ErrorKind::Expired => Self::Expired,
            _ => Self::Failed(error.into()),
        }
    }
}

/// A download that has its turn.
struct Transfer<'a> {
    hub: &'a Rc<Hub>,
    id: JobId,
    /// As it was at the beginning.
    folder: &'a Path,
    parts: &'a Parts,
}

impl Transfer<'_> {
    async fn run(&self) -> Outcome<Downloaded> {
        self.move_part().await?;
        let download = self.load_all().await?;
        self.finish(download).await
    }

    fn entry<T>(&self, work: impl FnOnce(&mut Entry) -> T) -> Outcome<T> {
        let mut lists = self.hub.lists();
        lists.queue.entry(self.id).map(work).ok_or_else(gone)
    }

    fn save(&self) {
        self.hub.save(&[self.id]);
    }

    /// Takes along what was loaded into another folder.
    async fn move_part(&self) -> Outcome<()> {
        let part = &self.parts.0;
        let (old, done) = self.entry(|entry| {
            let what = &mut entry.row.what;
            match what.part.replace(part.clone()).filter(|old| old != part) {
                // Nothing is there before all of it is: this can be stopped, and
                // the copy goes on for a while.
                Some(old) => (Some(old), std::mem::take(&mut what.done)),
                None => (None, what.done),
            }
        })?;
        if let Some(old) = old {
            let part = part.clone();
            let moved = unblock(move || {
                let moved = fs::rename(&old, &part).or_else(|_| {
                    // On another disk.
                    fs::copy(&old, &part)?;
                    File::options().write(true).open(&part)?.sync_all()
                });
                if let Some(dir) = old.parent() {
                    Parts(old.clone()).remove();
                    let _ = fs::remove_dir(dir);
                }
                moved
            });
            if moved.await.is_ok() {
                self.entry(|entry| entry.row.what.done = done)?;
            }
        }
        self.save();
        Ok(())
    }

    /// Loads the file until it is the one that was promised.
    async fn load_all(&self) -> Outcome<Download> {
        let mut broken = 0;
        let mut started_over = false;
        loop {
            let download = self.address().await?;
            let media = &download.media;
            let known = self.describe(media)?;
            // One more copy is made for the tags, and another one to seal it.
            let copies = 1 + u64::from(download.label.sealed);
            let needed = media.size - known + copies * media.size + SPARE;
            let dir = self.folder.to_path_buf();
            let (free, _) = unblock(move || paths::disk_space(&dir)).await?;
            if free < needed {
                let detail = format!("{needed} bytes are needed and {free} are free");
                return Err(Failure::new(FailureKind::DiskFull, detail));
            }
            let is_here = self.take_over(media).await?;
            let known = if is_here { media.size } else { known };
            let loaded = match is_here {
                true => Ok(()),
                false => self.load(media).await,
            };
            match loaded {
                Ok(()) => {}
                Err(Trouble::Expired) => {
                    let done = self.entry(|entry| {
                        entry.now.address = None;
                        entry.row.what.done
                    })?;
                    broken = if done > known { 1 } else { broken + 1 };
                    if broken > ADDRESSES {
                        let detail = "the address stops working again and again";
                        return Err(Failure::new(FailureKind::Service, detail));
                    }
                    continue;
                }
                Err(Trouble::Failed(failure)) => return Err(failure),
            }
            let Some(expected) = media.md5.clone() else {
                return Ok(download);
            };
            let file = self.parts.0.clone();
            let digest = unblock(move || digest(&file)).await?;
            if digest.eq_ignore_ascii_case(&expected) {
                return Ok(download);
            }
            self.start_over()?;
            // What came in several pieces may have been put together wrong.
            if known == 0 || std::mem::replace(&mut started_over, true) {
                let detail = "the file is not the one that was promised";
                return Err(Failure::new(FailureKind::Damaged, detail));
            }
        }
    }

    /// Takes the sound from whoever has it, if it is the same.
    async fn take_over(&self, media: &Media) -> Outcome<bool> {
        let loaded = self.entry(|entry| entry.now.loaded.take())?;
        let is_same = |loaded: &Loaded| {
            let md5 = media.md5.as_ref();
            loaded.size == media.size
                && md5.is_some_and(|md5| md5.eq_ignore_ascii_case(&loaded.md5))
        };
        let Some(loaded) = loaded.filter(is_same) else {
            return Ok(false);
        };
        let path = self.parts.0.clone();
        let copied = unblock(move || copy_loaded(&loaded, &path)).await;
        if let Err(error) = copied {
            log::warn!("a song is loaded once more: {error}");
            return Ok(false);
        }
        self.entry(|entry| entry.row.what.done = entry.row.size)?;
        self.save();
        Ok(true)
    }

    fn start_over(&self) -> Outcome<()> {
        self.entry(|entry| entry.row.what.done = 0)?;
        self.save();
        Ok(())
    }

    async fn address(&self) -> Outcome<Download> {
        let (item, quality, above, known) = self.entry(|entry| {
            let known = entry.now.address.as_ref();
            let known = known
                .filter(|(download, since)| since.elapsed() + MARGIN < download.media.valid_for);
            let what = &entry.row.what;
            (what.item.clone(), what.quality, what.above, known.cloned())
        })?;
        if let Some((download, _)) = known {
            return Ok(download);
        }
        let services = &self.hub.config;
        let download = match &*item {
            Item::Cloud(file) => services.cloud.cloud_download(file).await?,
            item => services.sound.download(item.sound(), quality).await?,
        };
        if download.media.trial.is_some() {
            let detail = "only an excerpt is offered";
            return Err(Failure::new(FailureKind::NotOffered, detail));
        }
        if above.is_some_and(|above| download.media.quality <= above) {
            let detail = format!("{:?} is no better", download.media.quality);
            return Err(Failure::new(FailureKind::NotBetter, detail));
        }
        if !(1..=LARGEST).contains(&download.media.size) {
            let detail = format!("a file of {} bytes", download.media.size);
            return Err(Failure::new(FailureKind::Service, detail));
        }
        self.entry(|entry| entry.now.address = Some((download.clone(), Instant::now())))?;
        Ok(download)
    }

    /// Notes what is going to come, and tells how much of it is here. That is
    /// nothing if it was another file before.
    fn describe(&self, media: &Media) -> Outcome<u64> {
        let done = self.entry(|entry| {
            let row = &mut entry.row;
            if row.size != media.size || row.what.md5 != media.md5 {
                row.what.done = 0;
            }
            row.size = media.size;
            row.what.md5 = media.md5.clone();
            row.what.done
        })?;
        self.save();
        self.hub.show();
        Ok(done)
    }

    /// Loads what is missing of a file.
    async fn load(&self, media: &Media) -> Result<(), Trouble> {
        let (mut done, duration) = self.entry(|entry| {
            let what = &entry.row.what;
            (what.done, what.item.duration())
        })?;
        let path = self.parts.0.clone();
        let opened = unblock(move || {
            let mut options = File::options();
            let mut file = options
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            // Beyond this nobody knows whether it got to the disk.
            let there = file.metadata()?.len();
            let start = if there < done { 0 } else { done };
            file.set_len(start)?;
            file.seek(SeekFrom::Start(start))?;
            Ok::<_, io::Error>((Arc::new(file), start))
        });
        let (file, start) = opened.await?;
        if start < done {
            self.start_over()?;
            done = start;
        }
        let mut failures = 0;
        loop {
            let from = done;
            let stream = self.hub.config.sound.audio(AudioRequest {
                media: media.clone(),
                range: from..media.size,
                duration: media.duration.unwrap_or(duration),
                purpose: Purpose::Download,
            });
            // It was tried more than once already.
            let stream = stream.await.map_err(Trouble::of)?;
            let received = self.receive(stream, &file, &mut done, media.size).await;
            let Err(failure) = received? else {
                break;
            };
            if done - from >= STEADY {
                failures = 0;
            }
            failures += 1;
            if failures > RETRIES {
                // Whatever it says, the others may do better.
                return Err(Trouble::Failed(failure));
            }
            Timer::after(self.hub.pace.retry * failures).await;
        }
        unblock(move || file.sync_all()).await?;
        self.save();
        Ok(())
    }

    /// Writes what comes into the file, up to its end. The failure inside is
    /// one of the connection: with another one it may go on.
    async fn receive(
        &self,
        mut stream: AudioStream,
        file: &Arc<File>,
        done: &mut u64,
        size: u64,
    ) -> Result<Outcome<()>, Trouble> {
        while *done < size {
            let bytes = match stream.next().await {
                Some(Ok(bytes)) => bytes,
                Some(Err(error)) => {
                    return match Trouble::of(error) {
                        Trouble::Failed(failure) => Ok(Err(failure)),
                        expired => Err(expired),
                    };
                }
                None => {
                    let detail = "the file ended early";
                    return Ok(Err(Failure::new(FailureKind::Service, detail)));
                }
            };
            let left = usize::try_from(size - *done).unwrap_or(usize::MAX);
            let bytes = &bytes[..bytes.len().min(left)];
            // Not on another thread: once this was stopped nobody may write any
            // more.
            (&**file).write_all(bytes)?;
            *done += bytes.len() as u64;
            if self.hub.advance(self.id, bytes.len() as u64) {
                let file = file.clone();
                unblock(move || file.sync_data()).await?;
                self.save();
            }
        }
        Ok(Ok(()))
    }

    async fn finish(&self, download: Download) -> Outcome<Downloaded> {
        let settings = self.hub.settings();
        let (item, replaces, quiet) = self.entry(|entry| {
            entry.now.finishing = true;
            let what = &entry.row.what;
            (what.item.clone(), what.replaces, what.quiet)
        })?;
        let extras = extras(self.hub, &item).await;
        let lyrics = extras.lyrics.clone();
        let names = names(&item, extras.album_artist.clone());
        let (done, download) = {
            let (item, parts) = (item.clone(), self.parts.clone());
            unblock(move || {
                let done = dress(&item, &download, &extras, &parts)?;
                Ok::<_, Failure>((done, download))
            })
            .await?
        };
        if self.entry(|entry| entry.now.cancelled)? {
            return Err(gone());
        }

        let extension = done.extension(&item);
        let path = naming::path(
            self.folder,
            &names,
            settings.file_name,
            settings.subfolders,
            done.sealed,
            extension,
        );
        let media = &download.media;
        let mut file = Downloaded {
            id: self.hub.new_download_id(),
            item: item.clone(),
            quality: media.quality,
            path: path.clone().into(),
            size: done.size,
            format: done.format,
            sealed: done.sealed,
            bitrate: media.bitrate,
            gain: media.gain,
            peak: media.peak,
            finished_at: paths::now(),
            untagged: done.untagged,
            lyrics: false,
            root: Some(self.folder.into()),
            moving: None,
            found: None,
            old: None,
            quiet,
            missing: false,
        };
        let place = Place {
            path: &path,
            extension,
        };
        let taken = self.settle(&mut file, &done.path, &place, 0..u32::MAX);
        let taken = taken.await?;
        let taken = taken.ok_or_else(|| Failure::new(FailureKind::Disk, "no name is free"))?;
        if let Some(old) = replaces {
            self.replace(old, &mut file, &place, taken).await;
        }
        let (parts, to) = (self.parts.clone(), file.path.clone());
        file.lyrics = unblock(move || {
            // One that is there already may be the user's own.
            let write = |text: Arc<str>| {
                write_new(&parts.ready(), &to.with_extension("lrc"), text.as_bytes())
                    .inspect_err(|error| log::warn!("no lyrics beside the song: {error}"))
                    .is_ok()
            };
            let is_written = lyrics.is_some_and(write);
            parts.remove();
            is_written
        })
        .await;
        Ok(file)
    }

    /// The new file is there, so the old one goes. Only now: until here
    /// something could go wrong.
    async fn replace(&self, old: DownloadId, file: &mut Downloaded, place: &Place<'_>, taken: u32) {
        self.hub.keep_from_moving(&[old]).await;
        let Some(old) = self.hub.file(old) else {
            return;
        };
        let is_upgrade = self.entry(|entry| entry.row.what.above.is_some());
        let is_here = paths::is_within(&paths::key(&old.path), &paths::key(self.folder));
        if is_upgrade.unwrap_or(false) && !is_here {
            // The user has it in a place of its own.
            return;
        }
        let path = old.path.clone();
        for (song, error) in unblock(move || paths::recycle(hub::all_files(&[old]))).await {
            log::warn!("the old file stays beside the new one: {error}");
            if song.is_some() {
                // Somebody has it open. It goes later.
                file.old = Some(path.clone());
            }
        }
        // Its name may be free now.
        let now = file.path.clone();
        let better = self.settle(file, &now, place, 0..taken).await;
        if !matches!(better, Ok(Some(_))) {
            file.path = now;
        }
    }

    /// Moves a finished file to the first name that is free, of those with
    /// these numbers. `None` if there is none.
    async fn settle(
        &self,
        file: &mut Downloaded,
        from: &Path,
        place: &Place<'_>,
        numbers: Range<u32>,
    ) -> Outcome<Option<u32>> {
        for number in numbers {
            let to = naming::numbered(place.path, number, place.extension);
            let taken = {
                let to = to.clone();
                unblock(move || {
                    if let Some(dir) = to.parent() {
                        fs::create_dir_all(dir)?;
                    }
                    // Also something that only has the name.
                    Ok::<_, io::Error>(to.symlink_metadata().is_ok())
                })
            };
            if taken.await? {
                continue;
            }
            // The program may be stopped right after the move. Then this tells
            // that all was done.
            file.path = to.clone().into();
            self.entry(|entry| entry.row.what.last_step = Some(file.clone()))?;
            self.save();
            let _ = self.hub.config.database.flush().await;
            let from = from.to_path_buf();
            match unblock(move || paths::move_new(&from, &to)).await {
                Ok(()) => return Ok(Some(number)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(None)
    }
}

fn copy_loaded(loaded: &Loaded, path: &Path) -> io::Result<()> {
    let mut file = File::create(path)?;
    let mut buffer = vec![0; 256 * 1024];
    let mut at = 0;
    while at < loaded.size {
        let count = (loaded.read)(at, &mut buffer)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        file.write_all(&buffer[..count])?;
        at += count as u64;
    }
    file.sync_all()
}

pub(super) fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Md5::new();
    let mut buffer = vec![0; 256 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(text::hex(&hash.finalize()))
}

/// What is asked for besides the sound. The song is just as good without.
struct Extras {
    cover: Option<Vec<u8>>,
    lyrics: Option<Arc<str>>,
    album_artist: String,
}

struct Place<'a> {
    /// Without the extension.
    path: &'a Path,
    extension: &'a str,
}

fn write_new(temporary: &Path, to: &Path, content: &[u8]) -> io::Result<()> {
    let mut file = File::create(temporary)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    let moved = paths::move_new(temporary, to);
    if moved.is_err() {
        let _ = fs::remove_file(temporary);
    }
    moved
}

async fn extras(hub: &Rc<Hub>, item: &Item) -> Extras {
    let settings = hub.settings();
    let artwork = match item {
        Item::Song(song) => &song.album.artwork,
        Item::Episode(episode) if episode.artwork == Artwork::None => &episode.podcast.artwork,
        Item::Episode(episode) => &episode.artwork,
        // It has what its owner put into it.
        Item::Cloud(_) => &Artwork::None,
    };
    let cover = async {
        let Artwork::Remote(address) = artwork else {
            return None;
        };
        let address = cover_address(address, settings.display_scale);
        let picture = (hub.config.pictures)(address.into()).await;
        let picture = picture.inspect_err(|error| log::warn!("no cover: {error}"));
        picture
            .ok()
            .filter(|picture| !picture.is_empty())
            .map(Vec::from)
    };
    let lyrics = async {
        let Item::Song(song) = item else {
            return None;
        };
        if !settings.lyrics {
            return None;
        }
        let text = hub.config.catalog.lyric_text(song.id).await;
        let text = text.inspect_err(|error| log::warn!("no lyrics: {error}"));
        text.ok().flatten().filter(|text| !text.is_empty())
    };
    let album_artist = async {
        let Item::Song(song) = item else {
            return None;
        };
        if settings.subfolders != Subfolders::ArtistAlbum {
            return None;
        }
        let id = song.album.id?;
        let known = hub.lists().albums.get(&id).cloned();
        let album = match known {
            Some(album) => album,
            None => {
                let album = Rc::new(hub.config.catalog.album(id).await.ok()?);
                hub.lists().albums.insert(id, album.clone());
                album
            }
        };
        album
            .summary
            .artists
            .first()
            .map(|artist| artist.name.to_string())
    };
    let ((cover, lyrics), album_artist) = future::zip(
        future::zip(in_time(cover), in_time(lyrics)),
        in_time(album_artist),
    )
    .await;
    Extras {
        cover,
        lyrics,
        album_artist: album_artist.unwrap_or_default(),
    }
}

async fn in_time<T>(work: impl Future<Output = Option<T>>) -> Option<T> {
    let late = async {
        Timer::after(EXTRAS).await;
        None
    };
    future::or(work, late).await
}

/// Covers are as large as they were on the screen of the service's client.
fn cover_address(address: &str, scale: f32) -> String {
    let host = address.split("://").nth(1).unwrap_or(address);
    let host = host.split(['/', '?']).next().unwrap_or_default();
    let numbered = host
        .strip_prefix('p')
        .and_then(|rest| rest.strip_suffix(".music.126.net"));
    let resizes = host == "nos.netease.com"
        || numbered.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let join = if address.contains('?') { '&' } else { '?' };
    if !resizes {
        return format!("{address}{join}param=640y640&quality=100");
    }
    let side = (640.0 * scale).ceil().clamp(1.0, 9999.0) as u32;
    format!("{address}{join}imageView&enlarge=1&quality=100&thumbnail={side}y{side}")
}

pub(super) fn names_of(song: &Song, album_artist: String) -> Names {
    Names {
        title: song.title.to_string(),
        artists: song.artists.iter().map(|a| a.name.to_string()).collect(),
        album: song.album.name.to_string(),
        album_artist,
        number: song.number,
        episode: false,
    }
}

fn names(item: &Item, album_artist: String) -> Names {
    match item {
        Item::Song(song) => names_of(song, album_artist),
        Item::Cloud(file) => names_of(&file.song, album_artist),
        Item::Episode(episode) => Names {
            title: episode.title.to_string(),
            artists: episode.host.iter().map(|h| h.name.to_string()).collect(),
            album: episode.podcast.title.to_string(),
            album_artist: String::new(),
            number: episode.number.unwrap_or(0),
            episode: true,
        },
    }
}

/// A file that only needs its name.
struct Dressed {
    path: PathBuf,
    size: u64,
    format: Format,
    sealed: bool,
    untagged: bool,
}

impl Dressed {
    fn extension<'a>(&self, item: &'a Item) -> &'a str {
        if self.sealed {
            return "ncm";
        }
        // It keeps the name that the user gave it, as far as that is known.
        let given = match item {
            Item::Cloud(file) => Path::new(&*file.name).extension(),
            _ => None,
        };
        let given = given.and_then(|extension| extension.to_str());
        given
            .filter(|extension| tags::is_music(extension))
            .or(self.format.extension())
            .unwrap_or("mp3")
    }
}

/// Writes the tags and makes an `.ncm` file of those that have to be one. What
/// has come stays as it is: when this is interrupted, nothing is lost.
fn dress(item: &Item, download: &Download, extras: &Extras, parts: &Parts) -> Outcome<Dressed> {
    let (part, ready) = (&*parts.0, &*parts.ready());
    let (media, info) = (&download.media, &download.label);
    let format = sniff(&File::open(part)?)?.unwrap_or(match media.container {
        Some(Container::Mp3) => Format::Mp3,
        Some(Container::M4a) => Format::M4a,
        Some(Container::Flac) => Format::Flac,
        Some(Container::Wav) => Format::Wav,
        Some(Container::Other) | None => Format::Other,
    });
    let digest = media
        .md5
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let facts = FileFacts {
        bitrate: match item {
            Item::Cloud(file) => file.bitrate,
            _ => nominal_bitrate(media.quality),
        },
        md5: &digest,
        format: format.extension().unwrap_or_default(),
        gain: media.gain,
    };
    let sealed = info.sealed;
    let note = match item {
        Item::Song(song) => Some(Note::of_song(song, info, &facts, sealed)),
        Item::Cloud(file) if file.matched => Some(Note::of_song(&file.song, info, &facts, sealed)),
        Item::Cloud(_) => None,
        Item::Episode(episode) => {
            let more = download.episode.as_ref();
            more.map(|more| Note::of_episode(episode, info, more, &facts))
        }
    };
    let note = note.map(|note| note.text());
    let (artist, tags);
    let tags = match item {
        Item::Song(song) => {
            let names: Vec<Arc<str>> = song.artists.iter().map(|a| a.name.trim().into()).collect();
            artist = joined(&names);
            tags = NewTags {
                title: song.title.trim(),
                artist: &artist,
                album: &song.album.name,
                number: song.number,
                disc: &info.disc,
                ..NewTags::default()
            };
            tags
        }
        Item::Episode(episode) => NewTags {
            title: episode.title.trim(),
            artist: episode.host.as_ref().map_or("", |host| host.name.trim()),
            album: &episode.podcast.title,
            ..NewTags::default()
        },
        Item::Cloud(_) => NewTags::default(),
    };

    let mut untagged = false;
    let mut tag = |to: &Path, tags: &NewTags| -> Outcome<bool> {
        match label(part, to, tags) {
            Ok(tagged) => Ok(tagged),
            Err(error) => {
                // A full disk is no reason to do without: that can be tried
                // again.
                let kind = error.io().map(FailureKind::of);
                if let Some(kind @ (FailureKind::DiskFull | FailureKind::NoPermission)) = kind {
                    return Err(Failure::new(kind, error.to_string()));
                }
                log::warn!("a song stays without tags: {error}");
                untagged = true;
                Ok(false)
            }
        }
    };
    let nothing = matches!(item, Item::Cloud(file) if !file.matched);
    let path = if sealed {
        // Inside, the sound has its tags; the note and the cover are in front.
        let inside = parts.inside();
        let tagged = !nothing && tag(&inside, &tags)?;
        let sound = File::open(if tagged { &inside } else { part })?;
        let out = File::create(ready)?;
        ncm::write(
            BufWriter::new(&out),
            &ncm::new_key(),
            note.as_deref().unwrap_or_default(),
            extras.cover.as_deref().unwrap_or_default(),
            BufReader::new(sound),
        )?;
        out.sync_all()?;
        let _ = fs::remove_file(inside);
        ready
    } else {
        let tags = NewTags {
            note: note.as_deref(),
            cover: extras.cover.as_deref(),
            ..tags
        };
        if !nothing && tag(ready, &tags)? {
            ready
        } else {
            part
        }
    };
    Ok(Dressed {
        path: path.into(),
        size: fs::metadata(path)?.len(),
        format,
        sealed,
        untagged,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_belongs_to_one_process() {
        let dir = tempfile::tempdir().unwrap();
        let parts = Parts(dir.path().join("1.part"));
        let first = parts.lock().unwrap();
        assert_eq!(parts.lock().unwrap_err().kind, FailureKind::Disk);
        drop(first);
        assert!(!dir.path().join("1.lock").exists());
        parts.lock().unwrap();
    }

    #[test]
    fn covers_are_asked_for_in_the_size_of_the_screen() {
        assert_eq!(
            cover_address("http://p3.music.126.net/a/1.jpg", 1.25),
            "http://p3.music.126.net/a/1.jpg?imageView&enlarge=1&quality=100&thumbnail=800y800"
        );
        for address in [
            "https://example.com/1.jpg",
            "https://px.music.126.net/1.jpg",
        ] {
            let whole = format!("{address}?param=640y640&quality=100");
            assert_eq!(cover_address(address, 2.0), whole);
        }
    }
}
