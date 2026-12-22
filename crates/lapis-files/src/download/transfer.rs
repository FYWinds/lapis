//! One download, from asking for its address to the finished file.

use std::{
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use async_io::Timer;
use blocking::unblock;
use futures_lite::{StreamExt, future};
use lapis_model::{
    Artwork, AudioRequest, Container, Download, ErrorKind, Label, Media, Purpose, Song,
};
use md5::{Digest, Md5};

use super::{
    hub::Hub,
    job::{DownloadId, Downloaded, Failure, FailureKind, Item, JobId},
    naming::{self, Names},
};
use crate::{
    label::{LabelError, NewTags, label, sniff},
    ncm,
    note::{FileFacts, Note, nominal_bitrate},
    paths,
    tags::{Format, joined},
};

/// What is not finished is in here, so that nobody takes it for a song.
const PARTS: &str = ".lapis";
/// A transfer that breaks is taken up again this many times in a row.
const RETRIES: u32 = 5;
/// Bytes after which a transfer counts as having worked.
const STEADY: u64 = 256 * 1024;
/// New addresses in a row that do not work.
const ADDRESSES: u32 = 3;
/// An address is not used in its last moments.
const MARGIN: Duration = Duration::from_secs(60);
/// The disk should not be filled to the last byte.
const SPARE: u64 = 32 << 20;
/// Covers and lyrics are not worth more.
const EXTRAS: Duration = Duration::from_secs(30);

type Outcome<T> = Result<T, Failure>;

pub(super) async fn run(hub: &Rc<Hub>, id: JobId) -> Outcome<Downloaded> {
    let folder = hub.settings().folder;
    // Before the service is asked, which may count.
    let parts = {
        let folder = folder.clone();
        unblock(move || prepare(&folder)).await?
    };
    let part = parts.join(format!("{}.part", id.0));
    move_part(hub, id, &part).await?;

    let mut broken = 0;
    let mut started_over = false;
    let download = loop {
        let download = address(hub, id).await?;
        let media = &download.media;
        let known = describe(hub, id, media)?;
        let missing = media.size - known;
        // Another copy is made for the tags.
        let needed = missing + media.size + SPARE;
        let dir = parts.clone();
        let (free, _) = unblock(move || paths::disk_space(&dir)).await?;
        if free < needed {
            let detail = format!("{needed} bytes are needed and {free} are free");
            return Err(Failure::new(FailureKind::DiskFull, detail));
        }
        match load(hub, id, media, &part).await {
            Ok(()) => {}
            Err(Trouble::Expired(got)) => {
                forget_address(hub, id);
                broken = if got > 0 { 1 } else { broken + 1 };
                if broken > ADDRESSES {
                    let detail = "the address stops working again and again";
                    return Err(Failure::new(FailureKind::Service, detail));
                }
                continue;
            }
            Err(Trouble::Failed(failure)) => return Err(failure),
        }
        let Some(expected) = media.md5.clone() else {
            break download;
        };
        let file = part.clone();
        let digest = unblock(move || digest(&file)).await?;
        if digest.eq_ignore_ascii_case(&expected) {
            break download;
        }
        start_over(hub, id);
        // What came in several pieces may have been put together wrong.
        if known == 0 || std::mem::replace(&mut started_over, true) {
            let detail = "the file is not the one that was promised";
            return Err(Failure::new(FailureKind::Damaged, detail));
        }
    };
    finish(hub, id, &folder, &parts, part, download).await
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

/// Takes along what was loaded into another folder.
async fn move_part(hub: &Rc<Hub>, id: JobId, part: &Path) -> Outcome<()> {
    let old = {
        let mut lists = hub.lists();
        let row = &mut lists.entry(id).ok_or_else(gone)?.row;
        row.part.replace(part.into()).filter(|old| old != part)
    };
    if let Some(old) = old {
        let part = part.to_path_buf();
        let moved = unblock(move || {
            let moved = fs::rename(&old, &part).or_else(|_| {
                // On another disk.
                fs::copy(&old, &part)?;
                Ok::<_, io::Error>(())
            });
            remove_part(&old);
            moved
        });
        if moved.await.is_err() {
            start_over(hub, id);
        }
    }
    hub.save(id);
    Ok(())
}

/// Removes an unfinished file, and its directory with the last of them.
pub(super) fn remove_part(part: &Path) {
    let _ = fs::remove_file(part);
    if let Some(dir) = part.parent() {
        let _ = fs::remove_dir(dir);
    }
}

fn gone() -> Failure {
    Failure::new(FailureKind::Service, "the download was given up")
}

fn start_over(hub: &Rc<Hub>, id: JobId) {
    if let Some(entry) = hub.lists().entry(id) {
        entry.row.done = 0;
    }
    hub.save(id);
}

fn forget_address(hub: &Rc<Hub>, id: JobId) {
    if let Some(entry) = hub.lists().entry(id) {
        entry.address = None;
    }
}

async fn address(hub: &Rc<Hub>, id: JobId) -> Outcome<Download> {
    let (item, quality) = {
        let mut lists = hub.lists();
        let entry = lists.entry(id).ok_or_else(gone)?;
        if let Some((download, since)) = &entry.address
            && since.elapsed() + MARGIN < download.media.valid_for
        {
            return Ok(download.clone());
        }
        (entry.row.item.clone(), entry.row.quality)
    };
    let services = &hub.config;
    let download = match &*item {
        Item::Cloud(file) => Download {
            media: services.cloud.cloud_download(file).await?,
            label: Label {
                artwork: number_of(&file.song.album.artwork),
                ..Label::default()
            },
            episode: None,
        },
        item => services.playback.download(item.track(), quality).await?,
    };
    if download.media.trial.is_some() {
        let detail = "only an excerpt is offered";
        return Err(Failure::new(FailureKind::NotOffered, detail));
    }
    if download.media.size == 0 {
        return Err(Failure::new(FailureKind::Service, "an empty file"));
    }
    if let Some(entry) = hub.lists().entry(id) {
        entry.address = Some((download.clone(), Instant::now()));
    }
    Ok(download)
}

/// Pictures are named by their number.
fn number_of(artwork: &Artwork) -> u64 {
    let Artwork::Remote(address) = artwork else {
        return 0;
    };
    let name = address.rsplit('/').next().unwrap_or_default();
    let digits = name.split(|c: char| !c.is_ascii_digit()).next();
    digits.and_then(|digits| digits.parse().ok()).unwrap_or(0)
}

/// Notes what is going to come, and tells how much of it is here. That is
/// nothing if it was another file before.
fn describe(hub: &Rc<Hub>, id: JobId, media: &Media) -> Outcome<u64> {
    let done = {
        let mut lists = hub.lists();
        let row = &mut lists.entry(id).ok_or_else(gone)?.row;
        if row.size != media.size || row.md5 != media.md5 {
            row.done = 0;
        }
        row.size = media.size;
        row.md5 = media.md5.clone();
        row.done
    };
    hub.save(id);
    hub.show();
    Ok(done)
}

enum Trouble {
    /// The address, after this many bytes.
    Expired(u64),
    Failed(Failure),
}

impl<T: Into<Failure>> From<T> for Trouble {
    fn from(error: T) -> Self {
        Self::Failed(error.into())
    }
}

/// Loads what is missing of a file.
async fn load(hub: &Rc<Hub>, id: JobId, media: &Media, part: &Path) -> Result<(), Trouble> {
    let (mut done, duration) = {
        let mut lists = hub.lists();
        let row = &lists.entry(id).ok_or_else(gone)?.row;
        (row.done, row.item.duration())
    };
    let path = part.to_path_buf();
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
        Ok::<_, io::Error>((file, start))
    });
    let (mut file, start) = opened.await?;
    if start < done {
        start_over(hub, id);
        done = start;
    }
    let first = done;
    let mut failures = 0;
    while done < media.size {
        let from = done;
        let stream = hub.config.playback.audio(AudioRequest {
            media: media.clone(),
            range: from..media.size,
            duration: media.duration.unwrap_or(duration),
            purpose: Purpose::Download,
        });
        let mut stream = match stream.await {
            Ok(stream) => stream,
            Err(error) if error.kind == ErrorKind::Expired => {
                return Err(Trouble::Expired(done - first));
            }
            // It was tried more than once already.
            Err(error) => return Err(error.into()),
        };
        let failure = loop {
            let bytes = match stream.next().await {
                Some(Ok(bytes)) => bytes,
                Some(Err(error)) if error.kind == ErrorKind::Expired => {
                    return Err(Trouble::Expired(done - first));
                }
                Some(Err(error)) => break error.into(),
                None => break Failure::new(FailureKind::Service, "the file ended early"),
            };
            let left = usize::try_from(media.size - done).unwrap_or(usize::MAX);
            let bytes = &bytes[..bytes.len().min(left)];
            file.write_all(bytes)?;
            done += bytes.len() as u64;
            if hub.advance(id, bytes.len() as u64) {
                file.sync_data()?;
                hub.save(id);
            }
            if done == media.size {
                break Failure::new(FailureKind::Service, "none");
            }
        };
        if done == media.size {
            break;
        }
        if done - from >= STEADY {
            failures = 0;
        }
        failures += 1;
        if failures > RETRIES {
            // Whatever it says, the others may do better.
            return Err(Trouble::Failed(failure));
        }
        Timer::after(hub.pace.retry * failures).await;
    }
    unblock(move || file.sync_all()).await?;
    hub.save(id);
    Ok(())
}

