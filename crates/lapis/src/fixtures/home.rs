//! What the made-up service suggests: the sections of the home page, today's
//! songs and the charts.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use lapis_model::{
    AlbumId, AlbumSummary, Artwork, Chart, ChartEntry, ChartGroup, DailySong, EpisodeId, Feature,
    FeatureTarget, HomeContent, HomeKind, HomeSection, LastRank, Origin, Playability, Playlist,
    PlaylistCard, PlaylistId, PlaylistKind, PlaylistSummary, Song, SongId, Track, TrackEntry,
    UserId, UserRef,
};
use lapis_store::{
    EpisodeProgress, ListFace, ListProgress, ListSpot, SongPlays, UnfinishedEpisode,
};

use super::backend::now;
use super::catalogue::{self, mix, pick, picture};
use super::{albums, podcasts};

/// Charts are playlists with these numbers.
const CHARTS: u64 = 500;
/// And these are suggested.
const SUGGESTED: u64 = 600;
const DAY: i64 = 86_400_000;

const NAMES: [(&str, &str, &str); 14] = [
    ("飙升榜", "每天更新", "官方榜"),
    ("新歌榜", "每天更新", "官方榜"),
    ("原创榜", "每周四更新", "官方榜"),
    ("热歌榜", "每周四更新", "官方榜"),
    ("民谣榜", "每周五更新", "风格榜"),
    ("后摇榜", "每周五更新", "风格榜"),
    ("电子榜", "每周五更新", "风格榜"),
    ("古典榜", "每周四更新", "风格榜"),
    ("说唱榜", "每天更新", "风格榜"),
    ("海外流行榜", "每周三更新", "地区榜"),
    ("日语榜", "每周三更新", "地区榜"),
    ("韩语榜", "每周三更新", "地区榜"),
    ("听歌识曲榜", "每天更新", "特色榜"),
    ("开车听的歌榜", "每周一更新", "特色榜"),
];

const SHELVES: [&str; 24] = [
    "第一场雪之前",
    "把周一过成周五",
    "洗碗的时候听",
    "没有歌词也能听懂",
    "凌晨的高速公路",
    "慢半拍",
    "窗外在下雨，屋里在煮面",
    "只有贝斯记得",
    "老房子的收音机",
    "写作业用的，不许跟着唱",
    "一个人的公路旅行",
    "给猫听的安静音乐",
    "City lights, quiet nights",
    "耳机里的海",
    "失真和温柔",
    "今天不想说话",
    "午后三点的图书馆",
    "冬天要听的钢琴",
    "一首歌的时间",
    "从南到北的火车上，总有人在听同一首歌",
    "旧磁带的 B 面",
    "跑起来",
    "月光下的合成器",
    "睡前十分钟",
];

const PEOPLE: [&str; 6] = [
    "旧物商店",
    "慢慢醒",
    "远雷",
    "阁楼上的唱机",
    "图书馆关门以后",
    "雨天不出门",
];

/// Asking again brings something else, as far as there is something else.
fn batch() -> u64 {
    static ASKED: AtomicU64 = AtomicU64::new(0);
    ASKED.fetch_add(1, Ordering::Relaxed)
}

/// Songs that can be played, the same ones for the same number.
fn songs(seed: u64, count: usize) -> Vec<Song> {
    catalogue::picks(SongId(seed * 131 + 9), count as u64).songs
}

pub fn daily() -> Vec<DailySong> {
    songs(7, 28)
        .into_iter()
        .chain(
            (100_000..)
                .filter_map(|id| catalogue::song(SongId(id)))
                .filter(
                    // One that is gone again since this morning.
                    |song| matches!(song.access.play, Playability::Blocked(_)),
                ),
        )
        .take(30)
        .enumerate()
        .map(|(index, song)| DailySong {
            reason: reason(index as u64, &song),
            alg: Some("made-up".into()),
            song,
        })
        .collect()
}

fn reason(number: u64, song: &Song) -> Option<Arc<str>> {
    let artist = &song.artists[0].name;
    Some(match number % 6 {
        0 => format!("你常听{artist}").into(),
        1 => "超过八成的人听完了它".into(),
        2 => "因为你喜欢民谣".into(),
        3 => format!("听{artist}的人也喜欢").into(),
        4 => "最近一周很多人收藏".into(),
        _ => return None,
    })
}

