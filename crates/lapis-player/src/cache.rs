//! On-disk cache for complete audio files, with least-recently-used eviction.
//!
//! Every audio file has a JSON file with its metadata next to it. An audio file
//! gets its final name only after it is complete and verified and the JSON file
//! has been written. The modification time records when it was last used.
//!
//! All functions in this module block on file I/O.

use std::{
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

use lapis_audio::FileSource;
use lapis_disk::replace;
use lapis_model::{Media, Membership, Quality, Track, UserId};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::data::Data;

/// The service may offer a better quality for a track over time. After this many
/// milliseconds, a cached file below the requested quality no longer counts as
/// the best available.
const BEST_FOR: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// Must not contain any other files.
    pub dir: PathBuf,
    /// In bytes. Files in use are never evicted, even above the limit.
    pub limit: u64,
}

impl CacheConfig {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            limit: 5_000_000_000,
        }
    }
}

/// The account a file was requested for. The quality the service returns, and
/// whether it returns the full track, depend on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listener {
    pub user: UserId,
    pub membership: Membership,
}

/// The request that returned a cached file.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) struct Asked {
    pub by: Option<Listener>,
    pub quality: Quality,
    pub at: i64,
}

impl Asked {
    fn is_recent(&self, now: i64) -> bool {
        (0..BEST_FOR).contains(&now.saturating_sub(self.at))
    }
}

/// Metadata of an audio file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Meta {
    pub track: Track,
    pub quality: Quality,
    pub md5: Arc<str>,
    size: u64,
    pub bitrate: u32,
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    pub duration: Option<Duration>,
}

impl Meta {
    /// `None` for files that must not be cached: excerpts, and files without an
    /// MD5 digest, which cannot be verified.
    pub fn new(media: &Media) -> Option<Self> {
        let md5 = media.md5.clone().filter(|md5| {
            // The digest becomes part of a file name.
            md5.len() == 32 && md5.bytes().all(|byte| byte.is_ascii_hexdigit())
        })?;
        media.trial.is_none().then_some(Self {
            track: media.track,
            quality: media.quality,
            md5,
            size: media.size,
            bitrate: media.bitrate,
            gain: media.gain,
            peak: media.peak,
            duration: media.duration,
        })
    }

    fn is_same_file(&self, other: &Self) -> bool {
        (self.track, self.quality, &self.md5) == (other.track, other.quality, &other.md5)
    }

    /// Whether a request for `wanted` would return this file, judging by an
    /// earlier request.
    fn answers(&self, wanted: Quality, before: &Asked, now: i64) -> bool {
        let still = before.is_recent(now);
        self.quality == wanted || still && (self.quality..=before.quality).contains(&wanted)
    }

    fn stem(&self) -> String {
        let track = match self.track {
            Track::Song(id) => id.to_string(),
            Track::Episode(id) => format!("e{id}"),
            // Local files are never cached. Use a prefix anyway to avoid clashes.
            Track::File(id) => format!("f{id}"),
        };
        format!("{track}-{:?}-{}", self.quality, self.md5).to_lowercase()
    }
}

/// A cached file. It is not evicted while a reference to it exists.
#[derive(Debug)]
pub(crate) struct Entry {
    pub meta: Meta,
    path: PathBuf,
}

struct Slot {
    entry: Arc<Entry>,
    /// The highest-quality request of each listener. A file returned to one
    /// listener is not available to the others.
    asked: Vec<Asked>,
    used: SystemTime,
}

/// The content of the JSON file.
#[derive(Serialize)]
struct Note<'a> {
    #[serde(flatten)]
    meta: &'a Meta,
    asked: &'a [Asked],
}

#[derive(Deserialize)]
struct SavedNote {
    #[serde(flatten)]
    meta: Meta,
    asked: Vec<Asked>,
}

impl Slot {
    fn asked_by(&self, by: Option<Listener>) -> Option<&Asked> {
        self.asked.iter().find(|asked| asked.by == by)
    }

