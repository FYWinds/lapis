//! The invented songs and playlists. Everything follows from its number, so it
//! is the same on every run and nothing has to be kept.

use std::sync::Arc;
use std::time::Duration;

use lapis_model::{
    Access, AlbumId, AlbumRef, ArtistId, ArtistRef, Artwork, Block, DislikeAbout, DislikeReason,
    Episode, EpisodeId, LastRank, LyricLine, LyricSheet, Lyrics, Pick, Picks, Playability,
    Playlist, PlaylistId, PlaylistKind, PlaylistSummary, PodcastId, PodcastRef, Quality, Reactions,
    Song, SongId, Tag, Thread, Track, TrackEntry, UserId, UserRef,
};

const HEADS: [&str; 24] = [
    "午夜",
    "漂流",
    "蓝色",
    "最后的",
    "夏日",
    "无名",
    "晚风里的",
    "Paper ",
    "Silent ",
    "星の",
    "旧城",
    "雨后的",
    "Neon ",
    "慢速",
    "第三个",
    "Glass ",
    "海边的",
    "没有寄出的",
    "Small ",
    "冬の",
    "凌晨三点的",
    "Hollow ",
    "纸做的",
    "回程",
];
const TAILS: [&str; 24] = [
    "电台",
    "来信",
    "海岸线",
    "回声",
    "Garden",
    "列车",
    "Letters",
    "轨道",
    "雨",
    "备忘录",
    "唱片机",
    "Ferry",
    "花火",
    "灯塔",
    "Summer",
    "便利店",
    "天气预报",
    "Machine",
    "月台",
    "日记",
    "Parade",
    "窗口",
    "风筝",
    "Orbit",
];
const ARTISTS: [&str; 18] = [
    "林屿",
    "Mono Harbor",
    "青柠计划",
    "白昼信号",
    "Kite & Co.",
    "南塔",
    "ゆきのまち",
    "雾港乐队",
    "纸船与鲸",
    "Lumen Coast",
    "七号公园",
    "Astra Vale",
    "苏木",
    "北岛电台",
    "Ida Roe",
    "潮间带",
    "The Late Buses",
    "长夏",
];
const ALBUM_HEADS: [&str; 15] = [
    "第七号",
    "Low ",
    "慢",
    "Ordinary ",
    "二十四小时",
    "潮汐",
    "城市",
    "Satellite ",
    "夏日",
    "无人",
    "Harbor ",
    "玻璃",
    "远方的",
    "Spare ",
    "第二次",
];
const ALBUM_TAILS: [&str; 14] = [
    "仓库",
    "Tide",
    "镜头",
    "Weather",
    "便利店",
    "备忘录",
    "边缘",
    "Rooms",
    "剪影",
    "车站",
    "Lights",
    "温室",
    "天线",
    "Hours",
];
pub const ALBUMS: u64 = 420;

/// Songs start here; the ones from [`PLAIN`] on have covers of one colour.
const FIRST: u64 = 100_000;
const SONGS: u64 = 12_000;
const PLAIN: u64 = 200_000;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

struct Outline {
    title: &'static str,
    description: &'static str,
    count: usize,
    kind: PlaylistKind,
    owner: &'static str,
    /// Hours between two songs being added.
    pace: i64,
    plays: u64,
}

const fn own(title: &'static str, description: &'static str, count: usize) -> Outline {
    Outline {
        title,
        description,
        count,
        kind: PlaylistKind::Own,
        owner: "",
        pace: 90,
        plays: 61,
    }
}

const fn kept(
    title: &'static str,
    owner: &'static str,
    description: &'static str,
    count: usize,
) -> Outline {
    Outline {
        title,
        description,
        count,
        kind: PlaylistKind::Subscribed,
        owner,
        pace: 40,
        plays: 4_260_000,
    }
}

