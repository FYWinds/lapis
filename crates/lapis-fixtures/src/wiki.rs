//! Background information about songs. Some songs have all of it, some only a few
//! facts, and some have none.

use std::sync::Arc;

use lapis_model::{
    ArtistId, ArtistRef, Artwork, SongId, SongMemory, SongWiki, WikiAppearance, WikiAward,
    WikiCredit, WikiFact,
};

use super::{
    catalogue::{self, artist_name, mix, pick, picture},
    home,
};

const DAY: i64 = 24 * 60 * 60 * 1000;

/// Roles, and how many people have them at most.
const ROLES: [(&str, u64); 14] = [
    ("作词", 1),
    ("作曲", 1),
    ("编曲", 2),
    ("制作人", 2),
    ("吉他", 1),
    ("贝斯", 1),
    ("鼓", 1),
    ("键盘", 1),
    ("弦乐编写", 1),
    ("弦乐", 6),
    ("和声", 3),
    ("录音工程师", 2),
    ("混音工程师", 1),
    ("母带工程师", 1),
];

const INTRODUCTION: &str = "这首歌写于一次长途旅行的最后一晚。作者在车站的长椅上\
录下了第一段旋律，回到录音室后只改动了两个音。\n编曲从一把木吉他开始，弦乐到第二段副歌\
才加入。乐队在同一个房间里一次录完，所以能听到椅子的响声和翻谱的声音。\n歌词写的是一扇\
忘记关上的窗，以及第二天早上从窗口看到的街道。作者说，写完以后他再也没有去过那座城市。";

fn fact(name: &str, values: &[&str]) -> WikiFact {
    WikiFact {
        name: name.into(),
        values: values.iter().map(|&value| value.into()).collect(),
    }
}

fn facts(dice: u64) -> Vec<WikiFact> {
    let genre = pick(
        &["流行-华语流行", "摇滚-独立摇滚", "电子-氛围", "民谣"],
        dice,
    );
    let bpm = (72 + dice % 90).to_string();
    vec![
        fact("曲风", &[genre]),
        fact("推荐标签", &["夜晚", "安静", "公路"]),
        fact(
            "语种",
            &[pick(&["国语", "粤语", "日语", "英语"], dice >> 3)],
        ),
        fact("BPM", &[&bpm]),
    ]
}

fn credits(dice: u64) -> Vec<WikiCredit> {
    let credit = |(at, (role, most)): (usize, (&str, u64))| {
        let dice = mix(dice + at as u64);
        let person = |index: u64| {
            let artist = 1 + ((dice >> 4) + index) % 18;
            ArtistRef {
                // Session musicians have no page.
                id: (at < 4).then_some(ArtistId(artist)),
                name: artist_name(artist).into(),
            }
        };
        WikiCredit {
            role: role.into(),
            people: (0..1 + dice % most).map(person).collect(),
        }
    };
    ROLES.into_iter().enumerate().map(credit).collect()
}

fn awards(dice: u64) -> Vec<WikiAward> {
    let award = |at: u64| WikiAward {
        title: format!("第 {} 届虚构音乐奖", 8 + at).into(),
        prize: Some(pick(&["年度歌曲", "最佳编曲", "最佳作词", "年度单曲提名"], at).into()),
        artwork: if at == 0 {
            Artwork::None
        } else {
            picture(format_args!("award-{}", dice % 9 + at))
        },
    };
    (0..dice % 7).map(award).collect()
}

fn appearances(dice: u64) -> Vec<WikiAppearance> {
    let appearance = |at: u64| WikiAppearance {
        title: format!(
            "{}《{}》{}",
            pick(&["动画", "电视剧", "综艺节目"], at),
            catalogue::title(dice + at),
            pick(&["片尾曲", "插曲", "背景音乐"], at),
        )
        .into(),
        kind: Some(pick(&["动画", "电视剧", "综艺"], at).into()),
        role: Some(pick(&["片尾曲", "插曲", "背景音乐"], at).into()),
        artwork: picture(format_args!("show-{}", dice % 9 + at)),
    };
    (0..dice % 4).map(appearance).collect()
}

pub fn of(song: SongId) -> SongWiki {
    let dice = mix(song.0);
    let songs = |from: u64, count: u64| -> Vec<SongId> {
        let songs = home::similar_songs(SongId(song.0 + from));
        songs
            .iter()
            .map(|song| song.id)
            .take(count as usize)
            .collect()
    };
    match song.0 % 7 {
        // The service knows nothing.
        3 => SongWiki::default(),
        5 => SongWiki {
            facts: facts(dice),
            similar: songs(0, 5),
            ..SongWiki::default()
        },
        _ => SongWiki {
            introduction: Some(Arc::from(INTRODUCTION)),
            facts: facts(dice),
            credits: credits(dice),
            awards: awards(dice >> 8),
            appearances: appearances(dice >> 12),
            versions: songs(40, 1 + dice % 5),
            similar: [songs(0, 5), songs(90, 5)].concat(),
            playlists: home::tagged("民谣", dice % 9).into_iter().take(6).collect(),
        },
    }
}

/// `None` for songs that the account has never played.
pub fn memory(song: SongId, liked: bool, now: i64) -> Option<SongMemory> {
    let dice = mix(song.0 ^ 77);
    (liked || !dice.is_multiple_of(4)).then(|| SongMemory {
        first_played_at: Some(now - (200 + (dice % 2_000) as i64) * DAY),
        play_count: Some(1 + dice % 240),
        liked_at: liked.then(|| now - (100 + (dice % 90) as i64) * DAY),
    })
}
