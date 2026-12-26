//! The daily songs of earlier days, and those in one style.

use jiff::{ToSpan as _, ZonedDateTime, civil::Date};
use lapis_model::{DailySong, Style, StyleDaily, StyleGroup};

use super::home::songs;

/// How many days ago the account last used the daily songs.
const DAYS: [i64; 5] = [1, 2, 5, 11, 34];

const STYLES: [(&str, &[&str]); 5] = [
    (
        "曲风",
        &[
            "流行",
            "民谣",
            "摇滚",
            "电子",
            "爵士",
            "City Pop",
            "R&B",
            "世界音乐",
        ],
    ),
    ("情绪", &["安静", "放松", "治愈"]),
    ("场景", &["通勤", "学习", "运动"]),
    ("语种", &["国语", "粤语", "英语"]),
    ("主题", &["动画", "影视", "游戏"]),
];

pub fn past_days() -> Vec<Date> {
    // The daily songs change at six in the morning.
    let now = ZonedDateTime::now();
    let today = now
        .checked_sub(6.hours())
        .map_or(now.date(), |then| then.date());
    DAYS.iter()
        .filter_map(|ago| today.checked_sub(ago.days()).ok())
        .collect()
}

/// Whether this is the second of the [`past_days`].
pub fn is_second(day: Date) -> bool {
    past_days().get(1) == Some(&day)
}

/// The songs come without reasons.
fn without_reasons(seed: u64) -> Vec<DailySong> {
    let songs = songs(seed, 30).into_iter();
    let songs = songs.map(|song| DailySong {
        song,
        reason: None,
        alg: Some("made-up".into()),
    });
    songs.collect()
}

pub fn past(day: Date) -> Vec<DailySong> {
    without_reasons(1_000 + day.day_of_year().unsigned_abs() as u64)
}

pub fn styles() -> Vec<StyleGroup> {
    let groups = (1..).zip(STYLES);
    let groups = groups.map(|(group, (name, styles))| StyleGroup {
        name: name.into(),
        styles: (1..)
            .zip(styles)
            .map(|(number, style)| Style {
                group,
                id: group * 100 + number,
                name: (*style).into(),
            })
            .collect(),
    });
    groups.collect()
}

pub fn in_style(style: Option<Style>) -> StyleDaily {
    let style = style.unwrap_or_else(|| styles()[0].styles[0].clone());
    StyleDaily {
        songs: without_reasons(2_000 + style.id),
        style: Some(style),
    }
}
