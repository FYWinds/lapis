//! The lyrics on the desktop and the mini player.

use gpui::App;
use lapis_devtools::Choice;
use lapis_store::settings::{
    DesktopAlignment, LyricColor, LyricDirection, LyricsPlace, MiniView, SecondLine,
};

use super::{
    Named, OFF_AND_ON, deeds,
    machine::{Pretend, pretend},
    setting,
};
use crate::desktop::{mini, tray_menu};

pub fn offer(cx: &mut App) {
    deeds(
        "mini",
        "迷你播放器",
        "点一下就打开，或换成这个样子",
        &[
            (None, "none", "照旧"),
            (Some(MiniView::Bar), "bar", "一条"),
            (Some(MiniView::Cover), "cover", "封面"),
            (Some(MiniView::Lyrics), "lyrics", "封面和歌词"),
            (Some(MiniView::Queue), "queue", "封面和队列"),
        ],
        |view, cx| {
            if let Some(view) = view {
                mini::open(view, cx);
            }
        },
        cx,
    );
    deeds(
        "tray",
        "托盘菜单",
        "和右键托盘图标一样",
        &[(false, "none", "照旧"), (true, "open", "打开")],
        |opens, cx| {
            if opens {
                tray_menu::open(cx);
            }
        },
        cx,
    );
    setting(
        "desk",
        "桌面歌词",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.shown,
        cx,
    );
    setting(
        "desk-lock",
        "桌面歌词：锁定",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.locked,
        cx,
    );
    setting(
        "desk-second",
        "桌面歌词：第二行",
        &[
            (SecondLine::None, "none", "不显示"),
            (SecondLine::Next, "next", "下一句"),
            (SecondLine::Translation, "translation", "翻译"),
            (SecondLine::Romanization, "romanization", "音译"),
        ],
        |settings| &mut settings.desktop_lyrics.second_line,
        cx,
    );
    setting(
        "desk-size",
        "桌面歌词：字号",
        &[
            (20, "20", "20"),
            (34, "34", "34"),
            (48, "48", "48"),
            (72, "72", "72"),
        ],
        |settings| &mut settings.desktop_lyrics.size,
        cx,
    );
    setting(
        "desk-color",
        "桌面歌词：颜色",
        &[
            (LyricColor::White, "white", "白"),
            (LyricColor::Cover, "cover", "跟随封面"),
            (LyricColor::Red, "red", "红"),
            (LyricColor::Amber, "amber", "琥珀"),
            (LyricColor::Green, "green", "绿"),
            (LyricColor::Blue, "blue", "蓝"),
            (LyricColor::Violet, "violet", "紫"),
            (LyricColor::Ink, "ink", "墨"),
        ],
        |settings| &mut settings.desktop_lyrics.color,
        cx,
    );
    setting(
        "desk-direction",
        "桌面歌词：方向",
        &[
            (LyricDirection::Horizontal, "horizontal", "横排"),
            (LyricDirection::Vertical, "vertical", "竖排"),
        ],
        |settings| &mut settings.desktop_lyrics.direction,
        cx,
    );
    setting(
        "desk-alignment",
        "桌面歌词：对齐",
        &[
            (DesktopAlignment::Start, "start", "开头"),
            (DesktopAlignment::Center, "center", "居中"),
            (DesktopAlignment::End, "end", "结尾"),
        ],
        |settings| &mut settings.desktop_lyrics.alignment,
        cx,
    );
    setting(
        "desk-outline",
        "桌面歌词：描边",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.outline,
        cx,
    );
    setting(
        "desk-hide-paused",
        "桌面歌词：暂停时隐藏",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.hide_when_paused,
        cx,
    );
    setting(
        "desk-hide-covered",
        "桌面歌词：有全屏时隐藏",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.hide_in_full_screen,
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "desk-covered",
            "桌面歌词：当作有全屏程序",
            &[(false, "no", "没有"), (true, "yes", "有")],
            |cx| pretend(cx).is_covered,
            |is_covered, cx| cx.default_global::<Pretend>().is_covered = is_covered,
        ),
    );
    /// From the left, from the top, and how long.
    const PLACES: [Named<Option<(f32, f32, f32)>>; 4] = [
        (None, "default", "没有移动过"),
        (Some((1900., 60., 780.)), "top", "屏幕顶上"),
        (Some((9000., -3000., 780.)), "gone", "在一块不在了的屏幕上"),
        (Some((1200., 900., 420.)), "short", "短的一条"),
    ];
    deeds(
        "desk-place",
        "桌面歌词：位置",
        "两个方向一起改",
        &PLACES,
        |place, cx| {
            let place = place.map(|(x, y, length)| LyricsPlace { x, y, length });
            crate::settings::change(cx, |settings| {
                settings.remembered.horizontal_lyrics = place.clone();
                settings.remembered.vertical_lyrics = place;
            });
        },
        cx,
    );
}