const PLAYLISTS: [Outline; 11] = [
    Outline {
        title: "我喜欢的音乐",
        description: "",
        count: 268,
        kind: PlaylistKind::Liked,
        owner: "",
        pace: 70,
        plays: 1_834,
    },
    own("通勤路上", "四十分钟，刚好从家到公司。", 80),
    own("深夜写代码", "没有人声，不打断思路。", 62),
    own(
        "黑白",
        "封面只有纯白和纯黑两种，用来看玻璃上的字清不清楚。",
        60,
    ),
    own(
        "一个名字特别长的歌单，长到标题一行放不下，要换成小一号的两行才能显示完，再长就只好在末尾截断",
        "介绍也很长。先是一段说明这个歌单怎么来的：前几年每到换季就会把那阵子反复听的歌挑出来放在一起，后来懒得分季节，就都堆在这里了。\n第二段说怎么听：顺序是按加进来的时间排的，随机播放也没有关系，只是有几首连在一起会更好。\n第三段没有什么要说的，只是为了让它更长一点。",
        45,
    ),
    own("空歌单", "", 0),
    kept(
        "周末早晨",
        "慢慢醒",
        "不赶时间的时候听。先是钢琴，再是吉他，喝完咖啡刚好放完。",
        212,
    ),
    kept("自习室", "图书馆关门以后", "循环一整个下午也不腻。", 118),
    kept("跑步 170", "步频一百七", "步频一百七，不快不慢。", 33),
    kept("老唱片", "旧物商店", "从别人那里收藏来的。", 46),
    kept("两千首后摇", "远雷", "攒了八年，还在加。", 2_137),
];

/// A well mixed number for `value`.
pub fn mix(value: u64) -> u64 {
    let mut mixed = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    mixed ^ (mixed >> 31)
}

pub fn pick<'a>(from: &[&'a str], number: u64) -> &'a str {
    from[(number % from.len() as u64) as usize]
}

pub fn picture(name: impl std::fmt::Display) -> Artwork {
    Artwork::Remote(format!("made-up:{name}").into())
}

/// Songs the service would choose after this one, the same ones each time.
pub fn picks(after: SongId, count: u64) -> Picks {
    let songs: Vec<_> = (1..)
        .map(|step| SongId(FIRST + mix(after.0 + step * 7_919) % SONGS))
        .filter_map(song)
        .filter(|song| song.access.play == Playability::Playable)
        .take(count as usize)
        .collect();
    let picks = songs.iter().map(|song| Pick {
        song: song.id,
        play: Some(song.access.play),
        recommended: true,
        alg: Some("made-up".into()),
    });
    Picks {
        picks: picks.collect(),
        songs,
    }
}

pub fn somebody_else() -> UserRef {
    UserRef {
        id: UserId(2),
        name: "借电脑的朋友".into(),
        avatar: Artwork::None,
    }
}

pub fn me() -> UserRef {
    UserRef {
        id: UserId(1),
        name: "一只路过的猫".into(),
        avatar: Artwork::Remote("made-up:58".into()),
    }
}

/// A few of the numbers no longer have a song.
pub fn song(id: SongId) -> Option<Song> {
    if let Some(song) = super::albums::song(id) {
        return Some(song);
    }
    let number = id.0.checked_sub(FIRST)?;
    let dice = mix(number);
    if number % 211 == 17 && id.0 < PLAIN {
        return None;
    }
    let album = mix(dice >> 7) % ALBUMS;
    let artist = mix(album) % ARTISTS.len() as u64;
    let credit = |index: u64| ArtistRef {
        id: ArtistId(1 + index % ARTISTS.len() as u64),
        name: pick(&ARTISTS, index).into(),
    };
    let artists: Arc<[ArtistRef]> = if dice.is_multiple_of(5) {
        [credit(artist), credit(artist + 1 + (dice >> 20) % 16)].into()
    } else {
        [credit(artist)].into()
    };
    let title: Arc<str> = if number % 97 == 40 {
        "一个长到一行放不下、需要在末尾截断并显示省略号的曲名（现场版，未删减）".into()
    } else {
        self::title(dice).into()
    };
    let subtitle = match dice % 13 {
        0 => Some("Live at the Old Harbour".into()),
        1 => Some("电影《慢车》插曲".into()),
        _ => None,
    };
    let mut in_album = album_ref(album);
    if let Some(plain) = id.0.checked_sub(PLAIN) {
        in_album.artwork = picture(if plain.is_multiple_of(2) {
            "white"
        } else {
            "black"
        });
    }
    let access = match dice % 29 {
        3 => Access {
            play: Playability::Blocked(Block::NoCopyright),
            greyed: true,
            ..Access::FREE
        },
        5 => Access {
            play: Playability::Blocked(Block::Region),
            greyed: true,
            ..Access::FREE
        },
        19 => Access {
            play: Playability::Blocked(Block::Unreleased),
            greyed: true,
            ..Access::FREE
        },
        2 => Access {
            tag: Some(Tag::LimitedFree),
            ..Access::FREE
        },
        23 => Access {
            exclusive: true,
            ..Access::FREE
        },
        7 | 11 => Access {
            tag: Some(Tag::Vip),
            ..Access::FREE
        },
        13 => Access {
            tag: Some(Tag::Trial),
            ..Access::FREE
        },
        17 => Access {
            play: Playability::Blocked(Block::Payment),
            tag: Some(Tag::Paid),
            ..Access::FREE
        },
        _ => Access::FREE,
    };
    Some(Song {
        id,
        title,
        subtitle,
        artists,
        album: in_album,
        duration: Duration::from_secs(95 + (dice >> 30) % 260),
        disc: 1,
        number: 1 + (dice >> 50) as u32 % 12,
        released_at: Some(1_700_000_000_000 - (album * 31) as i64 * DAY),
        in_cloud: dice % 23 == 5,
        access: Access {
            best: Some(match (dice >> 40) % 3 {
                0 => Quality::ExHigh,
                1 => Quality::Lossless,
                _ => Quality::HiRes,
            }),
            ..access
        },
    })
}

