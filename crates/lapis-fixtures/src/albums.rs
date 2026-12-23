//! Invented albums and artists. The first ones each show a special case; the
//! others are derived from their id.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::time::Duration;

use lapis_model::{
    Access, Album, AlbumId, AlbumKind, AlbumRef, AlbumStats, AlbumSummary, Artist, ArtistId,
    ArtistRef, ArtistSummary, Artwork, Block, Cursor, Page, Playability, Quality, Song, SongId,
    Tag, Thread,
};

use super::backend::now;
use super::catalogue::{self, mix, picture};

const DAY: i64 = 86_400_000;

/// Ids of songs on albums start here. They contain the id of the album, the disc
/// and the track number.
const SONGS: u64 = 1_000_000;
/// Ids of albums that belong to one artist start here. They contain the id of
/// the artist.
const OWN: u64 = 10_000;
/// Number of regular artists. The ids after them are special cases.
const USUAL: u64 = 18;

const MANY_DISCS: u64 = 3;
const COMPILATION: u64 = 4;
const FOR_SALE: u64 = 5;
const BOUGHT: u64 = 6;
const EARLY: u64 = 7;
const FOR_SALE_EARLY: u64 = 8;
const NO_COVER: u64 = 9;
const NO_SONGS: u64 = 10;
const UNKNOWN: u64 = 11;
const NO_WORDS: u64 = 12;
const LONG_NAME: u64 = 13;

/// The artist with hundreds of albums.
const PROLIFIC: u64 = 3;

const WORDS: &str = "写于去年冬天到今年夏天。那段时间住在河边，晚上能听见船开过去的声音，很多歌的开头就是那样来的。\n录音没有去棚里，大部分是在家里的客厅完成的，所以仔细听能听到冰箱、楼上的脚步和一只不肯安静的猫。混音的时候想过要不要去掉，最后都留下了。\n最后一首是录完以后才写的。那天所有人都已经回去了，只剩下一把没有收起来的吉他。";

const EXTRA: [(&str, &str); 6] = [
    ("单曲一枚", ""),
    ("还没开口", ""),
    (
        "The Extraordinarily Long Winded Orchestra of the North",
        "北方超长管弦乐团",
    ),
    ("雪地", "Snowfield"),
    ("夜行", "Nightwalk"),
    ("Midnight Parade Club", "午夜游行俱乐部"),
];

/// The name and the alias of an artist. The alias can be empty.
fn name(artist: u64) -> (&'static str, &'static str) {
    match artist.checked_sub(USUAL + 1) {
        Some(extra) => EXTRA[extra as usize % EXTRA.len()],
        None => (catalogue::artist_name(artist), ""),
    }
}

fn credit(artist: u64) -> ArtistRef {
    ArtistRef {
        id: Some(ArtistId(artist)),
        name: name(artist).0.into(),
    }
}

/// Number of albums an artist has in addition to those that the regular songs
/// are on.
fn own_albums(artist: u64) -> u64 {
    match artist {
        PROLIFIC => 236,
        19 => 1,
        20 => 0,
        21.. => 6,
        _ => 0,
    }
}

fn artist_of(album: u64) -> u64 {
    match album.checked_sub(OWN) {
        Some(own) => own / 1_000,
        None => catalogue::album_artist(album),
    }
}

/// The number of songs on each disc.
fn discs(album: u64) -> Vec<u64> {
    let dice = mix(album + 5);
    match album {
        1 => vec![14],
        MANY_DISCS => vec![14, 10, 8],
        NO_SONGS => vec![],
        COMPILATION => vec![12],
        FOR_SALE | BOUGHT | EARLY | FOR_SALE_EARLY => vec![10],
        _ => match kind(album) {
            AlbumKind::Single => vec![1],
            AlbumKind::Ep => vec![3 + dice % 3],
            _ => vec![8 + dice % 6],
        },
    }
}