    /// Records another request that returned this file.
    fn answer(&mut self, new: Asked) -> io::Result<()> {
        match self.asked.iter_mut().find(|asked| asked.by == new.by) {
            Some(old) if old.quality > new.quality && old.is_recent(new.at) => return Ok(()),
            Some(old) => *old = new,
            None => self.asked.push(new),
        }
        write_note(&self.entry, &self.asked)
    }
}

pub(crate) struct Cache {
    dir: PathBuf,
    limit: AtomicU64,
    /// Loaded from the directory on first use.
    slots: Mutex<Option<Vec<Slot>>>,
}

impl Cache {
    pub fn new(config: CacheConfig) -> Self {
        Self {
            dir: config.dir,
            limit: config.limit.into(),
            slots: Mutex::new(None),
        }
    }

    /// Scans the directory if that has not been done yet, removes incomplete
    /// files from earlier runs and enforces the size limit.
    pub fn prepare(&self) {
        self.with(|slots| shrink(slots, self.limit()));
    }

    fn limit(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Takes effect on the next call to [`Cache::prepare`].
    pub fn set_limit(&self, limit: u64) {
        self.limit.store(limit, Ordering::Relaxed);
    }

    /// Total size of the cached files in bytes.
    pub fn size(&self) -> u64 {
        self.with(|slots| size(slots))
    }

    /// Removes all files that are not in use. Returns the remaining size in
    /// bytes.
    pub fn clear(&self) -> u64 {
        self.with(|slots| {
            shrink(slots, 0);
            size(slots)
        })
    }

    fn with<T>(&self, work: impl FnOnce(&mut Vec<Slot>) -> T) -> T {
        // The list stays consistent even if a change panics halfway through.
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        work(slots.get_or_insert_with(|| scan(&self.dir)))
    }

    /// Finds the file that a request for this track and quality would return.
    pub fn find(
        &self,
        track: Track,
        quality: Quality,
        by: Option<Listener>,
        now: i64,
    ) -> Option<Hit> {
        self.best(|slot| {
            let meta = &slot.entry.meta;
            let before = slot.asked_by(by).filter(|_| meta.track == track);
            before.is_some_and(|before| meta.answers(quality, before, now))
        })
    }

    /// Finds any file of a track that was returned to this listener before. Used
    /// when the service cannot be reached.
    pub fn find_any(&self, track: Track, by: Option<Listener>) -> Option<Hit> {
        self.best(|slot| slot.entry.meta.track == track && slot.asked_by(by).is_some())
    }

    /// Finds the file that matches a response from the service.
    pub fn find_same(&self, wanted: &Meta, asked: Asked) -> Option<Hit> {
        self.with(|slots| {
            let at = slots
                .iter()
                .position(|slot| slot.entry.meta.is_same_file(wanted))?;
            if let Err(error) = slots[at].answer(asked) {
                log::warn!("failed to update an audio cache entry: {error}");
            }
            open(slots, at)
        })
    }

    fn best(&self, fits: impl Fn(&Slot) -> bool) -> Option<Hit> {
        self.with(|slots| {
            loop {
                let fitting = slots.iter().enumerate();
                let (at, _) = fitting
                    .filter(|(_, slot)| fits(slot))
                    .max_by_key(|(_, slot)| slot.entry.meta.quality)?;
                // `open` removes files that cannot be opened from the list.
                if let Some(hit) = open(slots, at) {
                    return Some(hit);
                }
            }
        })
    }

    /// Allocates space for a file that is about to be loaded. Falls back to
    /// memory if the disk is full.
    pub fn part(&self, size: u64) -> io::Result<Data> {
        // Make room first by removing incomplete files, and files that were
        // still in use when the limit was lowered.
        self.prepare();
        // Several players may use the same directory.
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let path = self.dir.join(format!("{}-{number}.part", process::id()));
        Data::create(path, size).or_else(|error| {
            log::warn!("cannot allocate space in the audio cache: {error}");
            Data::memory(size)
        })
    }

    /// Adds a complete file to the cache. Returns `None` if it is damaged or
    /// cannot be cached.
    pub fn keep(&self, data: &Data, meta: Meta, asked: Asked) -> io::Result<Option<Arc<Entry>>> {
        if meta.size > self.limit() || !data.is_file() {
            return Ok(None);
        }
        if !data.digest()?.eq_ignore_ascii_case(&meta.md5) {
            log::warn!("checksum mismatch in a downloaded audio file");
            return Ok(None);
        }
        data.sync()?;
        self.with(|slots| {
            let same = |slot: &&mut Slot| slot.entry.meta.is_same_file(&meta);
            if let Some(slot) = slots.iter_mut().find(same) {
                slot.answer(asked)?;
                return Ok(Some(slot.entry.clone()));
            }
            let path = self.dir.join(meta.stem()).with_extension("audio");
            let entry = Arc::new(Entry { meta, path });
            let asked = vec![asked];
            write_note(&entry, &asked)?;
            data.keep_as(&entry.path)?;
            let used = SystemTime::now();
            touch(&entry.path, used);
            slots.push(Slot {
                entry: entry.clone(),
                asked,
                used,
            });
            shrink(slots, self.limit());
            Ok(Some(entry))
        })
    }

    /// Removes a file that turned out not to be playable.
    pub fn remove(&self, entry: &Entry) {
        self.with(|slots| {
            slots.retain(|slot| slot.entry.path != entry.path);
            delete(&entry.path);
        });
    }
}

fn size(slots: &[Slot]) -> u64 {
    slots.iter().map(|slot| slot.entry.meta.size).sum()
}

/// Evicts the least recently used files, except those in use.
fn shrink(slots: &mut Vec<Slot>, limit: u64) {
    let mut size = size(slots);
    slots.sort_by_key(|slot| slot.used);
    slots.retain(|slot| {
        if size <= limit || Arc::strong_count(&slot.entry) > 1 {
            return true;
        }
        size -= slot.entry.meta.size;
        delete(&slot.entry.path);
        false
    });
}

/// A cached file that has been opened for playback.
pub(crate) struct Hit {
    pub entry: Arc<Entry>,
    pub source: FileSource,
}

/// Opens a file and updates its last-used time. Removes the entry if the file is
/// missing or its size has changed.
fn open(slots: &mut Vec<Slot>, at: usize) -> Option<Hit> {
    let slot = &mut slots[at];
    let entry = slot.entry.clone();
    let source = FileSource::open(&entry.path)
        .ok()
        .filter(|_| fs::metadata(&entry.path).is_ok_and(|file| file.len() == entry.meta.size));
    match source {
        Some(source) => {
            slot.used = SystemTime::now();
            touch(&entry.path, slot.used);
            Some(Hit { entry, source })
        }
        None => {
            slots.remove(at);
            delete(&entry.path);
            None
        }
    }
}

fn scan(dir: &Path) -> Vec<Slot> {
    let mut slots = Vec::new();
    if let Err(error) = fs::create_dir_all(dir) {
        log::warn!("audio cache unavailable: {error}");
        return slots;
    }
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    for path in files.map(|file| file.path()) {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("part") if is_left_over(&path) => {
                let _ = fs::remove_file(&path);
            }
            // A partially written JSON file.
            Some("tmp") => {
                let _ = fs::remove_file(&path);
            }
            Some("audio") => match read(&path) {
                Some(slot) => slots.push(slot),
                None => delete(&path),
            },
            Some("json") if !path.with_extension("audio").exists() => delete(&path),
            _ => {}
        }
    }
    slots
}