/// `album` counts from zero.
pub fn album_ref(album: u64) -> AlbumRef {
    AlbumRef {
        id: AlbumId(1 + album),
        name: format!(
            "{}{}",
            pick(&ALBUM_HEADS, mix(album + 1)),
            pick(&ALBUM_TAILS, album)
        )
        .into(),
        artwork: if album % 41 == 9 {
            Artwork::None
        } else {
            picture(album)
        },
    }
}

/// The artist of an album, both by their ids.
pub fn album_artist(album: u64) -> u64 {
    1 + mix(album - 1) % ARTISTS.len() as u64
}

pub fn artist_name(artist: u64) -> &'static str {
    pick(&ARTISTS, artist - 1)
}

/// One song or another; a few numbers have none.
pub fn some_song(dice: u64) -> Option<Song> {
    song(SongId(FIRST + dice % SONGS))
}

pub fn title(dice: u64) -> String {
    format!("{}{}", pick(&HEADS, dice >> 3), pick(&TAILS, dice >> 11))
}

fn summary(index: usize, outline: &Outline, count: usize) -> PlaylistSummary {
    let owner = match outline.kind {
        PlaylistKind::Liked | PlaylistKind::Own => me(),
        PlaylistKind::Subscribed | PlaylistKind::Other => UserRef {
            id: UserId(100 + index as u64),
            name: outline.owner.into(),
            avatar: Artwork::None,
        },
    };
    PlaylistSummary {
        id: PlaylistId(1 + index as u64),
        title: outline.title.into(),
        artwork: match outline.title {
            "黑白" => picture("white"),
            "空歌单" => Artwork::None,
            _ => picture(1_000 + index),
        },
        owner: Some(owner),
        kind: outline.kind,
        private: outline.title == "深夜写代码",
        song_count: Some(count as u32),
        songs_changed_at: None,
        play_count: outline.plays,
    }
}

/// How the lists are to be, apart from what is written above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Usual,
    /// The liked songs are ten thousand.
    Long,
    Empty,
}

fn count(index: usize, outline: &Outline, size: Size) -> usize {
    match size {
        Size::Usual => outline.count,
        Size::Long if index == 0 => 10_000,
        Size::Long => outline.count,
        Size::Empty => 0,
    }
}

pub fn summaries(size: Size) -> Vec<PlaylistSummary> {
    PLAYLISTS
        .iter()
        .enumerate()
        .map(|(index, outline)| summary(index, outline, count(index, outline, size)))
        .collect()
}