fn kind(album: u64) -> AlbumKind {
    match album {
        ..=10 | UNKNOWN | LONG_NAME => AlbumKind::Album,
        NO_WORDS => AlbumKind::Ep,
        _ => match mix(album + 3) % 7 {
            0..=2 => AlbumKind::Album,
            3 | 4 => AlbumKind::Ep,
            5 => AlbumKind::Single,
            _ => AlbumKind::Other("现场".into()),
        },
    }
}

fn unreleased(album: u64) -> u64 {
    match album {
        EARLY | FOR_SALE_EARLY => 4,
        _ => 0,
    }
}

fn reference(album: u64) -> AlbumRef {
    let known = match album.checked_sub(OWN) {
        Some(own) => {
            let dice = mix(own);
            AlbumRef {
                id: Some(AlbumId(album)),
                name: catalogue::title(dice).into(),
                artwork: picture(400 + own % 977),
            }
        }
        None => catalogue::album_ref(album - 1),
    };
    match album {
        NO_COVER => AlbumRef {
            artwork: Artwork::None,
            ..known
        },
        LONG_NAME => AlbumRef {
            name: "一张名字很长很长的专辑：献给所有在末班车上睡着又在终点站被叫醒的人（十周年纪念再版）".into(),
            ..known
        },
        _ => known,
    }
}

/// The newest album came out a few weeks ago.
fn released_at(album: u64) -> i64 {
    let own = album.checked_sub(OWN).map(|own| (own % 1_000, 17));
    let (place, every) = own.unwrap_or((album, 31));
    now() - 12 * DAY - (place * every) as i64 * DAY
}

fn album_artists(album: u64) -> Arc<[ArtistRef]> {
    let artist = artist_of(album);
    match album {
        COMPILATION => [ArtistRef {
            id: None,
            name: "群星".into(),
        }]
        .into(),
        NO_COVER | MANY_DISCS => [credit(artist), credit(1 + artist % USUAL)].into(),
        _ => [credit(artist)].into(),
    }
}

pub fn summary(id: AlbumId) -> AlbumSummary {
    let AlbumRef { name, artwork, .. } = reference(id.0);
    AlbumSummary {
        id,
        title: name,
        artwork,
        artists: album_artists(id.0),
        kind: Some(kind(id.0)),
        released_at: Some(released_at(id.0)),
    }
}

/// The song of an album with this id.
pub fn song(id: SongId) -> Option<Song> {
    let number = id.0.checked_sub(SONGS)?;
    let (album, disc, place) = (number / 10_000, number / 1_000 % 10, number % 1_000);
    let dice = mix(number);
    let artist = artist_of(album);
    let guest = credit(1 + (artist + 3 + dice % 11) % USUAL);
    let artists: Arc<[ArtistRef]> = match album {
        COMPILATION => [guest].into(),
        2 => [credit(artist)].into(),
        _ if dice.is_multiple_of(5) => [credit(artist), guest].into(),
        _ => [credit(artist)].into(),
    };
    let count: u64 = discs(album).iter().sum();
    let is_early = disc == 1 && place > count - unreleased(album).min(count);
    let access = match album {
        _ if is_early => Access {
            play: Playability::Blocked(Block::Unreleased),
            greyed: true,
            ..Access::FREE
        },
        FOR_SALE | FOR_SALE_EARLY => Access {
            tag: Some(if place.is_multiple_of(3) {
                Tag::Paid
            } else {
                Tag::Trial
            }),
            play: if place.is_multiple_of(3) {
                Playability::Blocked(Block::Payment)
            } else {
                Playability::Playable
            },
            ..Access::FREE
        },
        BOUGHT => Access {
            tag: Some(Tag::Paid),
            ..Access::FREE
        },
        _ => match dice % 17 {
            3 => Access {
                play: Playability::Blocked(Block::NoCopyright),
                greyed: true,
                ..Access::FREE
            },
            5 | 6 => Access {
                tag: Some(Tag::Vip),
                ..Access::FREE
            },
            _ => Access::FREE,
        },
    };
    let best = Some(match (dice >> 40) % 3 {
        0 => Quality::ExHigh,
        1 => Quality::Lossless,
        _ => Quality::HiRes,
    });
    let hears = best.filter(|_| access.play == Playability::Playable);
    Some(Song {
        id,
        title: catalogue::title(dice).into(),
        subtitle: dice.is_multiple_of(9).then(|| "Demo".into()),
        artists,
        album: reference(album),
        duration: Duration::from_secs(95 + (dice >> 30) % 260),
        disc: disc as u32,
        number: place as u32,
        released_at: Some(released_at(album)),
        in_cloud: false,
        loudness: None,
        access: Access {
            best,
            hears,
            // Some playable songs cannot be downloaded.
            keeps: hears.filter(|_| !dice.is_multiple_of(11)),
            ..access
        },
    })
}