fn digest(path: &Path) -> io::Result<String> {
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
    let digest = hash.finalize();
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// What is asked for besides the sound. The song is just as good without.
struct Extras {
    cover: Option<Vec<u8>>,
    lyrics: Option<Arc<str>>,
    album_artist: String,
}

async fn finish(
    hub: &Rc<Hub>,
    id: JobId,
    folder: &Path,
    parts: &Path,
    part: PathBuf,
    download: Download,
) -> Outcome<Downloaded> {
    let settings = hub.settings();
    let (item, replaces) = {
        let mut lists = hub.lists();
        let entry = lists.entry(id).ok_or_else(gone)?;
        entry.finishing = true;
        (entry.row.item.clone(), entry.row.replaces)
    };
    let extras = extras(hub, &item).await;
    let lyrics = extras.lyrics.clone();
    let album_artist = extras.album_artist.clone();

    // The file as it is going to be, still under another name.
    let ready = parts.join(format!("{}.new", id.0));
    let done = {
        let (item, download) = (item.clone(), download.clone());
        let (part, ready) = (part.clone(), ready.clone());
        unblock(move || dress(&item, &download, &extras, &part, &ready)).await?
    };
    let cancelled = |hub: &Rc<Hub>| hub.lists().entry(id).is_none_or(|entry| entry.cancelled);
    if cancelled(hub) {
        unblock(move || remove_part(&ready)).await;
        return Err(gone());
    }

    let extension = match (&*item, done.sealed) {
        (_, true) => "ncm".to_owned(),
        // It keeps the name that the user gave it, as far as that is known.
        (Item::Cloud(file), _) => Path::new(&*file.name)
            .extension()
            .map_or_else(String::new, |e| e.to_string_lossy().into_owned()),
        _ => String::new(),
    };
    let extension = match &*extension {
        "" => done.format.extension().unwrap_or("mp3").to_owned(),
        _ => extension,
    };
    let names = names(&item, album_artist);
    let path = naming::path(
        folder,
        &names,
        settings.file_name,
        settings.subfolders,
        done.sealed,
        &extension,
    );
    if let Some(old) = replaces.and_then(|old: DownloadId| hub.file(old)) {
        // Only now: until here something could go wrong.
        let old = super::hub::with_lyrics(vec![old.path.to_path_buf()]);
        for (_, error) in unblock(move || paths::recycle(old)).await {
            log::warn!("the old file stays beside the new one: {error}");
        }
    }
    let media = &download.media;
    let mut file = Downloaded {
        id: hub.new_download_id(),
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
        missing: false,
    };
    let mut number = 0;
    let to = loop {
        let to = naming::numbered(&path, number, &extension);
        number += 1;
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
        // The program may be stopped right after the move. Then this tells that
        // all was done.
        file.path = to.clone().into();
        if let Some(entry) = hub.lists().entry(id) {
            entry.row.last_step = Some(file.clone());
        }
        hub.save(id);
        let _ = hub.config.database.flush().await;
        let (from, target) = (done.path.clone(), to.clone());
        match unblock(move || paths::move_new(&from, &target)).await {
            Ok(()) => break to,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    };
    unblock(move || {
        if let Some(text) = lyrics {
            // One that is there already may be the user's own.
            let written = write_new(&ready, &to.with_extension("lrc"), text.as_bytes());
            if let Err(error) = written {
                log::warn!("no lyrics beside the song: {error}");
            }
        }
        remove_part(&part);
    })
    .await;
    Ok(file)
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
        use lapis_store::settings::Subfolders;
        let Item::Song(song) = item else {
            return None;
        };
        let id = song.album.id;
        if settings.subfolders != Subfolders::ArtistAlbum || id.0 == 0 {
            return None;
        }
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

fn names(item: &Item, album_artist: String) -> Names {
    let of_song = |song: &Song| Names {
        title: song.title.to_string(),
        artists: song.artists.iter().map(|a| a.name.to_string()).collect(),
        album: song.album.name.to_string(),
        album_artist,
        number: song.number,
        episode: false,
    };
    match item {
        Item::Song(song) => of_song(song),
        Item::Cloud(file) => of_song(&file.song),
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

/// Writes the tags and makes an `.ncm` file of those that have to be one.
/// `part` stays as it is: when this is interrupted, nothing is lost.
fn dress(
    item: &Item,
    download: &Download,
    extras: &Extras,
    part: &Path,
    ready: &Path,
) -> Outcome<Dressed> {
    let (media, info) = (&download.media, &download.label);
    let format = sniff(&File::open(part)?)?.unwrap_or(match media.container {
        Some(Container::Mp3) => Format::Mp3,
        Some(Container::M4a) => Format::M4a,
        Some(Container::Flac) => Format::Flac,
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
                not_the_disk(&error)?;
                log::warn!("a song stays without tags: {error}");
                untagged = true;
                Ok(false)
            }
        }
    };
    let nothing = matches!(item, Item::Cloud(file) if !file.matched);
    let path = if sealed {
        // Inside, the sound has its tags; the note and the cover are in front.
        let inside = ready.with_extension("inside");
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

/// A disk that is full is no reason to do without tags: it can be tried again.
fn not_the_disk(error: &LabelError) -> Outcome<()> {
    let Some(io) = error.io() else {
        return Ok(());
    };
    let failure = Failure::from(io::Error::from(
        io.raw_os_error()
            .map_or(io.kind(), |code| io::Error::from_raw_os_error(code).kind()),
    ));
    match failure.kind {
        FailureKind::DiskFull | FailureKind::NoPermission => Err(failure),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn a_picture_tells_its_number() {
        let number = |address: &str| number_of(&Artwork::Remote(address.into()));
        assert_eq!(number("https://p1.music.126.net/x=/109951.jpg?a=1"), 109951);
        assert_eq!(number("https://example.com/cover"), 0);
    }
}