/// Another song in place of a disliked one.
pub fn instead_of(song: SongId) -> Option<DailySong> {
    let song = songs(song.0, 1).pop()?;
    Some(DailySong {
        reason: Some("换一首你可能喜欢的".into()),
        alg: Some("made-up".into()),
        song,
    })
}

fn last_rank(chart: u64, rank: u32) -> LastRank {
    // One of them does not tell.
    if chart == 7 {
        return LastRank::Unknown;
    }
    let dice = mix(chart * 1_000 + u64::from(rank));
    match dice % 9 {
        0 => LastRank::New,
        1..=3 => LastRank::At(rank + 1 + (dice >> 9) as u32 % 14),
        4..=6 if rank > 1 => LastRank::At(1 + (dice >> 9) as u32 % (rank - 1)),
        _ => LastRank::At(rank),
    }
}

/// The songs of a chart, the first place first.
fn places(chart: u64) -> impl Iterator<Item = Song> {
    (0..).filter_map(move |place| {
        catalogue::song(SongId(100_000 + (chart * 977 + place * 13) % 12_000))
    })
}

pub fn charts() -> Vec<ChartGroup> {
    let mut groups: Vec<ChartGroup> = Vec::new();
    for (number, (title, schedule, group)) in NAMES.iter().enumerate() {
        let number = number as u64;
        let top = places(number).take(if number < 4 { 3 } else { 0 });
        let top = top.enumerate().map(|(index, song)| {
            let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
            ChartEntry {
                song: song.id,
                title: song.title,
                artists: names.join("/").into(),
                artwork: song.album.artwork,
                rank: index as u32 + 1,
                last_rank: last_rank(number, index as u32 + 1),
            }
        });
        let chart = Chart {
            id: PlaylistId(CHARTS + number),
            title: (*title).into(),
            artwork: picture(700 + number),
            schedule: (*schedule).into(),
            top: top.collect(),
        };
        match groups.last_mut().filter(|last| &*last.name == *group) {
            Some(last) => last.charts.push(chart),
            None => groups.push(ChartGroup {
                name: (*group).into(),
                charts: vec![chart],
            }),
        }
    }
    groups
}

/// A chart, or one of the suggested playlists.
pub fn playlist(id: PlaylistId, now: i64) -> Option<Playlist> {
    let (summary, description, ranked): (_, Option<Arc<str>>, _) = if let Some(number) =
        (id.0.checked_sub(CHARTS)).filter(|number| *number < NAMES.len() as u64)
    {
        let summary = PlaylistSummary {
            id,
            title: NAMES[number as usize].0.into(),
            artwork: picture(700 + number),
            owner: Some(UserRef {
                id: UserId(90),
                name: "榜单小编".into(),
                avatar: Artwork::None,
            }),
            kind: PlaylistKind::Other,
            private: false,
            song_count: Some(100),
            songs_changed_at: None,
            play_count: 3_820_000_000 / (number + 1),
        };
        (
            summary,
            Some("按最近的播放、收藏和分享排出来的一百首。".into()),
            Some(number),
        )
    } else {
        (suggestion(id)?, None, None)
    };
    let count = summary.song_count.unwrap_or(0) as usize;
    let songs: Vec<Song> = places(ranked.unwrap_or(id.0 % 577)).take(count).collect();
    let entries = songs.iter().enumerate().map(|(index, song)| TrackEntry {
        song: song.id,
        added_at: (ranked.is_none()).then_some(now - index as i64 * DAY / 2),
        last_rank: match ranked {
            Some(chart) => last_rank(chart, index as u32 + 1),
            None => LastRank::Unknown,
        },
    });
    Some(Playlist {
        description,
        tags: Arc::new([]),
        created_at: now - 900 * DAY,
        // Those that change once a week did so some days ago.
        updated_at: match ranked {
            Some(chart) if NAMES[chart as usize].1.contains("周") => now - 3 * DAY,
            _ => now - DAY / 6,
        },
        subscriber_count: summary.play_count / 900,
        share_count: summary.play_count / 9_000,
        comment_count: 4_213,
        entries: entries.collect(),
        songs: songs.iter().take(30).cloned().collect(),
        summary,
    })
}

