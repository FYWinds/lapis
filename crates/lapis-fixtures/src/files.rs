//! Downloads, and a made-up cloud drive.

use std::{ops::Range, sync::Arc, time::Duration};

use bytes::Bytes;
use lapis_model::{
    Access, AlbumRef, Answer, Artwork, CloudFile, CloudFiles, CloudSpace, Container, Cursor,
    Download, EpisodeLabel, ErrorKind, FileTags, Label, Lyrics, Media, Quality, Song, SongId,
    Track, Upload,
};

use super::albums;
use super::backend::after;
use super::catalogue::{self, mix};
use super::verses::Verses;

/// How the next download or upload turns out, and what is in the cloud drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Traffic {
    #[default]
    Usual,
    /// Three of five downloads fail, each for a different reason.
    Mixed,
    Limit,
    SignedOut,
    /// The reported file sizes are too large for almost any disk.
    Large,
    /// The connection is lost halfway through.
    Breaks,
    /// 1,486 files.
    LongDrive,
    /// Less than 2 GB are left.
    LittleRoom,
    NoRoom,
    EmptyDrive,
    /// Some of the files cannot be deleted.
    Stubborn,
}

impl Traffic {
    /// Each value with its identifier and its label in the development panel.
    pub const ALL: [(Self, &str, &str); 11] = [
        (Self::Usual, "usual", "正常"),
        (Self::Mixed, "mixed", "部分下载失败，原因各不相同"),
        (Self::Limit, "limit", "下载次数用完"),
        (Self::SignedOut, "signed-out", "下载时登录失效"),
        (Self::Large, "large", "下载时磁盘空间不足"),
        (Self::Breaks, "breaks", "传输中途断网"),
        (Self::LongDrive, "long-drive", "云盘有 1486 首"),
        (Self::LittleRoom, "little-room", "云盘快满"),
        (Self::NoRoom, "no-room", "云盘已满"),
        (Self::EmptyDrive, "empty-drive", "云盘为空"),
        (Self::Stubborn, "stubborn", "云盘部分文件无法删除"),
    ];
}

/// Addresses of downloads. They are slow enough for the progress to be visible.
pub const KEPT: &str = "made-up:kept";
pub const BROKEN: &str = "made-up:breaks";

const FRAME: u64 = 1044;

/// Returns part of a silent MP3 file at 320 kbps.
pub fn silence(range: Range<u64>) -> Bytes {
    const HEAD: [u8; 4] = [0xFF, 0xFB, 0xE0, 0xC4];
    let mut part = vec![0; (range.end - range.start) as usize];
    let first = range.start / FRAME * FRAME;
    for frame in (first..range.end).step_by(FRAME as usize) {
        for (at, byte) in (frame..).zip(HEAD).filter(|(at, _)| range.contains(at)) {
            part[(at - range.start) as usize] = byte;
        }
    }
    part.into()
}

/// `size` is the size of the file, or zero to derive it from the duration.
pub fn download(
    traffic: Traffic,
    track: Track,
    quality: Quality,
    (length, size): (Duration, u64),
) -> Result<Download, ErrorKind> {
    let id = match track {
        Track::Song(id) => id.0,
        Track::Episode(id) => id.0,
        Track::File(id) => id.0,
    };
    let (mut md5, mut url) = (None, KEPT);
    match traffic {
        Traffic::Limit => return Err(ErrorKind::Limit),
        Traffic::SignedOut => return Err(ErrorKind::SignedOut),
        Traffic::Breaks => url = BROKEN,
        Traffic::Mixed => match mix(id) % 5 {
            0 => return Err(ErrorKind::Denied),
            1 => md5 = Some("0123456789abcdef0123456789abcdef".into()),
            2 => return Err(ErrorKind::Server),
            _ => {}
        },
        _ => {}
    }
    let size = match size {
        _ if traffic == Traffic::Large => 1 << 40,
        0 => length.as_secs() * 40_000,
        size => size,
    };
    Ok(Download {
        media: Media {
            track,
            url: url.into(),
            quality: quality.min(Quality::HiRes),
            container: Some(Container::Mp3),
            size: size - size % FRAME,
            bitrate: 320_000,
            gain: None,
            peak: None,
            md5,
            valid_for: Duration::from_secs(20 * 60),
            duration: Some(length),
            trial: None,
        },
        label: Label::default(),
        episode: matches!(track, Track::Episode(_)).then(|| EpisodeLabel {
            sound: SongId(id),
            brand: "".into(),
            serial: 1,
            podcast_description: "".into(),
            category: 0,
            category_name: "".into(),
            podcast_fee: 0,
            podcast_fee_scope: 0,
        }),
    })
}

/// Finds a song in the catalog for about three quarters of the files.
pub fn identified(files: &[FileTags]) -> Vec<Option<Song>> {
    let songs = files.iter().map(|file| {
        let dice = file
            .title
            .bytes()
            .fold(7, |sum, byte| mix(sum ^ u64::from(byte)));
        (!dice.is_multiple_of(4)).then(|| catalogue::some_song(dice))?
    });
    songs.collect()
}

const GB: u64 = 1024 * 1024 * 1024;
const CAPACITY: u64 = 60 * GB;
const PAGE: usize = 200;

/// The cloud drive of the account that is signed in.
#[derive(Default)]
pub struct Drive {
    files: Vec<CloudFile>,
    /// The value that `files` was generated for.
    filled: Option<Traffic>,
    uploads: u64,
}

