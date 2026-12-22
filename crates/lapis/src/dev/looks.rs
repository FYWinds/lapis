//! How the pages look, how fast things move, and what time it is on them.

use std::{cell::Cell, rc::Rc};

use gpui::App;
use jiff::{ToSpan as _, ZonedDateTime};
use lapis_devtools::Choice;
use lapis_store::settings::{Backdrop, Home, LyricFont, Motion, PageStyle};
use lapis_ui::{clock, motion};

use super::{Named, OFF_AND_ON, deeds, setting};
use crate::onboarding;

/// What moves is hard to judge at its own pace.
pub fn offer_pace(cx: &mut App) {
    let pace = Rc::new(Cell::new(1));
    let now = pace.clone();
    let choice = Choice::of(
        "pace",
        "动画快慢",
        &[
            (1, "normal", "原速"),
            (8, "slow", "慢 8 倍"),
            (20, "slower", "慢 20 倍"),
        ],
        move |_| now.get(),
        move |times, _| {
            pace.set(times);
            motion::set_pace(times);
        },
    );
    lapis_devtools::offer(cx, choice.note("所有动画一起变慢，好看清中间的样子"));
}

pub fn offer(cx: &mut App) {
    setting(
        "home",
        "首页的样子",
        &[
            (Home::Cover, "covers", "封面"),
            (Home::Today, "today", "今天"),
            (Home::Shelves, "shelves", "货架"),
        ],
        |settings| &mut settings.appearance.home,
        cx,
    );
    setting(
        "motion",
        "动画",
        &[
            (Motion::System, "system", "跟随系统"),
            (Motion::Full, "full", "都有"),
            (Motion::Reduced, "reduced", "减少"),
        ],
        |settings| &mut settings.appearance.motion,
        cx,
    );
    setting(
        "page-style",
        "播放页样式",
        &[
            (PageStyle::Split, "split", "分栏"),
            (PageStyle::Lyrics, "lyrics", "歌词为主"),
            (PageStyle::Cover, "cover", "封面铺满"),
        ],
        |settings| &mut settings.now_playing.style,
        cx,
    );
    setting(
        "backdrop",
        "流动背景",
        &[
            (Backdrop::Clouds, "clouds", "云雾"),
            (Backdrop::Mesh, "mesh", "网格"),
        ],
        |settings| &mut settings.now_playing.backdrop,
        cx,
    );
    setting(
        "lyric-font",
        "歌词字体",
        &[
            (LyricFont::Interface, "interface", "跟界面一样"),
            (LyricFont::Song, "song", "宋体"),
            (LyricFont::Kai, "kai", "楷体"),
            (LyricFont::FangSong, "fangsong", "仿宋"),
            (LyricFont::DengXian, "dengxian", "等线"),
        ],
        |settings| &mut settings.lyrics.font,
        cx,
    );
    setting(
        "word-by-word",
        "逐字跟唱",
        &OFF_AND_ON,
        |settings| &mut settings.lyrics.word_by_word,
        cx,
    );
    deeds(
        "first-start",
        "首次启动",
        "和设置里的是同一个",
        &[(false, "none", "照旧"), (true, "again", "重新走一遍")],
        |again, cx| {
            if again {
                onboarding::open_again(cx);
            }
        },
        cx,
    );
    offer_time(cx);
}

/// What the clock is told to say: another hour of the day, and so many days
/// later.
#[derive(Debug, Clone, Copy, Default)]
struct Time {
    hour: Option<i8>,
    days: i64,
}

impl Time {
    fn tell(self) {
        let now = ZonedDateTime::now();
        let then = match self.hour {
            Some(hour) => now.with().hour(hour).minute(40).build(),
            None => Ok(now.clone()),
        };
        let then = then.and_then(|then| then.checked_add(self.days.days()));
        // Fails only at the end of time.
        clock::set_ahead(
            then.map_or_else(|_| Default::default(), |then| then.duration_since(&now)),
        );
    }
}

fn offer_time(cx: &mut App) {
    let time = Rc::new(Cell::new(Time::default()));
    let (now, then) = (time.clone(), time.clone());
    let choice = Choice::of(
        "hour",
        "现在几点",
        &[
            (None, "clock", "看钟"),
            (Some(8), "8", "8:40"),
            (Some(14), "14", "14:40"),
            (Some(21), "21", "21:40"),
            (Some(1), "1", "1:40"),
        ],
        move |_| now.get().hour,
        move |hour, _| {
            then.set(Time { hour, ..then.get() });
            then.get().tell();
        },
    );
    lapis_devtools::offer(cx, choice.note("首页的问候和推荐跟着它变，回到首页时才换"));
    let now = time.clone();
    const DAYS: [Named<i64>; 3] = [
        (0, "today", "今天"),
        (1, "tomorrow", "明天"),
        (7, "next-week", "下周"),
    ];
    let choice = Choice::of(
        "day",
        "现在哪天",
        &DAYS,
        move |_| now.get().days,
        move |days, _| {
            time.set(Time { days, ..time.get() });
            time.get().tell();
        },
    );
    lapis_devtools::offer(
        cx,
        choice.note("页面上写的多久前和每天的推荐跟着它变，假数据里的时间不变"),
    );
}
