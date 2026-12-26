//! Invented people: their playlists, the people they follow, and what they
//! listen to. The first few each show a special case.

use std::sync::Arc;

use lapis_model::{
    Artwork, Person, PlaylistKind, PlaylistSummary, RankedSong, RankingSpan, UserId, UserProfile,
    UserRef,
};

use super::albums::Kept;
use super::catalogue::{self, mix, pick, picture};
use super::home;

const NAMES: [&str; 16] = [
    "慢醒",
    "图书馆关门以后",
    "步频一百七",
    "旧物商店",
    "远雷",
    "三点一刻",
    "南方的雨",
    "Paper Moon",
    "小林同学",
    "今天也没有早睡",
    "靠窗的位置",
    "Low Battery",
    "冰箱里的灯",
    "周二下午",
    "不会弹琴的邻居",
    "六月",
];
const SIGNS: [&str; 6] = [
    "一天听完一张专辑，写两行笔记",
    "耳机坏了，先用音箱",
    "收藏得多，听得少",
    "只在下雨的时候更新歌单",
    "很长的一句签名：如果你也在凌晨两点听到这首歌，那我们大概是在同一片天气里，只是隔着几条街，或者几座城市",
    "Hello from the last bus",
];
const LISTS: [&str; 12] = [
    "写作业的时候",
    "长途车",
    "早餐",
    "没有人声",
    "冬天的第一场雪",
    "搬家那天",
    "Slow Dance",
    "天台",
    "很久以前",
    "雨天不出门",
    "随便放放",
    "倒数第二站",
];

/// The second account, whose listening ranking is private.
const OTHER_ME: u64 = 2;
const FOLLOWS_BACK: u64 = 3;
const LONG: u64 = 4;
const SECRET: u64 = 5;
const GONE: u64 = 6;
const NEW: u64 = 7;
const COLLECTOR: u64 = 8;

/// The numbers of people's playlists start here. They contain the id of the
/// person.
const MADE: u64 = 1_000_000;

/// A person without a special case.
pub fn somebody(number: u64) -> UserRef {
    reference(UserId(500 + number))
}

pub fn reference(id: UserId) -> UserRef {
    match id.0 {
        1 => return catalogue::me(),
        2 => return catalogue::somebody_else(),
        _ => {}
    }
    let name = match id.0 {
        LONG => "一个名字特别长的人，长到一行写不下，要分成两行才放得开",
        _ => pick(&NAMES, mix(id.0)),
    };
    UserRef {
        id,
        name: name.into(),
        avatar: match mix(id.0 + 1) % 4 {
            0 => Artwork::None,
            dice => picture(id.0 * 3 % 80 + dice),
        },
    }
}

pub fn person(id: UserId, kept: &Kept<UserId>) -> Person {
    let dice = mix(id.0 + 9);
    Person {
        user: reference(id),
        signature: match id.0 {
            1 => Some(SIGNS[0].into()),
            NEW => None,
            _ => (!dice.is_multiple_of(4)).then(|| pick(&SIGNS, dice >> 4).into()),
        },
        followed: kept.has(id),
        follows_back: id.0 == FOLLOWS_BACK || (kept.has(id) && dice.is_multiple_of(3)),
        fan_count: Some(dice % 40_000),
    }
}

pub fn profile(id: UserId, kept: &Kept<UserId>) -> Option<UserProfile> {
    if id.0 == GONE {
        return None;
    }
    let dice = mix(id.0 + 13);
    let is_new = id.0 == NEW;
    let follows = followed(id, kept).len() as u64;
    Some(UserProfile {
        person: person(id, kept),
        is_member: id.0 == LONG || dice.is_multiple_of(3),
        verified_as: match id.0 {
            LONG => Some("网易云音乐认证：独立音乐人、录音师、一档很久没有更新的播客的主播，也是三张合辑的策划人".into()),
            COLLECTOR => Some("音乐达人".into()),
            _ => None,
        },
        level: if is_new { 0 } else { 8 - (dice % 4) as u32 },
        joined_at: Some(1_590_000_000_000),
        follow_count: follows,
        listened_count: if is_new { 0 } else { 18_234 },
        shows_ranking: !matches!(id.0, SECRET | OTHER_ME),
    })
}

/// The public playlists of another user.
pub fn playlists(id: UserId) -> Vec<PlaylistSummary> {
    let (made, collected) = match id.0 {
        NEW => (0, 0),
        COLLECTOR => (38, 60),
        _ => (5, 9),
    };
    let list = |place: u64, owner: UserRef| {
        let number = MADE + id.0 % 1_000 * 1_000 + place;
        let dice = mix(number);
        PlaylistSummary {
            id: home::some_playlist(number),
            title: pick(&LISTS, dice).into(),
            artwork: picture(dice % 70),
            owner: Some(owner),
            kind: PlaylistKind::Other,
            private: false,
            song_count: Some(4 + (dice >> 8) as u32 % 300),
            songs_changed_at: None,
            play_count: (dice >> 20) % 900_000,
        }
    };
    let made_ones = (0..made).map(|place| list(place, reference(id)));
    let others = (made..made + collected).map(|place| list(place, reference(UserId(700 + place))));
    made_ones.chain(others).collect()
}

pub fn followed(id: UserId, kept: &Kept<UserId>) -> Vec<Person> {
    match id.0 {
        1 => kept.all().into_iter().map(|id| person(id, kept)).collect(),
        NEW => Vec::new(),
        // Some users follow hundreds of people.
        COLLECTOR => (0..640)
            .map(|place| person(UserId(900 + place), kept))
            .collect(),
        _ => (0..mix(id.0) % 80 + 3)
            .map(|place| person(UserId(900 + place), kept))
            .collect(),
    }
}

pub fn ranking(id: UserId, span: RankingSpan) -> Vec<RankedSong> {
    let (count, most) = match (id.0, span) {
        (NEW, _) => (0, 0.),
        (_, RankingSpan::Week) => (37, 65.),
        (_, RankingSpan::AllTime) => (100, 812.),
    };
    let songs = (0..count).filter_map(|place| {
        let song = catalogue::some_song(mix(id.0 * 1_000 + place))?;
        let left = (1. - place as f32 / count as f32).powf(1.6);
        Some(RankedSong {
            song,
            play_count: (most * left) as u32 + 1,
        })
    });
    songs.collect()
}

pub fn search(words: &str, place: u64, kept: &Kept<UserId>) -> Person {
    let mut person = person(UserId(600 + place), kept);
    if place.is_multiple_of(2) {
        person.user.name = Arc::from(format!("{words}{}", person.user.name));
    }
    person
}

impl Default for Kept<UserId> {
    fn default() -> Self {
        Self::new((600..860).step_by(3).map(UserId))
    }
}
