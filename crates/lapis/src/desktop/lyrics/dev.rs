//! What the development panel can change about the lyrics on the desktop, and
//! what they say about themselves to a script.

use std::{cell::Cell, rc::Rc};

use gpui::App;
use lapis_devtools::Choice;
use lapis_store::settings::{
    self, DesktopAlignment, LyricColor, LyricDirection, LyricsPlace, SecondLine,
};

use super::Shared;
use crate::services::{are_installed, services};

thread_local! {
    static FRAMES: Cell<u32> = const { Cell::new(0) };
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn count_frame() {
    FRAMES.set(FRAMES.get() + 1);
}

/// Whether something is to be taken to fill the screen.
pub(super) fn is_covered() -> bool {
    COVERED.get()
}

fn offer_setting<T: Copy + PartialEq + 'static>(
    id: &'static str,
    title: &'static str,
    options: &[(T, &'static str, &'static str)],
    get: fn(&settings::DesktopLyrics) -> T,
    set: fn(&mut settings::DesktopLyrics, T),
    cx: &mut App,
) {
    let values: Rc<[T]> = options.iter().map(|(value, ..)| *value).collect();
    let known = values.clone();
    lapis_devtools::offer(
        cx,
        Choice {
            id,
            title,
            note: "",
            options: options.iter().map(|(_, id, name)| (*id, *name)).collect(),
            current: Box::new(move |cx| {
                if !are_installed(cx) {
                    return 0;
                }
                let now = get(&services(cx).settings.read(cx).desktop_lyrics);
                known.iter().position(|value| *value == now).unwrap_or(0)
            }),
            choose: Rc::new(move |index, cx| {
                if are_installed(cx) {
                    let preferences = services(cx).engine.preferences();
                    let value = values[index];
                    preferences.update(|settings| set(&mut settings.desktop_lyrics, value));
                }
            }),
        },
    );
}

pub fn offer(cx: &mut App) {
    const SWITCH: [(bool, &str, &str); 2] = [(false, "off", "关"), (true, "on", "开")];
    offer_setting(
        "desk",
        "桌面歌词",
        &SWITCH,
        |look| look.shown,
        |look, on| look.shown = on,
        cx,
    );
    offer_setting(
        "desk-lock",
        "桌面歌词：锁定",
        &SWITCH,
        |look| look.locked,
        |look, on| look.locked = on,
        cx,
    );
    offer_setting(
        "desk-second",
        "桌面歌词：第二行",
        &[
            (SecondLine::None, "none", "不显示"),
            (SecondLine::Next, "next", "下一句"),
            (SecondLine::Translation, "translation", "翻译"),
            (SecondLine::Romanization, "romanization", "音译"),
        ],
        |look| look.second_line,
        |look, second| look.second_line = second,
        cx,
    );
    offer_setting(
        "desk-size",
        "桌面歌词：字号",
        &[20_u8, 34, 48, 72].map(|size| {
            let name = match size {
                20 => "20",
                34 => "34",
                48 => "48",
                _ => "72",
            };
            (size, name, name)
        }),
        |look| look.size,
        |look, size| look.size = size,
        cx,
    );
    offer_setting(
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
        |look| look.color,
        |look, color| look.color = color,
        cx,
    );
    offer_setting(
        "desk-direction",
        "桌面歌词：方向",
        &[
            (LyricDirection::Horizontal, "horizontal", "横排"),
            (LyricDirection::Vertical, "vertical", "竖排"),
        ],
        |look| look.direction,
        |look, direction| look.direction = direction,
        cx,
    );
    offer_setting(
        "desk-alignment",
        "桌面歌词：对齐",
        &[
            (DesktopAlignment::Start, "start", "开头"),
            (DesktopAlignment::Center, "center", "居中"),
            (DesktopAlignment::End, "end", "结尾"),
        ],
        |look| look.alignment,
        |look, alignment| look.alignment = alignment,
        cx,
    );
    offer_setting(
        "desk-outline",
        "桌面歌词：描边",
        &SWITCH,
        |look| look.outline,
        |look, on| look.outline = on,
        cx,
    );
    offer_setting(
        "desk-hide-paused",
        "桌面歌词：暂停时隐藏",
        &SWITCH,
        |look| look.hide_when_paused,
        |look, on| look.hide_when_paused = on,
        cx,
    );
    offer_setting(
        "desk-hide-covered",
        "桌面歌词：有全屏时隐藏",
        &SWITCH,
        |look| look.hide_in_full_screen,
        |look, on| look.hide_in_full_screen = on,
        cx,
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "desk-covered",
            title: "桌面歌词：当作有全屏程序",
            note: "",
            options: vec![("no", "没有"), ("yes", "有")],
            current: Box::new(|_| COVERED.get().into()),
            choose: Rc::new(|index, _| COVERED.set(index == 1)),
        },
    );
    lapis_devtools::offer(
        cx,
        Choice {
            id: "desk-place",
            title: "桌面歌词：位置",
            note: "两个方向一起改",
            options: vec![
                ("default", "没有移动过"),
                ("top", "屏幕顶上"),
                ("gone", "在一块不在了的屏幕上"),
                ("short", "短的一条"),
            ],
            current: Box::new(|_| 0),
            choose: Rc::new(|index, cx| {
                if !are_installed(cx) {
                    return;
                }
                let place = |x, y, length| Some(LyricsPlace { x, y, length });
                let place = match index {
                    1 => place(1900., 60., 780.),
                    2 => place(9000., -3000., 780.),
                    3 => place(1200., 900., 420.),
                    _ => None,
                };
                let preferences = services(cx).engine.preferences();
                preferences.update(|settings| {
                    settings.remembered.horizontal_lyrics = place.clone();
                    settings.remembered.vertical_lyrics = place;
                });
            }),
        },
    );
}

/// Where everything is, in physical pixels, and how many frames were drawn.
pub fn report(cx: &App) -> String {
    let Some(Shared(desk)) = cx.try_global() else {
        return String::new();
    };
    let desk = desk.read(cx);
    let rect = |it: windows::Win32::Foundation::RECT| {
        format!("{},{},{},{}", it.left, it.top, it.right, it.bottom)
    };
    let strip = desk.tools.part(desk.tools.strip, 1.);
    format!(
        "desk open={} visible={} covered={} shown={:?} text={} real={} tools={} strip={} part={} \
         panel={:?} size={} scale={} frames={} places={:?}",
        desk.windows.is_some(),
        desk.is_visible,
        desk.is_covered,
        desk.shown(),
        rect(desk.text),
        (desk.windows.as_ref()).map_or_else(String::new, |it| rect(it.text_handle.rect())),
        rect(desk.tools.window),
        rect(strip),
        desk.part.map(rect).unwrap_or_default(),
        desk.panel,
        desk.look.size,
        desk.scale,
        FRAMES.get(),
        desk.places,
    )
}
