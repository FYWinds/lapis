//! Complete audio files on disk, the ones not heard for longest going first.
//!
//! Every file has a small one beside it that tells what it is. A file is only
//! there under its final name once it is complete and verified, and after the
//! small one. How long ago it was used is its time of modification.
//!
//! Everything here reads and writes files while the caller waits.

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
use lapis_model::{Media, Quality, Track};
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};

use crate::data::Data;

/// The service may have something better for a track by now. After this many
/// milliseconds a file of less quality than wanted is no longer taken for the
/// best there is.
const BEST_FOR: i64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
pub struct CacheConfig {
    /// Holds nothing else.
    pub dir: PathBuf,
    /// Bytes. What plays stays, even if that is more.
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

/// What is known about a file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Meta {
    pub track: Track,
    pub quality: Quality,
    /// The highest quality that this file was the answer to, and when.
    asked: Quality,
    asked_at: i64,
    md5: Arc<str>,
    size: u64,
    pub bitrate: u32,
    pub gain: Option<f32>,
    pub peak: Option<f32>,
    pub duration: Option<Duration>,
}

impl Meta {
    /// `None` for what must not be kept: an excerpt is not the song, and
    /// without a digest nobody can tell whether the file is right.
    pub fn new(media: &Media, asked: Quality, now: i64) -> Option<Self> {
        let md5 = media.md5.clone().filter(|md5| {
            // It becomes part of a file name.
            md5.len() == 32 && md5.bytes().all(|byte| byte.is_ascii_hexdigit())
        })?;
        media.trial.is_none().then_some(Self {
            track: media.track,
            quality: media.quality,
            asked,
            asked_at: now,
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

    /// Whether asking for this quality would lead to this file.
    fn answers(&self, wanted: Quality, now: i64) -> bool {
        let still = (0..BEST_FOR).contains(&now.saturating_sub(self.asked_at));
        self.quality == wanted || still && (self.quality..=self.asked).contains(&wanted)
    }

    fn stem(&self) -> String {
        let track = match self.track {
            Track::Song(id) => id.to_string(),
            Track::Episode(id) => format!("e{id}"),
            // Never comes here, and must not look like the others if it did.
            Track::File(id) => format!("f{id}"),
        };
        format!("{track}-{:?}-{}", self.quality, self.md5).to_lowercase()
    }
}

/// A file in the cache. It stays there as long as somebody holds this.
#[derive(Debug)]
pub(crate) struct Entry {
    pub meta: Meta,
    path: PathBuf,
}

struct Slot {
    entry: Arc<Entry>,
    used: SystemTime,
}

pub(crate) struct Cache {
    dir: PathBuf,
    limit: u64,
    /// Read from the directory when it is first needed.
    slots: Mutex<Option<Vec<Slot>>>,
}

impl Cache {
    pub fn new(config: CacheConfig) -> Self {
        Self {
            dir: config.dir,
            limit: config.limit,
            slots: Mutex::new(None),
        }
    }

    /// Reads the directory, unless that was done, and removes what an earlier
    /// run left unfinished.
    pub fn prepare(&self) {
        self.with(|_| ());
    }

    fn with<T>(&self, work: impl FnOnce(&mut Vec<Slot>) -> T) -> T {
        // Every step of a change leaves the list usable.
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        work(slots.get_or_insert_with(|| scan(&self.dir)))
    }

    /// The file that asking for a track in this quality would lead to.
    pub fn find(&self, track: Track, quality: Quality, now: i64) -> Option<Hit> {
        self.best(|meta| meta.track == track && meta.answers(quality, now))
    }

    /// Any file of a track, for when there is no asking.
    pub fn find_any(&self, track: Track) -> Option<Hit> {
        self.best(|meta| meta.track == track)
    }

    /// Exactly this file. It is noted that it was the answer once more.
    pub fn find_same(&self, wanted: &Meta) -> Option<Hit> {
        self.with(|slots| {
            let at = slots
                .iter()
                .position(|slot| slot.entry.meta.is_same_file(wanted))?;
            let old = &slots[at].entry;
            // Whoever holds the old one would no longer keep the file here.
            if wanted.asked >= old.meta.asked && Arc::strong_count(old) == 1 {
                let entry = Entry {
                    meta: wanted.clone(),
                    path: old.path.clone(),
                };
                if write_meta(&entry).is_ok() {
                    slots[at].entry = Arc::new(entry);
                }
            }
            open(slots, at)
        })
    }

    fn best(&self, fits: impl Fn(&Meta) -> bool) -> Option<Hit> {
        self.with(|slots| {
            loop {
                let fitting = slots.iter().enumerate();
                let (at, _) = fitting
                    .filter(|(_, slot)| fits(&slot.entry.meta))
                    .max_by_key(|(_, slot)| slot.entry.meta.quality)?;
                // One that cannot be opened is gone from the list.
                if let Some(hit) = open(slots, at) {
                    return Some(hit);
                }
            }
        })
    }

    /// Room for a file that is about to be loaded. In memory if the disk has
    /// none.
    pub fn part(&self, size: u64) -> Data {
        // Not before unfinished files were cleared away.
        self.prepare();
        // More than one player may use the same directory.
        static NUMBER: AtomicU64 = AtomicU64::new(0);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let path = self.dir.join(format!("{}-{number}.part", process::id()));
        Data::create(path, size).unwrap_or_else(|error| {
            log::warn!("no room in the audio cache: {error}");
            Data::memory(size)
        })
    }

    /// Takes a complete file in. `None` if it is not what it should be, or
    /// cannot be kept.
    pub fn keep(&self, data: &Data, meta: Meta) -> io::Result<Option<Arc<Entry>>> {
        if meta.size > self.limit || !data.is_file() {
            return Ok(None);
        }
        if !data.digest()?.eq_ignore_ascii_case(&meta.md5) {
            log::warn!("an audio file arrived damaged");
            return Ok(None);
        }
        data.sync()?;
        self.with(|slots| {
            let same = |slot: &&Slot| slot.entry.meta.is_same_file(&meta);
            if let Some(slot) = slots.iter().find(same) {
                return Ok(Some(slot.entry.clone()));
            }
            let path = self.dir.join(meta.stem()).with_extension("audio");
            let entry = Arc::new(Entry { meta, path });
            write_meta(&entry)?;
            data.keep_as(&entry.path)?;
            let used = SystemTime::now();
            touch(&entry.path, used);
            slots.push(Slot {
                entry: entry.clone(),
                used,
            });
            self.evict(slots);
            Ok(Some(entry))
        })
    }

    /// Removes a file that turned out not to play.
    pub fn remove(&self, entry: &Entry) {
        self.with(|slots| {
            slots.retain(|slot| slot.entry.path != entry.path);
            delete(&entry.path);
        });
    }

    fn evict(&self, slots: &mut Vec<Slot>) {
        let mut size: u64 = slots.iter().map(|slot| slot.entry.meta.size).sum();
        slots.sort_by_key(|slot| slot.used);
        slots.retain(|slot| {
            if size <= self.limit || Arc::strong_count(&slot.entry) > 1 {
                return true;
            }
            size -= slot.entry.meta.size;
            delete(&slot.entry.path);
            false
        });
    }
}

/// A file in the cache, open to be played.
pub(crate) struct Hit {
    pub entry: Arc<Entry>,
    pub source: FileSource,
}

/// Opens a file and notes that it was used. Takes it out if it is not there as
/// it was left.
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
        log::warn!("no audio cache: {error}");
        return slots;
    }
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    for path in files.map(|file| file.path()) {
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("part") => {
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

fn read(path: &Path) -> Option<Slot> {
    let meta: Meta = serde_json::from_slice(&fs::read(path.with_extension("json")).ok()?).ok()?;
    let file = fs::metadata(path).ok()?;
    let fits = file.len() == meta.size && path.file_stem()?.to_str()? == meta.stem();
    fits.then(|| Slot {
        used: file.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        entry: Arc::new(Entry {
            meta,
            path: path.to_owned(),
        }),
    })
}

fn write_meta(entry: &Entry) -> io::Result<()> {
    let json = serde_json::to_vec(&entry.meta)?;
    fs::write(entry.path.with_extension("json"), json)
}

/// The audio file goes first: without the other one it would be removed at the
/// next start, the other way round it would be found.
fn delete(path: &Path) {
    let _ = fs::remove_file(path);
    let _ = fs::remove_file(path.with_extension("json"));
}

fn touch(path: &Path, time: SystemTime) {
    // At worst it is thrown out too early.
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

/// How long a file of `size` bytes plays at `bitrate`.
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

    fn media(id: u64, quality: Quality, file: &[u8]) -> Media {
        Media {
            track: song(id),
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

    fn put(cache: &Cache, song: u64, quality: Quality, asked: Quality) {
        let file = [song as u8; 100];
        let data = cache.part(100);
        data.write_at(0, &file).unwrap();
        let meta = Meta::new(&media(song, quality, &file), asked, NOW).unwrap();
        assert!(cache.keep(&data, meta).unwrap().is_some());
    }

    fn cache(dir: &tempfile::TempDir, limit: u64) -> Cache {
        Cache::new(CacheConfig {
            dir: dir.path().into(),
            limit,
        })
    }

    #[test]
    fn a_file_answers_for_the_qualities_it_was_the_best_for() {
        use Quality::{ExHigh, HiRes, Higher, JyMaster, Lossless};
        let dir = tempfile::tempdir().unwrap();
        let cache = cache(&dir, 1000);
        put(&cache, 1, ExHigh, HiRes);
        put(&cache, 2, ExHigh, ExHigh);
        let finds = |id, quality, now| cache.find(song(id), quality, now).is_some();
        assert!(finds(1, ExHigh, NOW) && finds(1, Lossless, NOW) && finds(1, HiRes, NOW));
        assert!(!finds(1, Higher, NOW) && !finds(1, JyMaster, NOW));
        assert!(finds(2, ExHigh, NOW) && !finds(2, Lossless, NOW));
        // After a while there may be something better.
        assert!(finds(1, ExHigh, NOW + BEST_FOR) && !finds(1, HiRes, NOW + BEST_FOR));
        assert!(!finds(3, ExHigh, NOW));

        put(&cache, 1, Lossless, Lossless);
        let best = cache.find_any(song(1)).unwrap();
        assert_eq!(best.entry.meta.quality, Lossless);
    }

    #[test]
    fn what_was_not_used_for_longest_goes_first_but_not_what_plays() {
        let dir = tempfile::tempdir().unwrap();
        let quality = Quality::ExHigh;
        let has = |song: u64| {
            dir.path().read_dir().unwrap().any(|file| {
                let name = file.unwrap().file_name();
                name.to_str().unwrap().starts_with(&format!("{song}-"))
            })
        };
        let first = cache(&dir, 300);
        for song in 1..=3 {
            put(&first, song, quality, quality);
        }
        let playing = first.find(song(2), quality, NOW).unwrap();
        drop(first.find(song(1), quality, NOW));
        put(&first, 4, quality, quality);
        assert!(!has(3), "3 was used before 1 and 2");
        put(&first, 5, quality, quality);
        assert!(has(2) && !has(1), "2 is older, but plays");
        assert_eq!(playing.source.size(), 100);
        drop((playing, first));

        // The order is known after the next start, too.
        let second = cache(&dir, 300);
        put(&second, 6, quality, quality);
        assert!(!has(2));
        assert!([4, 5, 6].iter().all(|song| has(*song)));
    }

    #[test]
    fn a_song_and_an_episode_can_have_the_same_number() {
        let dir = tempfile::tempdir().unwrap();
        let quality = Quality::ExHigh;
        let first = cache(&dir, 1000);
        put(&first, 1, quality, quality);
        let episode = Track::Episode(EpisodeId(1));
        assert!(first.find_any(episode).is_none());
        let data = first.part(100);
        data.write_at(0, &[1; 100]).unwrap();
        let media = Media {
            track: episode,
            ..media(1, quality, &[1; 100])
        };
        let meta = Meta::new(&media, quality, NOW).unwrap();
        assert!(first.keep(&data, meta).unwrap().is_some());
        drop(first);

        let second = cache(&dir, 1000);
        for track in [song(1), episode] {
            let found = second.find(track, quality, NOW).unwrap();
            assert_eq!(found.entry.meta.track, track);
        }
    }

    #[test]
    fn a_digest_that_is_none_does_not_get_into_a_file_name() {
        let mut media = media(1, Quality::ExHigh, &[1; 10]);
        media.md5 = Some("../../../../../../../../../evil.".into());
        assert_eq!(Meta::new(&media, Quality::ExHigh, NOW), None);
    }
}
