//! Invented Japanese and Korean songs, and Chinese ones that could be mistaken
//! for them, to check the glyphs. Many of these ideographs are drawn differently
//! in Japan and in China.

use std::sync::Arc;
use std::time::Duration;

use lapis_model::{Access, AlbumRef, ArtistRef, Song, SongId};

use super::catalogue::picture;
use super::verses::Verses;

/// Id of the first song.
const FIRST: u64 = 300_000;
pub const COUNT: usize = 24;

struct Outline {
    title: &'static str,
    /// The translated title, or empty.
    meaning: &'static str,
    artists: &'static [&'static str],
    album: &'static str,
    verses: Verses,
}

const fn japanese(
    title: &'static str,
    meaning: &'static str,
    artists: &'static [&'static str],
    album: &'static str,
) -> Outline {
    Outline {
        title,
        meaning,
        artists,
        album,
        verses: Verses::Seaside,
    }
}

const fn other(
    title: &'static str,
    artists: &'static [&'static str],
    album: &'static str,
    verses: Verses,
) -> Outline {
    Outline {
        title,
        meaning: "",
        artists,
        album,
        verses,
    }
}

const SONGS: [Outline; 12] = [
    japanese(
        "角を曲がれば海",
        "转过街角就是海",
        &["よるべ航路"],
        "今日の地図",
    ),
    // The title alone does not show that it is Japanese.
    japanese("直線道路", "", &["つきかげ座"], "骨と羽根"),
    // Only the lyrics show that it is Japanese.
    japanese("誰何", "", &["三枝 遥"], "骨董海図"),
    japanese(
        "今夜、海辺で待つ",
        "今夜在海边等你",
        &["三枝 遥", "よるべ航路"],
        "潮騒",
    ),
    japanese("ガラスの骨", "玻璃之骨", &["つきかげ座"], "骨と羽根"),
    japanese("港の灯", "", &["北織 直"], "海角"),
    other("海角今夜", &["林屿"], "直到天亮", Verses::Words),
    other("骨角", &["南塔"], "海角", Verses::Words),
    other("直到海边", &["ゆきのまち"], "慢镜头", Verses::Words),
    other("誰在海角", &["陳望舒"], "今夜直達", Verses::Words),
    other("你的ありがとう", &["苏木"], "晚安", Verses::Words),
    other("바다의 문", &["하늘정원"], "골목 끝", Verses::Lines),
];

/// The song at a position of the playlist that contains them.
pub fn at(place: u64) -> SongId {
    SongId(FIRST + place)
}

fn outline(id: SongId) -> Option<(u64, &'static Outline)> {
    let number = id.0.checked_sub(FIRST)?;
    let there = number < COUNT as u64;
    there.then(|| (number, &SONGS[number as usize % SONGS.len()]))
}

pub fn verses(id: SongId) -> Option<Verses> {
    outline(id).map(|(_, song)| song.verses)
}

pub fn song(id: SongId) -> Option<Song> {
    let (number, song) = outline(id)?;
    let artist = |name: &&str| ArtistRef {
        id: None,
        name: (*name).into(),
    };
    Some(Song {
        id,
        title: song.title.into(),
        subtitle: (!song.meaning.is_empty()).then(|| Arc::from(song.meaning)),
        artists: song.artists.iter().map(artist).collect(),
        album: AlbumRef {
            id: None,
            name: song.album.into(),
            artwork: picture(300 + number),
        },
        duration: Duration::from_secs(168 + number * 7),
        disc: 1,
        number: 1 + number as u32,
        released_at: Some(1_700_000_000_000),
        in_cloud: false,
        loudness: None,
        access: Access::FREE,
    })
}
