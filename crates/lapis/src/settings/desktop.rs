//! The lyrics that float over the desktop. What is chosen here is only kept;
//! the window they are in goes by it.

use gpui::{
    AnyElement, App, Context, Div, Effect, FontWeight, Hsla, IntoElement, SharedString, TextRun,
    Window, black, div, linear_color_stop, linear_gradient, prelude::*, px, relative, rgb, white,
    with_effect,
};
use lapis_store::settings::{
    Action, DesktopAlignment, DesktopLyrics, LyricColor, LyricDirection, Reach, SecondLine,
};
use lapis_ui::{ActiveTheme, IconName, Toast, toast};

use super::Shows;
use super::item::{Group, Item, setting};
use super::parts::{self, Slide, button, dots, segments, switch};
use crate::now::Now;

pub struct Content {
    size: Slide,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let artwork = crate::services::services(cx).artwork.clone();
        // One of the colours is that of the cover.
        cx.observe(&artwork, |_, _, cx| cx.notify()).detach();
        Self {
            size: Slide::new(
                (20., 72., 2.),
                &[],
                |settings| settings.desktop_lyrics.size.into(),
                |settings, size| settings.desktop_lyrics.size = size as u8,
                cx,
            ),
        }
    }
}

/// What is sung already is drawn in this. The same in light and dark: it lies
/// on whatever is on the desktop.
pub fn color(color: LyricColor, cx: &App) -> Hsla {
    rgb(match color {
        LyricColor::White => 0xffffff,
        LyricColor::Cover => {
            let palette = Now::get(cx).and_then(|now| now.palette(cx));
            let Some(palette) = palette else {
                return rgb(0xf0b7a4).into();
            };
            // Bright enough to be read on anything dark.
            let vibrant = Hsla::from(palette.vibrant);
            return Hsla {
                l: vibrant.l.max(0.78),
                ..vibrant
            };
        }
        LyricColor::Red => 0xff99a3,
        LyricColor::Amber => 0xfbcd68,
        LyricColor::Green => 0x80efb7,
        LyricColor::Blue => 0x87d5ff,
        LyricColor::Violet => 0xceb6fc,
        LyricColor::Ink => 0x17171b,
    })
    .into()
}

fn color_name(color: LyricColor) -> &'static str {
    match color {
        LyricColor::White => "白",
        LyricColor::Cover => "跟随封面",
        LyricColor::Red => "红",
        LyricColor::Amber => "琥珀",
        LyricColor::Green => "绿",
        LyricColor::Blue => "蓝",
        LyricColor::Violet => "紫",
        LyricColor::Ink => "墨",
    }
}

struct Sample {
    /// What is sung, and what is not.
    line: (&'static str, &'static str),
    next: &'static str,
    translation: &'static str,
    /// `None` for a song without it.
    romanization: Option<&'static str>,
}

/// One that is set top to bottom is written with ideographs.
const ACROSS: Sample = Sample {
    line: ("We lit the p", "aper lanterns by the shore"),
    next: "And watched them drift where we had been before",
    translation: "我们在岸边点亮纸灯笼",
    romanization: None,
};
const DOWN: Sample = Sample {
    line: ("夜明け前", "の駅で"),
    next: "君の声を探していた",
    translation: "在黎明前的车站",
    romanization: Some("yoake mae no eki de"),
};

/// A line of text with what makes it readable on anything.
struct Words {
    sung: SharedString,
    rest: SharedString,
    colors: (Hsla, Hsla),
    size: f32,
    weight: FontWeight,
    height: f32,
    edge: Option<(Hsla, Hsla)>,
    is_down: bool,
}

impl Words {
    fn text(&self, (sung, rest): (Hsla, Hsla)) -> Div {
        let part = |text: &SharedString, color: Hsla| {
            let part = div().flex_none().text_color(color);
            if self.is_down {
                let letters = text.chars().map(|letter| {
                    div()
                        .h(px(self.size))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(SharedString::from(letter.to_string()))
                });
                part.flex().flex_col().children(letters)
            } else {
                part.child(text.clone())
            }
        };
        div()
            .flex_none()
            .flex()
            .when(self.is_down, |text| {
                text.flex_col()
                    .items_center()
                    .w(px(self.size * self.height))
            })
            .whitespace_nowrap()
            .font_weight(self.weight)
            .text_size(px(self.size))
            .line_height(relative(if self.is_down { 1. } else { self.height }))
            .when(!self.sung.is_empty(), |text| {
                text.child(part(&self.sung, sung))
            })
            .child(part(&self.rest, rest))
    }