fn songs(album: u64) -> Vec<Song> {
    (discs(album).into_iter().zip(1..))
        .flat_map(|(count, disc)| (1..=count).map(move |place| (disc, place)))
        .filter_map(|(disc, place)| song(SongId(SONGS + album * 10_000 + disc * 1_000 + place)))
        .collect()
}

pub fn album(id: AlbumId, kept: &Kept<AlbumId>) -> Option<Album> {
    if id.0 == 0 || (id.0 > catalogue::ALBUMS && id.0 < OWN) {
        return None;
    }
    let dice = mix(id.0 + 11);
    let is_plain = matches!(id.0, NO_WORDS | NO_COVER);
    let saves = 100 + dice % 90_000;
    Some(Album {
        summary: summary(id),
        description: (!is_plain).then(|| WORDS.into()),
        company: (!is_plain).then(|| "河边唱片".into()),
        songs: songs(id.0),
        unreleased: unreleased(id.0) as u32,
        bought: match id.0 {
            FOR_SALE | FOR_SALE_EARLY => Some(false),
            BOUGHT => Some(true),
            _ => None,
        },
        stats: (id.0 != UNKNOWN).then(|| AlbumStats {
            saved: kept.has(id),
            save_count: saves,
            share_count: saves / 14,
            comment_count: super::talk::count(Thread::Album(id)).0,
        }),
    })
}

/// Newest first.
fn albums_of(artist: u64) -> Vec<AlbumId> {
    let own = (0..own_albums(artist)).map(|place| OWN + artist * 1_000 + place);
    let shared = (1..=catalogue::ALBUMS)
        .filter(|&album| album != COMPILATION && catalogue::album_artist(album) == artist);
    let mut all: Vec<u64> = own.chain(shared).collect();
    all.sort_by_key(|&album| std::cmp::Reverse(released_at(album)));
    all.into_iter().map(AlbumId).collect()
}

/// Most played first, simulated with an arbitrary but fixed order.
fn songs_of(artist: u64) -> Vec<Song> {
    let mut all: Vec<_> = albums_of(artist)
        .iter()
        .flat_map(|id| songs(id.0))
        .collect();
    all.sort_by_key(|song| mix(song.id.0));
    all
}

pub fn artist_summary(id: ArtistId) -> ArtistSummary {
    let (name, alias) = name(id.0);
    let alias = match id.0 {
        2 => "单声道港口",
        6 => "Southern Tower",
        _ => alias,
    };
    ArtistSummary {
        id,
        name: name.into(),
        subtitle: (!alias.is_empty()).then(|| alias.into()),
        artwork: match id.0 {
            22 => picture("white"),
            23 => picture("black"),
            19 | 7 | 14 => Artwork::None,
            _ => picture(300 + id.0),
        },
        album_count: albums_of(id.0).len() as u32,
    }
}