/// Whether no process, including other players, is still loading into the file.
fn is_left_over(part: &Path) -> bool {
    let file = OpenOptions::new().write(true).open(part);
    file.is_ok_and(|file| file.try_lock().is_ok())
}

fn read(path: &Path) -> Option<Slot> {
    let note = fs::read(path.with_extension("json")).ok()?;
    let SavedNote { meta, asked } = serde_json::from_slice(&note).ok()?;
    let file = fs::metadata(path).ok()?;
    let fits = file.len() == meta.size && path.file_stem()?.to_str()? == meta.stem();
    fits.then(|| Slot {
        used: file.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        asked,
        entry: Arc::new(Entry {
            meta,
            path: path.to_owned(),
        }),
    })
}

fn write_note(entry: &Entry, asked: &[Asked]) -> io::Result<()> {
    let meta = &entry.meta;
    let json = serde_json::to_vec(&Note { meta, asked })?;
    replace(entry.path.with_extension("json"), &json)
}

/// Deletes the audio file first. If the program ends in between, the next start
/// removes the remaining JSON file.
fn delete(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(path.with_extension("json"));
}

fn touch(path: &Path, time: SystemTime) {
    // If this fails, the file is evicted too early at worst.
    let _ = OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file: File| file.set_modified(time));
}