    fn draw(self) -> Div {
        // The same text a little off in every direction makes a line around it.
        let edge = self.edge.map(|colors| {
            const AROUND: [(f32, f32); 8] = [
                (-1.5, 0.),
                (1.5, 0.),
                (0., -1.5),
                (0., 1.5),
                (-1.1, -1.1),
                (1.1, -1.1),
                (-1.1, 1.1),
                (1.1, 1.1),
            ];
            let opaque = (colors.0.opacity(1.), colors.1.opacity(1.));
            let copies = AROUND.map(|(x, y)| {
                self.text(opaque)
                    .absolute()
                    .left(px(x + 2.))
                    .top(px(y + 2.))
                    .into_any_element()
            });
            with_effect(
                div().absolute().inset(px(-2.)).children(copies),
                Effect::new().opacity(colors.0.a),
            )
        });
        let text = self.text(self.colors);
        div().relative().flex_none().children(edge).child(text)
    }
}

/// How wide a text is.
fn width(text: &str, size: f32, weight: FontWeight, window: &Window, cx: &App) -> f32 {
    let mut font = cx.theme().font();
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    let line = window
        .text_system()
        .shape_line(text, px(size), &[run], None);
    line.width.as_f32()
}

/// The lyrics as they will look, on a desktop with a window or two.
fn preview(lyrics: &DesktopLyrics, room: f32, window: &Window, cx: &App) -> AnyElement {
    const TASKBAR: f32 = 12.;
    let is_down = lyrics.direction == LyricDirection::Vertical;
    let sample = if is_down { &DOWN } else { &ACROSS };
    let second = match lyrics.second_line {
        SecondLine::None => "",
        SecondLine::Next => sample.next,
        SecondLine::Translation => sample.translation,
        SecondLine::Romanization => sample.romanization.unwrap_or(sample.next),
    };
    let size = f32::from(lyrics.size);
    let (sung, rest) = sample.line;
    let (first, small) = if is_down {
        let size = size.min(44.);
        (size * 0.4, size * 0.3)
    } else {
        let (first, small) = (size * 0.72, size * 0.44);
        let whole = format!("{sung}{rest}");
        let wide = width(&whole, first, FontWeight::BOLD, window, cx).max(width(
            second,
            small,
            FontWeight::MEDIUM,
            window,
            cx,
        ));
        let fits = ((room - 32.) / wide).min(1.);
        (first * fits, small * fits)
    };
    let is_ink = lyrics.color == LyricColor::Ink;
    let edge = lyrics.outline.then(|| {
        let dark = black().opacity(0.55);
        (dark, dark)
    });
    let words = Words {
        sung: sung.into(),
        rest: rest.into(),
        colors: (color(lyrics.color, cx), white()),
        size: first,
        weight: FontWeight::BOLD,
        height: 1.25,
        edge: if is_ink {
            edge.map(|(_, rest)| (white().opacity(0.9), rest))
        } else {
            edge
        },
        is_down,
    };
    let below = (!second.is_empty()).then(|| Words {
        sung: SharedString::default(),
        rest: second.into(),
        colors: (white(), white().opacity(0.92)),
        size: small,
        weight: FontWeight::MEDIUM,
        height: 1.4,
        edge,
        is_down,
    });
    let window_art = |width: f32, height: f32| {
        div()
            .absolute()
            .w(relative(width))
            .h(px(height))
            .rounded(px(6.))
            .overflow_hidden()
            .bg(white().opacity(0.16))
            .child(div().h(px(9.)).bg(white().opacity(0.14)))
    };
    let text = div().absolute().flex();
    let text = if is_down {
        // The first line is the one on the right, as in a book.
        text.flex_row_reverse()
            .right(px(24.))
            .top(px(12.))
            .bottom(px(20.))
            .gap(px(4.))
    } else {
        text.flex_col().left(px(16.)).right(px(16.)).bottom(px(20.))
    };
    let text = match lyrics.alignment {
        DesktopAlignment::Start => text.items_start(),
        DesktopAlignment::Center => text.items_center(),
        DesktopAlignment::End => text.items_end(),
    };
    div()
        .relative()
        .h(px(168.))
        .rounded_t(cx.theme().radius_lg)
        .overflow_hidden()
        .bg(linear_gradient(
            160.,
            linear_color_stop(rgb(0x4a8fb5), 0.),
            linear_color_stop(rgb(0x5c3e71), 1.),
        ))
        .child(window_art(0.38, 74.).left(relative(0.07)).top(px(16.)))
        .child(window_art(0.32, 60.).right(relative(0.09)).top(px(30.)))
        .child(
            text.child(words.draw())
                .children(below.map(|below| below.draw())),
        )
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(TASKBAR))
                .bg(black().opacity(0.35)),
        )
        .into_any_element()
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let now = settings.desktop_lyrics.clone();
        let lyrics = now.clone();
        let previewed = Item::block("desktop-preview", "", move |window, cx| {
            let room = super::art::card_width(window) * 3. + 2. * 14. + 32.;
            preview(&lyrics, room, window, cx)
        })
        .flush()
        .silent();
        let shortcuts = &settings.shortcuts;
        let keys = shortcuts
            .get(Action::DesktopLyrics, Reach::Global)
            .filter(|_| shortcuts.global_enabled)
            .map(|keys| format!("随时可以按 {} 开关", crate::keys::written(keys)));
        let shown = Item::row("desktop-shown", "显示桌面歌词", move |_, _| {
            switch("desktop-shown", now.shown, |settings, on| {
                settings.desktop_lyrics.shown = on;
            })
        })
        .hint(keys.unwrap_or_default())
        .of([setting!(desktop_lyrics.shown)]);
        let locked = Item::row("desktop-locked", "锁定位置", move |_, _| {
            switch("desktop-locked", now.locked, |settings, on| {
                settings.desktop_lyrics.locked = on;
            })
        })
        .hint("锁定后鼠标会穿过歌词，点到后面的窗口")
        .words("穿透 固定")
        .of([setting!(desktop_lyrics.locked)]);

        let second = Item::row("desktop-second", "第二行", move |_, _| {
            segments(
                "desktop-second",
                &[
                    (SecondLine::None, "不显示"),
                    (SecondLine::Next, "下一句"),
                    (SecondLine::Translation, "翻译"),
                    (SecondLine::Romanization, "音译"),
                ],
                now.second_line,
                |settings, second| settings.desktop_lyrics.second_line = second,
            )
        })
        .hint(match now.second_line {
            SecondLine::Translation | SecondLine::Romanization => "这首歌没有时，显示下一句",
            _ => "",
        })
        .words("双行 单行 翻译 音译")
        .of([setting!(desktop_lyrics.second_line)]);
        let size = Item::row(
            "desktop-size",
            "字号",
            self.size.draw(format!("{} px", now.size)),
        )
        .words("大小")
        .of([setting!(desktop_lyrics.size)]);
        let colors = Item::row("desktop-color", "唱过的颜色", move |window, cx| {
            let choices: Vec<_> = LyricColor::ALL
                .iter()
                .map(|&it| (it, color_name(it).into(), color(it, cx)))
                .collect();
            // White on a light page, or dark on a dark one, is not seen.
            let ring = cx.theme().ink(0.5);
            dots(
                "desktop-color",
                choices,
                now.color,
                Some(ring),
                |settings, color| settings.desktop_lyrics.color = color,
                window,
                cx,
            )
        })
        .of([setting!(desktop_lyrics.color)]);
        let direction = Item::row("desktop-direction", "方向", move |_, _| {
            segments(
                "desktop-direction",
                &[
                    (LyricDirection::Horizontal, "横排"),
                    (LyricDirection::Vertical, "竖排"),
                ],
                now.direction,
                |settings, direction| settings.desktop_lyrics.direction = direction,
            )
        })
        .words("竖着")
        .of([setting!(desktop_lyrics.direction)]);
        let (start, end) = match now.direction {
            LyricDirection::Horizontal => ("居左", "居右"),
            LyricDirection::Vertical => ("靠上", "靠下"),
        };
        let alignment = Item::row("desktop-alignment", "对齐", move |_, _| {
            segments(
                "desktop-alignment",
                &[
                    (DesktopAlignment::Start, start),
                    (DesktopAlignment::Center, "居中"),
                    (DesktopAlignment::End, end),
                ],
                now.alignment,
                |settings, alignment| settings.desktop_lyrics.alignment = alignment,
            )
        })
        .words("居中 左 右")
        .of([setting!(desktop_lyrics.alignment)]);
        let outline = Item::row("desktop-outline", "文字描边", move |_, _| {
            switch("desktop-outline", now.outline, |settings, on| {
                settings.desktop_lyrics.outline = on;
            })
        })
        .hint("壁纸很亮或很花时也看得清")
        .words("阴影")
        .of([setting!(desktop_lyrics.outline)]);

        let full_screen = Item::row(
            "desktop-full-screen",
            "有全屏程序时隐藏",
            move |_, _| {
                switch(
                    "desktop-full-screen",
                    now.hide_in_full_screen,
                    |settings, on| settings.desktop_lyrics.hide_in_full_screen = on,
                )
            },
        )
        .words("游戏 视频")
        .of([setting!(desktop_lyrics.hide_in_full_screen)]);
        let paused = Item::row("desktop-paused", "暂停时隐藏", move |_, _| {
            switch("desktop-paused", now.hide_when_paused, |settings, on| {
                settings.desktop_lyrics.hide_when_paused = on;
            })
        })
        .of([setting!(desktop_lyrics.hide_when_paused)]);
        let place = Item::row("desktop-place", "位置", |_, _| {
            button("desktop-place", "放回屏幕底部", |_, cx| {
                parts::change(cx, |settings| {
                    settings.remembered.horizontal_lyrics = None;
                    settings.remembered.vertical_lyrics = None;
                });
                let back = Toast::new("桌面歌词已放回屏幕底部中间").icon(IconName::Captions);
                toast(cx, back);
            })
        })
        .words("找不到 重置 移动");

        vec![
            Group::new().item(previewed).item(shown).item(locked),
            Group::new()
                .item(second)
                .item(size)
                .item(colors)
                .item(direction)
                .item(alignment)
                .item(outline),
            Group::new().item(full_screen).item(paused).item(place),
        ]
    }
}