/// One of them, for whoever needs a playlist that can be opened.
pub fn some_playlist(number: u64) -> PlaylistId {
    PlaylistId(SUGGESTED + number % 400)
}

fn suggestion(id: PlaylistId) -> Option<PlaylistSummary> {
    let number = id.0.checked_sub(SUGGESTED).filter(|number| *number < 400)?;
    let dice = mix(number + 5);
    Some(PlaylistSummary {
        id,
        title: pick(&SHELVES, number).into(),
        artwork: if number % 17 == 11 {
            Artwork::None
        } else {
            picture(800 + number)
        },
        owner: Some(UserRef {
            id: UserId(120 + dice % 6),
            name: pick(&PEOPLE, dice).into(),
            avatar: Artwork::None,
        }),
        kind: PlaylistKind::Other,
        private: false,
        song_count: Some(24 + (dice >> 8) as u32 % 90),
        songs_changed_at: None,
        play_count: 1_200 + (dice >> 20) % 40_000_000,
    })
}

pub fn tagged(tag: &str) -> Vec<PlaylistSummary> {
    let seed = tag.bytes().fold(3, |sum, byte| mix(sum + u64::from(byte)));
    let start = (seed + batch() * 12) % 300;
    (start..start + 12)
        .filter_map(|number| suggestion(PlaylistId(SUGGESTED + number)))
        .collect()
}

fn album(song: &Song) -> AlbumSummary {
    AlbumSummary {
        id: song.album.id,
        title: song.album.name.clone(),
        artwork: song.album.artwork.clone(),
        artists: song.artists.clone(),
        // Lists of new ones tell neither.
        kind: None,
        released_at: None,
    }
}

fn features() -> Vec<Feature> {
    let playlist = |number: u64, title: &str, reason: &str| {
        let summary = suggestion(PlaylistId(SUGGESTED + number)).expect("it is one of them");
        Feature {
            target: FeatureTarget::Playlist(summary.id),
            title: title.into(),
            subtitle: Some(summary.title),
            reason: Some(reason.into()),
            artwork: summary.artwork,
            songs: places((SUGGESTED + number) % 577).take(6).collect(),
        }
    };
    let daily = daily();
    vec![
        Feature {
            target: FeatureTarget::Daily,
            title: "每日推荐".into(),
            subtitle: None,
            reason: Some("按你听过的歌来挑".into()),
            artwork: daily[0].song.album.artwork.clone(),
            songs: daily.into_iter().take(6).map(|daily| daily.song).collect(),
        },
        Feature {
            target: FeatureTarget::Roam,
            title: "私人漫游".into(),
            subtitle: None,
            reason: None,
            artwork: Artwork::None,
            songs: songs(50, 3),
        },
        playlist(0, "夜里慢慢听", "这个时候你常听安静的歌"),
        playlist(4, "回家的路上", "路上三十分钟，刚好听完一半"),
        playlist(23, "睡前十分钟", "音量会一首比一首小"),
        Feature {
            target: FeatureTarget::Chart(PlaylistId(CHARTS)),
            title: "飙升榜".into(),
            subtitle: Some("每天更新".into()),
            reason: None,
            artwork: picture(700),
            songs: places(0).take(6).collect(),
        },
    ]
}

/// One section, another batch every time.
pub fn section(kind: HomeKind) -> HomeSection {
    let batch = batch();
    let (title, content) = match kind {
        HomeKind::Today => ("今天".into(), HomeContent::Features(features())),
        HomeKind::Playlists => {
            let start = 1 + batch * 14 % 300;
            let cards = (start..start + 14).filter_map(|number| {
                let summary = suggestion(PlaylistId(SUGGESTED + number))?;
                Some(PlaylistCard {
                    id: summary.id,
                    title: summary.title,
                    artwork: summary.artwork,
                    play_count: summary.play_count,
                })
            });
            ("推荐歌单".into(), HomeContent::Playlists(cards.collect()))
        }
        HomeKind::SimilarSongs => {
            let like = songs(300, 1).remove(0);
            (
                format!("和《{}》相似", like.title),
                HomeContent::Songs(songs(310 + batch, 12)),
            )
        }
        HomeKind::StyleSongs => (
            "独立民谣里的好歌".into(),
            HomeContent::Songs(songs(420 + batch, 12)),
        ),
        HomeKind::MemberSongs => (
            "会员歌曲".into(),
            HomeContent::Songs(songs(530 + batch, 12)),
        ),
        HomeKind::NewReleases => {
            let new = songs(640 + batch, 24);
            (
                "新歌和新专辑".into(),
                HomeContent::Releases {
                    albums: new[8..].iter().map(album).collect(),
                    songs: new[..8].to_vec(),
                },
            )
        }
        HomeKind::MusicEpisodes => (
            "音乐播客".into(),
            HomeContent::Episodes(podcasts::about_music(now())),
        ),
        HomeKind::Podcasts => {
            let podcasts = podcasts::recommended(batch, now());
            ("播客".into(), HomeContent::Podcasts(podcasts))
        }
    };
    HomeSection {
        title: title.into(),
        content,
    }
}

