//! The page of the current song, the lyrics in it and in the panel, and where
//! a song goes that is to be heard next.

use gpui::{
    App, Context, FontWeight, IntoElement, Pixels, SharedString, Task, TextAlign, Window, canvas,
    div, prelude::*, px, relative,
};
use lapis_store::settings::{
    Backdrop, LyricAlignment, LyricFont, LyricSize, Lyrics, ModeAnimation, PageStyle, PlayNext,
};
use lapis_ui::{
    ActiveTheme, IconName, LyricFill, LyricPlace, LyricStyle, LyricText, MorphIcon, SelectOption,
    TimedWord,
};

use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, pictures, quiet_button, segments};
use super::{Shows, art, close};
use crate::lyrics::family;
use crate::player::{self, Door};
use crate::playing::controls;
use crate::playing::playback::Turned;
use crate::services::services;

const ANIMATIONS: [(ModeAnimation, &str); 3] = [
    (ModeAnimation::Replace, "替换"),
    (ModeAnimation::Blur, "模糊"),
    (ModeAnimation::Draw, "描边"),
];
const MODES: [IconName; 4] = [
    IconName::Repeat,
    IconName::RepeatOne,
    IconName::Shuffle,
    IconName::ListOrdered,
];

pub struct Content {
    /// Those that are on this machine.
    fonts: Vec<LyricFont>,
    /// How often the icon of each animation has changed.
    turns: [usize; ANIMATIONS.len()],
    _looking: Task<()>,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        // The pictures show the cover of what plays.
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let fonts = cx.text_system().clone();
        let looking = cx.background_spawn(async move { fonts.all_font_names() });
        Self {
            fonts: vec![LyricFont::Interface],
            turns: [0; ANIMATIONS.len()],
            _looking: cx.spawn(async move |this, cx| {
                let names = looking.await;
                let _ = this.update(cx, |this, cx| {
                    this.fonts = LyricFont::ALL
                        .iter()
                        .copied()
                        .filter(|font| {
                            // The system lists them by their names in its language,
                            // which are those they have here.
                            let is = |name: &String| {
                                Some(name.as_str()) == family(*font) || name == font_name(*font)
                            };
                            *font == LyricFont::Interface || names.iter().any(is)
                        })
                        .collect();
                    cx.notify();
                });
            }),
        }
    }
}

fn font_name(font: LyricFont) -> &'static str {
    match font {
        LyricFont::Interface => "跟随界面",
        LyricFont::Song => "宋体",
        LyricFont::Kai => "楷体",
        LyricFont::FangSong => "仿宋",
        LyricFont::DengXian => "等线",
    }
}

pub fn style_name(style: PageStyle) -> &'static str {
    match style {
        PageStyle::Split => "分栏",
        PageStyle::Lyrics => "歌词为主",
        PageStyle::Cover => "封面铺满",
    }
}

struct Line {
    text: &'static str,
    /// How much of it is sung already, in bytes.
    sung: usize,
    romanization: &'static str,
    translation: &'static str,
}

const LINES: [Line; 2] = [
    Line {
        text: "夜明け前の駅で",
        sung: "夜明け前".len(),
        romanization: "yoake mae no eki de",
        translation: "在黎明前的车站",
    },
    Line {
        text: "君の声を探していた",
        sung: 0,
        romanization: "kimi no koe wo sagashite ita",
        translation: "我寻找着你的声音",
    },
];

