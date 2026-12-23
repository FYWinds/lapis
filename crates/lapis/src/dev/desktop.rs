//! Options for the desktop lyrics, the mini player and the tray menu.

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
        "选择后打开迷你播放器，或切换到该大小",
        &[
            (None, "none", "不操作"),
            (Some(MiniView::Bar), "bar", "条形"),
            (Some(MiniView::Cover), "cover", "封面"),
            (Some(MiniView::Lyrics), "lyrics", "封面和歌词"),
            (Some(MiniView::Queue), "queue", "封面和播放队列"),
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
        "与右键单击托盘图标效果相同",
        &[(false, "none", "不操作"), (true, "open", "打开")],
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
            (LyricColor::White, "white", "白色"),
            (LyricColor::Cover, "cover", "跟随封面"),
            (LyricColor::Red, "red", "红色"),
            (LyricColor::Amber, "amber", "琥珀色"),
            (LyricColor::Green, "green", "绿色"),
            (LyricColor::Blue, "blue", "蓝色"),
            (LyricColor::Violet, "violet", "紫色"),
            (LyricColor::Ink, "ink", "黑色"),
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
        "桌面歌词：全屏程序运行时隐藏",
        &OFF_AND_ON,
        |settings| &mut settings.desktop_lyrics.hide_in_full_screen,
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice::of(
            "desk-covered",
            "桌面歌词：模拟全屏程序运行",
            &[(false, "no", "关"), (true, "yes", "开")],
            |cx| pretend(cx).is_covered,
            |is_covered, cx| cx.default_global::<Pretend>().is_covered = is_covered,
        ),
    );
    /// x, y and length.
    const PLACES: [Named<Option<(f32, f32, f32)>>; 4] = [
        (None, "default", "默认位置"),
        (Some((1900., 60., 780.)), "top", "屏幕顶部"),
        (Some((9000., -3000., 780.)), "gone", "已断开的屏幕上"),
        (Some((1200., 900., 420.)), "short", "长度较短"),
    ];
    deeds(
        "desk-place",
        "桌面歌词：位置",
        "横排和竖排的位置会一起修改",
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