pub fn artist(id: ArtistId, kept: &Kept<ArtistId>) -> Option<Artist> {
    if id.0 == 0 || id.0 > USUAL + EXTRA.len() as u64 {
        return None;
    }
    let summary = artist_summary(id);
    let songs = songs_of(id.0);
    let introduction = match id.0 {
        20 | 7 => None,
        1 => Some(
            "合成器流行，夜里听刚好。二〇一四年从一间租来的录音室开始，最早的几首歌只刻了三十张碟。后来换过两次名字，成员也来来去去，留下来的只有那台一直没有修好的磁带机。\n喜欢把城市里的声音放进歌里：地铁关门、雨打在空调外机上、凌晨的扫地车。现场很少说话，一首接一首地弹完就走。",
        ),
        _ => Some(
            "从河边的客厅里开始写歌，写了很多年。最近在准备下一张专辑，进度比预计的慢，但比想象中的好。",
        ),
    };
    Some(Artist {
        photo: summary.artwork.clone(),
        aliases: match id.0 {
            2 => ["单声道港口", "MH"].map(Arc::from).into(),
            _ => summary.subtitle.clone().into_iter().collect(),
        },
        introduction: introduction.map(Arc::from),
        song_count: songs.len() as u32,
        followed: kept.has(id),
        top_songs: songs.into_iter().take(50).collect(),
        summary,
    })
}

pub fn artist_songs(id: ArtistId, from: Option<&Cursor>) -> Page<Song> {
    paged(songs_of(id.0), from, 100)
}

pub fn artist_albums(id: ArtistId, from: Option<&Cursor>) -> Page<AlbumSummary> {
    let all = albums_of(id.0).into_iter().map(summary).collect();
    paged(all, from, 30)
}

pub fn similar_artists(id: ArtistId) -> Vec<ArtistSummary> {
    let others = (1..10).map(|step| 1 + (id.0 + step * 5) % USUAL);
    let others = others.filter(|other| *other != id.0);
    others
        .map(|other| artist_summary(ArtistId(other)))
        .collect()
}

/// Returns one page of a complete list.
pub fn paged<T>(all: Vec<T>, from: Option<&Cursor>, size: usize) -> Page<T> {
    let start = from.and_then(|from| from.as_str().parse().ok());
    let (start, count) = (start.unwrap_or(0), all.len());
    let end = (start + size).min(count);
    Page {
        items: all.into_iter().skip(start).take(size).collect(),
        total: Some(count as u32),
        next: (end < count).then(|| Cursor::new(end.to_string())),
    }
}

/// The contents of a collection: the initial items and the changes since then.
#[derive(Clone)]
pub struct Kept<T> {
    /// Newest first.
    first: Vec<T>,
    since: Vec<T>,
    changed: HashMap<T, bool>,
}

impl<T: Copy + Eq + Hash> Kept<T> {
    pub fn new(first: impl Iterator<Item = T>) -> Self {
        Self {
            first: first.collect(),
            since: Vec::new(),
            changed: HashMap::new(),
        }
    }

    pub fn has(&self, id: T) -> bool {
        let changed = self.changed.get(&id).copied();
        changed.unwrap_or_else(|| self.first.contains(&id))
    }

    /// An item that is added again returns to its old position.
    pub fn set(&mut self, id: T, on: bool) {
        if on && !self.first.contains(&id) && !self.since.contains(&id) {
            self.since.insert(0, id);
        }
        self.changed.insert(id, on);
    }

    pub fn all(&self) -> Vec<T> {
        let all = self.since.iter().chain(&self.first);
        all.copied().filter(|&id| self.has(id)).collect()
    }
}

impl Default for Kept<AlbumId> {
    fn default() -> Self {
        // 11 has no factor in common with the number of albums, so no album
        // occurs twice.
        Self::new((0..64).map(|place| AlbumId(1 + place * 11 % catalogue::ALBUMS)))
    }
}

impl Default for Kept<ArtistId> {
    fn default() -> Self {
        Self::new(
            [2, 5, 1, 3, 9, 11, 7, 14, 21, 16, 17]
                .map(ArtistId)
                .into_iter(),
        )
    }
}