/// A line in the middle of being sung.
fn sung(
    line: &Line,
    size: Pixels,
    lyrics: &Lyrics,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let mut font = theme.font();
    font.weight = FontWeight::BOLD;
    if let Some(family) = family(lyrics.font) {
        font.family = family.into();
    }
    let words = [
        TimedWord {
            text: 0..line.sung,
            start: 0.,
            end: 1.,
        },
        TimedWord {
            text: line.sung..line.text.len(),
            start: 1.,
            end: 2.,
        },
    ];
    let style = LyricStyle {
        font,
        size,
        line_height: 1.28,
        wrap: None,
        vertical: false,
    };
    let text = LyricText::new(line.text, &words, &style, window);
    let fill = LyricFill {
        lit: theme.text,
        unlit: theme.ink(0.4),
        soft: size * 0.5,
        sink: size * 0.045,
        rise: 0.8,
    };
    let align = match lyrics.alignment {
        LyricAlignment::Left => 0.,
        LyricAlignment::Center => 0.5,
        LyricAlignment::Right => 1.,
    };
    let height = text.size().height;
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let place = LyricPlace {
                origin: bounds.origin,
                room: bounds.size.width,
                align,
            };
            text.paint_at(place, 1., &fill, window);
        },
    )
    .w_full()
    .h(height)
}