pub fn similar_songs(song: SongId) -> Vec<Song> {
    songs(song.0 + 17, 5)
}

#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has it")
)]
static HAS_PAST: AtomicBool = AtomicBool::new(false);

#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has it")
)]
/// Whether something was heard before this run.
pub fn set_past(has: bool) {
    HAS_PAST.store(has, Ordering::Relaxed);
}

#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has it")
)]
/// What was left in the middle, how long was heard on each day, the songs heard
/// most, and episodes left in the middle.
type Past = (
    Vec<ListProgress>,
    [Duration; 14],
    Vec<SongPlays>,
    Vec<UnfinishedEpisode>,
);

#[cfg_attr(
    not(feature = "devtools"),
    allow(dead_code, reason = "only the development panel has it")
)]
/// Two weeks somebody listened to music on this machine.
pub fn past() -> Option<Past> {
    if !HAS_PAST.load(Ordering::Relaxed) {
        return None;
    }
    let now = now();
    let list =
        |origin, face: (Arc<str>, Artwork), song: SongId, index, count, hours: i64| ListProgress {
            origin,
            face: Some(ListFace {
                title: face.0,
                artwork: face.1,
            }),
            spot: ListSpot {
                track: Track::Song(song),
                index,
                count,
                position: Duration::from_secs(70),
            },
            at: now - hours * DAY / 24,
        };
    let album = |id: u64, index: u32, hours: i64| {
        let album = albums::album(AlbumId(id), &albums::Kept::new(std::iter::empty()))
            .expect("there are so many");
        let (summary, count) = (album.summary, album.songs.len() as u32);
        let index = index.min(count - 1);
        let song = album.songs[index as usize].id;
        let face = (summary.title, summary.artwork);
        list(Origin::Album(summary.id), face, song, index, count, hours)
    };
    let some_list = |number: u64, index: u32, hours: i64| {
        let id = PlaylistId(SUGGESTED + number);
        let playlist = playlist(id, now).expect("there are so many");
        let count = playlist.entries.len() as u32;
        let index = index.min(count - 1);
        let song = playlist.entries[index as usize].song;
        let face = (playlist.summary.title, playlist.summary.artwork);
        list(Origin::Playlist(id), face, song, index, count, hours)
    };
    let lists = vec![
        album(12, 3, 1),
        some_list(9, 22, 9),
        album(31, 5, 30),
        some_list(17, 9, 52),
        album(8, 1, 70),
        some_list(40, 6, 90),
    ];
    let minutes = [30, 74, 92, 20, 0, 131, 58, 52, 96, 41, 118, 164, 139, 76];
    let days = minutes.map(|minutes| Duration::from_secs(minutes * 60 + 20));
    let top = songs(70, 12).into_iter().enumerate();
    let top = top
        .map(|(at, song)| SongPlays {
            song: song.id,
            times: 14 - at as u32,
            listened: song.duration * 5,
        })
        .collect();
    let episodes = (0..).filter_map(|number| podcasts::episode(EpisodeId(120 + number * 37), now));
    let heard = [0.42, 0.7, 0.18];
    let unfinished = episodes
        .zip(heard)
        .enumerate()
        .map(|(at, (episode, part))| UnfinishedEpisode {
            progress: EpisodeProgress {
                episode: episode.id,
                podcast: episode.podcast.id,
                position: episode.duration.mul_f32(part),
                duration: episode.duration,
                finished: false,
                at: now - (4 + at as i64 * 26) * DAY / 24,
            },
            episode: Some(episode),
        });
    Some((lists, days, top, unfinished.collect()))
}