/// `now` in milliseconds since the epoch: the newest songs were just added.
pub fn playlist(id: PlaylistId, size: Size, now: i64) -> Option<Playlist> {
    let index = usize::try_from(id.0.checked_sub(1)?).ok()?;
    let outline = PLAYLISTS.get(index)?;
    let count = count(index, outline, size);
    let pace = if count > 5_000 { 5 } else { outline.pace } * HOUR;
    let entries: Arc<[TrackEntry]> = (0..count as u64)
        .map(|position| {
            let song = if outline.title == "黑白" {
                PLAIN + position
            } else {
                // Seven has no factor in common with the number of songs, so
                // no song comes twice.
                FIRST + (position * 7 + index as u64 * 613) % SONGS
            };
            let jitter = (mix(position + 77) % pace as u64) as i64;
            TrackEntry {
                song: SongId(song),
                added_at: Some(now - position as i64 * pace - jitter),
                last_rank: LastRank::Unknown,
            }
        })
        .collect();
    let songs = entries
        .iter()
        .take(20)
        .filter_map(|entry| song(entry.song))
        .collect();
    Some(Playlist {
        summary: summary(index, outline, count),
        description: (!outline.description.is_empty()).then(|| outline.description.into()),
        tags: match index {
            1 => ["民谣", "通勤"].map(Arc::from).into(),
            0 => Arc::new([]),
            _ => ["安静"].map(Arc::from).into(),
        },
        created_at: now - count as i64 * pace - 40 * DAY,
        updated_at: now - DAY,
        subscriber_count: outline.plays / 700,
        share_count: outline.plays / 9_000,
        comment_count: super::talk::count(Thread::Playlist(id)).0,
        entries,
        songs,
    })
}

/// Every number has an episode, forty of each podcast.
pub fn episode(id: EpisodeId) -> Episode {
    const TITLES: [&str; 5] = [
        "凌晨两点的便利店",
        "搬家公司的人都在听什么",
        "一盘没有标签的磁带",
        "雨季里的调音师",
        "最后一班渡轮，和船上的点唱机",
    ];
    let dice = mix(id.0);
    let podcast = id.0 / 40;
    Episode {
        id,
        title: TITLES[id.0 as usize % TITLES.len()].into(),
        artwork: picture(2_000 + podcast),
        podcast: PodcastRef {
            id: PodcastId(podcast),
            title: "晚安电波".into(),
        },
        host: Some(somebody_else()),
        play_count: dice % 90_000,
        mark: None,
        number: Some(1 + (id.0 % 40) as u32),
        published_at: 1_780_000_000_000 - (id.0 % 40) as i64 * 7 * DAY,
        duration: Duration::from_secs(1_500 + dice % 2_400),
        description: None,
        songs: Vec::new(),
    }
}

/// Most songs have words. Of the others some have none to have.
pub fn lyrics(song: SongId) -> Lyrics {
    match mix(song.0) % 11 {
        0 => Lyrics::Missing,
        1 => Lyrics::Instrumental,
        _ => {
            let line = |second: u64, text: &str| LyricLine {
                start: Duration::from_secs(second),
                end: None,
                text: text.into(),
                words: Arc::new([]),
                translation: None,
                romanization: None,
            };
            Lyrics::Written(LyricSheet {
                credits: Arc::new([]),
                timed: true,
                lines: [
                    line(12, "路灯一盏一盏往后退"),
                    line(19, "收音机里换了一首慢的"),
                    line(27, "谁把窗开了一条缝"),
                    line(34, "夜就这样进来了"),
                ]
                .into(),
            })
        }
    }
}

pub fn reactions(track: Track) -> Reactions {
    let (Track::Song(SongId(number)) | Track::Episode(EpisodeId(number))) = track else {
        return Reactions {
            comment_count: 0,
            like_count: 0,
            liked: false,
        };
    };
    let dice = mix(number);
    Reactions {
        comment_count: match dice % 4 {
            0 => dice % 900,
            1 => 0,
            _ => dice % 300_000,
        },
        like_count: dice % 5_000,
        liked: false,
    }
}

pub fn reasons() -> Vec<DislikeReason> {
    let reason = |label: &str, about, key: &str, undoable| DislikeReason {
        label: label.into(),
        about,
        key: key.into(),
        undoable,
    };
    vec![
        reason("不喜欢这首歌", DislikeAbout::Song, "song", true),
        reason("不喜欢这位歌手", DislikeAbout::Artist, "artist", true),
        reason("最近不想听到", DislikeAbout::Song, "later", false),
    ]
}