pub(crate) fn digest(
    mut read: impl FnMut(u64, &mut [u8]) -> io::Result<usize>,
) -> io::Result<String> {
    let mut hash = Md5::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut at = 0;
    loop {
        let count = read(at, &mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        at += count as u64;
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// The playing time of a file of `size` bytes at `bitrate`.
pub(crate) fn length(size: u64, bitrate: u32) -> Option<Duration> {
    (bitrate > 0).then(|| Duration::from_secs_f64(size as f64 * 8.0 / f64::from(bitrate)))
}

#[cfg(test)]
mod tests {
    use lapis_audio::ByteSource;
    use lapis_model::{EpisodeId, SongId};

    use super::*;
    use crate::testing::md5;

    const NOW: i64 = 1_700_000_000_000;
    const QUALITY: Quality = Quality::ExHigh;

    fn media(track: Track, quality: Quality, file: &[u8]) -> Media {
        Media {
            track,
            url: "".into(),
            quality,
            container: None,
            size: file.len() as u64,
            bitrate: 320_000,
            gain: Some(-3.0),
            peak: None,
            md5: Some(md5(file).into()),
            valid_for: Duration::from_secs(1200),
            duration: None,
            trial: None,
        }
    }

    fn song(id: u64) -> Track {
        Track::Song(SongId(id))
    }

    fn asked(quality: Quality, by: Option<Listener>) -> Asked {
        let at = NOW;
        Asked { by, quality, at }
    }

    /// Caches a file of 100 bytes in the default quality.
    fn put(cache: &Cache, track: Track, asked: Asked) -> Meta {
        let file = [crate::testing::number(track) as u8; 100];
        let data = cache.part(100).unwrap();
        data.write_at(0, &file).unwrap();
        let meta = Meta::new(&media(track, QUALITY, &file)).unwrap();
        let kept = cache.keep(&data, meta.clone(), asked).unwrap();
        assert!(kept.is_some());
        meta
    }

    fn cache(dir: &tempfile::TempDir, limit: u64) -> Cache {
        Cache::new(CacheConfig {
            dir: dir.path().into(),
            limit,
        })
    }

    #[test]
    fn a_file_answers_for_the_qualities_it_was_the_best_for() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 1000);
        put(&cache, song(1), asked(Quality::HiRes, None));
        let finds = |quality, now| cache.find(song(1), quality, None, now).is_some();
        assert!(finds(QUALITY, NOW) && finds(Quality::HiRes, NOW));
        assert!(!finds(Quality::Higher, NOW) && !finds(Quality::JyMaster, NOW));
        // After `BEST_FOR`, the service may offer a better quality.
        assert!(finds(QUALITY, NOW + BEST_FOR) && !finds(Quality::HiRes, NOW + BEST_FOR));
    }

    #[test]
    fn what_one_listener_was_given_is_not_there_for_another() {
        use Quality::{HiRes, Lossless};
        let listener = |user, membership| {
            let user = UserId(user);
            Some(Listener { user, membership })
        };
        let free = listener(1, Membership::None);
        let member = listener(1, Membership::Vip);
        let other = listener(2, Membership::Vip);
        let dir = tempfile::tempdir().unwrap();
        let first = cache(&dir, 1000);
        let meta = put(&first, song(1), asked(Lossless, free));
        for by in [member, other, None] {
            assert!(first.find(song(1), QUALITY, by, NOW).is_none());
            assert!(first.find_any(song(1), by).is_none());
        }

        // The file does not have to be loaded again. A request for a lower
        // quality does not overwrite the record of a higher one.
        assert!(first.find_same(&meta, asked(HiRes, other)).is_some());
        assert!(first.find_same(&meta, asked(QUALITY, other)).is_some());
        let second = cache(&dir, 1000);
        assert!(second.find(song(1), HiRes, other, NOW).is_some());
        assert!(second.find(song(1), Lossless, free, NOW).is_some());
        assert!(second.find(song(1), HiRes, free, NOW).is_none());
        assert!(second.find_any(song(1), member).is_none());
    }

    #[test]
    fn what_was_not_used_for_longest_goes_first_but_not_what_plays() {
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 300);
        for id in 1..=3 {
            put(&cache, song(id), asked(QUALITY, None));
        }
        let has = |id| dir.path().join(cache_name(id)).exists();
        let playing = cache.find_any(song(2), None).unwrap();
        drop(cache.find_any(song(1), None));
        put(&cache, song(4), asked(QUALITY, None));
        assert!(!has(3), "3 is the least recently used");
        put(&cache, song(5), asked(QUALITY, None));
        assert!(has(2) && !has(1), "2 is older but still in use");
        assert_eq!(cache.clear(), playing.source.size());
        assert!(has(2) && !has(4) && !has(5));
    }

    fn cache_name(id: u64) -> String {
        let meta = Meta::new(&media(song(id), QUALITY, &[id as u8; 100])).unwrap();
        format!("{}.audio", meta.stem())
    }

    #[test]
    fn a_start_clears_away_what_is_not_whole_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let first = cache(&dir, 1000);
        // Another player is still loading this file.
        let data = first.part(100).unwrap();
        for id in 1..=2 {
            put(&first, song(id), asked(QUALITY, None));
        }
        let path = |name: &str| dir.path().join(name);
        fs::write(path(&cache_name(2)), "half of it").unwrap();
        let broken = ["99-0.part", "2-exhigh-00.json", "3-exhigh-00.audio"];
        for name in broken.into_iter().chain(["readme.txt"]) {
            fs::write(path(name), "x").unwrap();
        }

        let second = cache(&dir, 1000);
        second.prepare();
        assert!(broken.iter().all(|name| !path(name).exists()));
        assert!(path("readme.txt").exists());
        assert!(second.find_any(song(1), None).is_some());
        assert!(second.find_any(song(2), None).is_none());

        data.write_at(0, &[4; 100]).unwrap();
        let meta = Meta::new(&media(song(4), QUALITY, &[4; 100])).unwrap();
        let kept = first.keep(&data, meta, asked(QUALITY, None)).unwrap();
        // Others can read the file even while the player that loaded it still
        // has it open.
        assert_eq!(fs::read(&kept.unwrap().path).unwrap(), [4; 100]);
    }

    #[test]
    fn a_song_and_an_episode_can_have_the_same_number() {
        let dir = tempfile::tempdir().unwrap();
        let tracks = [song(1), Track::Episode(EpisodeId(1))];
        for track in tracks {
            put(&cache(&dir, 1000), track, asked(QUALITY, None));
        }
        for track in tracks {
            assert!(cache(&dir, 1000).find_any(track, None).is_some());
        }
    }

    #[test]
    fn a_digest_that_is_none_does_not_get_into_a_file_name() {
        let mut media = media(song(1), QUALITY, &[1; 10]);
        media.md5 = Some("../../../../../../../../../evil.".into());
        assert_eq!(Meta::new(&media), None);
    }
}