fn recording(number: u64, title: &str, length: Duration) -> Song {
    Song {
        id: SongId(8_000_000_000 + number),
        title: title.into(),
        subtitle: None,
        artists: Arc::new([]),
        album: AlbumRef {
            id: None,
            name: "".into(),
            artwork: Artwork::None,
        },
        duration: length,
        disc: 0,
        number: 0,
        released_at: None,
        in_cloud: true,
        loudness: None,
        access: Access::FREE,
    }
}

fn file(number: u64, now: i64) -> CloudFile {
    let dice = mix(number + 77);
    let known = (number % 9 != 4)
        .then(|| catalogue::some_song(dice))
        .flatten();
    let is_flac = !number.is_multiple_of(3);
    let (kind, bitrate) = if is_flac {
        ("flac", 912_000)
    } else {
        ("mp3", 320_000)
    };
    let matched = known.is_some();
    let song = known.unwrap_or_else(|| {
        let length = Duration::from_secs(140 + dice % 200);
        recording(number, &format!("录音 {number}"), length)
    });
    let song = Song {
        in_cloud: true,
        loudness: None,
        access: Access::FREE,
        ..song
    };
    let name = match song.artists.first() {
        Some(artist) => format!("{} - {}.{kind}", artist.name, song.title),
        None => format!("REC_{number:04}.{kind}"),
    };
    CloudFile {
        size: song.duration.as_secs() * u64::from(bitrate) / 8,
        song,
        matched,
        name: name.into(),
        bitrate,
        added_at: Some(now - number as i64 * 9 * 3_600_000),
    }
}

impl Drive {
    pub fn fill(&mut self, traffic: Traffic, now: i64) {
        // Only these affect the contents of the drive.
        let wanted = match traffic {
            Traffic::LongDrive
            | Traffic::LittleRoom
            | Traffic::NoRoom
            | Traffic::EmptyDrive
            | Traffic::Stubborn => traffic,
            _ => Traffic::Usual,
        };
        if self.filled == Some(wanted) {
            return;
        }
        self.filled = Some(wanted);
        let count = match wanted {
            Traffic::EmptyDrive => 0,
            Traffic::LongDrive | Traffic::LittleRoom | Traffic::NoRoom => 1_486,
            _ => 82,
        };
        let mut files: Vec<CloudFile> = Vec::with_capacity(count);
        let mut there = std::collections::HashSet::new();
        for number in 0.. {
            if files.len() == count {
                break;
            }
            let file = file(number, now);
            if there.insert(file.song.id) {
                files.push(file);
            }
        }
        let room = match wanted {
            Traffic::LittleRoom => 760 * 1024 * 1024,
            Traffic::NoRoom => 1024 * 1024,
            _ => u64::MAX,
        };
        if room < CAPACITY {
            // Scale the file sizes to fill the drive.
            let sum: u64 = files.iter().map(|file| file.size).sum();
            let times = (CAPACITY - room) as f64 / sum as f64;
            for file in &mut files {
                file.size = (file.size as f64 * times) as u64;
                file.bitrate = (f64::from(file.bitrate) * times) as u32;
            }
        }
        self.files = files;
    }

    fn used(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    pub fn list(&mut self, traffic: Traffic, from: Option<&Cursor>, now: i64) -> CloudFiles {
        self.fill(traffic, now);
        let files = self.files.clone();
        CloudFiles {
            page: albums::paged(files, from, PAGE),
            space: CloudSpace {
                used: self.used(),
                capacity: CAPACITY,
            },
        }
    }

    /// Returns the songs that could not be deleted.
    pub fn delete(&mut self, traffic: Traffic, songs: &[SongId]) -> Vec<SongId> {
        let stay: Vec<SongId> = if traffic == Traffic::Stubborn {
            songs.iter().take(3).copied().collect()
        } else {
            Vec::new()
        };
        let goes = |id: &SongId| songs.contains(id) && !stay.contains(id);
        self.files.retain(|file| !goes(&file.song.id));
        stay
    }

    pub fn has_room(&self, size: u64) -> bool {
        self.used() + size <= CAPACITY
    }

    /// Adds a file after its upload.
    pub fn take(&mut self, upload: &Upload, size: u64, now: i64) -> CloudFile {
        self.uploads += 1;
        let name = upload
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let dice = name.bytes().fold(3, |sum, byte| mix(sum ^ u64::from(byte)));
        let is_known = !name.contains("现场");
        let found = is_known.then(|| catalogue::some_song(dice)).flatten();
        let matched = found.is_some();
        let song = found.unwrap_or_else(|| {
            let title = &*upload.tags.title;
            let title = if title.is_empty() { &*name } else { title };
            recording(500_000 + self.uploads, title, upload.tags.duration)
        });
        let file = CloudFile {
            song: Song {
                in_cloud: true,
                loudness: None,
                access: Access::FREE,
                ..song
            },
            matched,
            name: name.into(),
            size,
            bitrate: upload.bitrate,
            added_at: Some(now),
        };
        self.files.retain(|other| other.song.id != file.song.id);
        self.files.insert(0, file.clone());
        file
    }
}

pub fn lyric_text(song: SongId) -> Answer<Option<Arc<str>>> {
    after(100, move || {
        let Some(Ok(Lyrics::Written(sheet))) = Verses::default().lyrics(song) else {
            return Ok(None);
        };
        let lines = sheet.lines.iter().map(|line| {
            let at = line.start.as_secs();
            format!("[{:02}:{:02}.00]{}\n", at / 60, at % 60, line.text)
        });
        Ok(Some(lines.collect::<String>().into()))
    })
}