/// Two lines the way the lyrics will look.
fn preview(lyrics: &Lyrics, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let size = match lyrics.size {
        LyricSize::Small => 0.86,
        LyricSize::Medium => 1.,
        LyricSize::Large => 1.16,
    } * 21.;
    let lines = LINES.iter().enumerate().map(|(index, line)| {
        let is_sung = index == 0;
        let small = |text: &'static str| {
            div()
                .mt(px(2.))
                .text_size(px(size * 0.6))
                .line_height(relative(1.38))
                .text_color(theme.text_secondary)
                .child(text)
        };
        let words = if is_sung && lyrics.word_by_word {
            sung(line, px(size), lyrics, window, cx).into_any_element()
        } else {
            SharedString::new_static(line.text).into_any_element()
        };
        div()
            .opacity(if is_sung { 1. } else { 0.4 })
            .child(
                div()
                    .text_size(px(size))
                    .line_height(relative(1.28))
                    .font_weight(FontWeight::BOLD)
                    .child(words),
            )
            .when(lyrics.romanization, |it| it.child(small(line.romanization)))
            .when(lyrics.translation, |it| it.child(small(line.translation)))
    });
    div()
        .min_h(px(128.))
        .px(px(24.))
        .pt(px(20.))
        .pb(px(18.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(size * 0.55))
        .text_align(match lyrics.alignment {
            LyricAlignment::Left => TextAlign::Left,
            LyricAlignment::Center => TextAlign::Center,
            LyricAlignment::Right => TextAlign::Right,
        })
        .when_some(family(lyrics.font), |lines, family| {
            lines.font_family(family)
        })
        .children(lines)
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let now = settings.now_playing.clone();
        let lyrics = settings.lyrics.clone();

        let style = now.style;
        let styles = Item::block("page-style", "播放页样式", move |window, cx| {
            let choices = PageStyle::ALL
                .iter()
                .map(|&style| Picture::new(style, style_name(style), art::page(style, cx)));
            let choices: Vec<_> = choices.collect();
            let field = setting!(now_playing.style);
            pictures("page-style", Framing::Framed, choices, field, window, cx)
        })
        .words("全屏 背景 封面 分栏")
        .of(setting!(now_playing.style));
        let look = quiet_button("see-page", "打开看看", IconName::Maximize, |_, cx| {
            if services(cx).playback.read(cx).track().is_some() {
                close(cx);
                player::open(Door::Bar, cx);
            }
        })
        .disabled(services(cx).playback.read(cx).track().is_none());

        let backdrops = Item::segments(
            "page-backdrop",
            "流动背景",
            setting!(now_playing.backdrop),
            &[(Backdrop::Clouds, "云雾"), (Backdrop::Mesh, "网格")],
        )
        .hint("只有“歌词为主”后面有")
        .dim(style != PageStyle::Lyrics)
        .words("全屏 背景 动画");

        let shown = lyrics.clone();
        let previewed = Item::block("lyrics-preview", "", move |window, cx| {
            preview(&shown, window, cx)
        })
        .flush()
        .silent();
        let sizes = Item::segments(
            "lyric-size",
            "歌词字号",
            setting!(lyrics.size),
            &[
                (LyricSize::Small, "小"),
                (LyricSize::Medium, "中"),
                (LyricSize::Large, "大"),
            ],
        )
        .words("大小 字体");
        let fonts = self.fonts.clone();
        let fonts = fonts
            .into_iter()
            .map(|font| (font, SelectOption::new(font_name(font))));
        let fonts = Item::pick("lyric-font", "歌词字体", setting!(lyrics.font), 140., fonts)
            .words("宋体 楷体");
        let alignment = Item::row("lyric-alignment", "歌词对齐", |_, cx| {
            let choices = [
                (LyricAlignment::Left, "居左"),
                (LyricAlignment::Center, "居中"),
                (LyricAlignment::Right, "居右"),
            ];
            segments("lyric-alignment", &choices, setting!(lyrics.alignment), cx).icons([
                IconName::AlignStart,
                IconName::AlignCenter,
                IconName::AlignEnd,
            ])
        })
        .words("居中 左 右")
        .of(setting!(lyrics.alignment));
        let words = Item::switch("lyric-words", "逐字跟唱", setting!(lyrics.word_by_word))
            .hint("有逐字歌词时，唱到哪个字亮到哪个字")
            .words("逐行 卡拉OK");
        let translation = Item::switch(
            "lyric-translation",
            "显示翻译",
            setting!(lyrics.translation),
        )
        .words("译文 中文");
        let romanization = Item::switch(
            "lyric-romanization",
            "显示音译",
            setting!(lyrics.romanization),
        )
        .words("罗马音 拼音 注音");

        let play_next = settings.playback.play_next;
        let queue = Item::segments(
            "play-next",
            "下一首播放",
            setting!(playback.play_next),
            &[(PlayNext::Next, "紧接着放"), (PlayNext::Line, "排队放")],
        )
        .hint(match play_next {
            PlayNext::Next => "插到正在放的后面，后加的先放",
            PlayNext::Line => "先加的先放，放完再回到原来的列表",
        })
        .words("队列 插队 排队 加到队列 接下来");

        let (animation, turns, this) = (now.mode_animation, self.turns, cx.weak_entity());
        let animations = Item::block(
            "mode-animation",
            "播放模式按钮的切换动画",
            move |window, cx| {
                let turn = move |index: usize, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| {
                        this.turns[index] += 1;
                        cx.notify();
                    });
                };
                let theme = cx.theme();
                let (back, color) = (theme.ink(0.04), theme.text);
                let choices: Vec<_> = ANIMATIONS
                    .iter()
                    .enumerate()
                    .map(|(index, (animation, name))| {
                        let icon = MODES[turns[index] % MODES.len()];
                        let icon = MorphIcon::new(("mode-sample", index), icon, px(26.), color)
                            .style(controls::morph(*animation));
                        let art = div()
                            .h(px(72.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(back)
                            .child(icon);
                        let turn = turn.clone();
                        Picture::new(*animation, *name, art).on_enter(move |_, cx| turn(index, cx))
                    })
                    .collect();
                let act = move |chosen: ModeAnimation, _: &mut Window, cx: &mut App| {
                    if let Some(at) = ANIMATIONS.iter().position(|it| it.0 == chosen) {
                        turn(at, cx);
                    }
                    parts::change(cx, |settings| settings.now_playing.mode_animation = chosen);
                };
                parts::pictures_that(
                    "mode-animation",
                    Framing::Framed,
                    choices,
                    animation,
                    act,
                    window,
                    cx,
                )
            },
        )
        .words("图标 动效 随机 循环")
        .of(setting!(now_playing.mode_animation));

        vec![
            Group::titled("样式")
                .tools(look)
                .item(styles)
                .item(backdrops),
            Group::titled("歌词")
                .item(previewed)
                .item(sizes)
                .item(fonts)
                .item(alignment)
                .item(words)
                .item(translation)
                .item(romanization),
            Group::titled("播放队列").item(queue),
            Group::titled("播放模式按钮的切换动画").item(animations),
        ]
    }
}
