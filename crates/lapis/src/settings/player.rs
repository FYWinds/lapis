//! The page of the current song, the lyrics there and in the panel, and where
//! "play next" inserts songs into the queue.

use gpui::{
    App, Context, Font, FontWeight, IntoElement, Pixels, SharedString, Task, TextAlign, Window,
    canvas, div, prelude::*, px, relative,
};
use lapis_store::settings::{
    Backdrop, HeartbeatPick, LyricAlignment, LyricFont, LyricSize, Lyrics, ModeAnimation,
    PageStyle, PlayNext,
};
use lapis_text::Script;
use lapis_ui::{
    ActiveTheme, IconName, LyricFill, LyricPlace, LyricStyle, LyricText, MorphIcon, SelectOption,
    TimedWord,
};

use super::item::{Group, Item, setting};
use super::parts::{self, Framing, Picture, pictures, quiet_button, segments};
use super::{Shows, art, close};
use crate::lyrics::{capsule, family};
use crate::player::{self, Door};
use crate::playing::controls;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::text::{Say, common, settings_player as text};

const ANIMATIONS: [(ModeAnimation, Say); 3] = [
    (ModeAnimation::Replace, text::mode_animation_replace),
    (ModeAnimation::Blur, text::mode_animation_blur),
    (ModeAnimation::Draw, text::mode_animation_draw),
];
const MODES: [IconName; 4] = [
    IconName::Repeat,
    IconName::RepeatOne,
    IconName::Shuffle,
    IconName::ListOrdered,
];

pub struct Content {
    /// The fonts that are installed on this machine.
    fonts: Vec<LyricFont>,
    /// How many times the sample icon of each animation has changed.
    turns: [usize; ANIMATIONS.len()],
    _looking: Task<()>,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        // The previews show the cover of the current track.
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
                            // The system lists fonts by their localised names.
                            let is = |name: &String| {
                                let name = Some(name.as_str());
                                name == family(*font) || name == chinese_name(*font)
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

/// The name of the font on a Chinese system, regardless of the language of the
/// app.
fn chinese_name(font: LyricFont) -> Option<&'static str> {
    Some(match font {
        LyricFont::Interface => return None,
        LyricFont::Song => "宋体",
        LyricFont::Kai => "楷体",
        LyricFont::FangSong => "仿宋",
        LyricFont::DengXian => "等线",
    })
}

fn font_name(font: LyricFont) -> &'static str {
    match font {
        LyricFont::Interface => text::lyric_font_interface(),
        LyricFont::Song => text::lyric_font_song(),
        LyricFont::Kai => text::lyric_font_kai(),
        LyricFont::FangSong => text::lyric_font_fang_song(),
        LyricFont::DengXian => text::lyric_font_deng_xian(),
    }
}

pub fn style_name(style: PageStyle) -> &'static str {
    match style {
        PageStyle::Split => text::style_split(),
        PageStyle::Lyrics => text::style_lyrics(),
        PageStyle::Cover => text::style_cover(),
    }
}

struct Line {
    text: &'static str,
    /// The length of the part that has already been sung, in bytes.
    sung: usize,
    romanization: &'static str,
    translation: Say,
}

const LINES: [Line; 2] = [
    Line {
        text: "夜明け前の駅で",
        sung: "夜明け前".len(),
        romanization: "yoake mae no eki de",
        translation: text::sample_first,
    },
    Line {
        text: "君の声を探していた",
        sung: 0,
        romanization: "kimi no koe wo sagashite ita",
        translation: text::sample_second,
    },
];

/// A line that is partly sung, highlighted word by word.
fn sung(
    line: &Line,
    size: Pixels,
    font: Font,
    lyrics: &Lyrics,
    window: &Window,
    cx: &App,
) -> impl IntoElement + use<> {
    let theme = cx.theme();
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

/// Preview of the lyrics with two lines.
fn preview(lyrics: &Lyrics, window: &Window, cx: &App) -> impl IntoElement + use<> {
    let theme = cx.theme();
    let size = match lyrics.size {
        LyricSize::Small => 0.86,
        LyricSize::Medium => 1.,
        LyricSize::Large => 1.16,
    } * 21.;
    let mut font = theme.lyric_font(Script::Japanese);
    font.weight = FontWeight::BOLD;
    if let Some(family) = family(lyrics.font) {
        font.family = family.into();
    }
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
            sung(line, px(size), font.clone(), lyrics, window, cx).into_any_element()
        } else {
            SharedString::new_static(line.text).into_any_element()
        };
        div()
            .opacity(if is_sung { 1. } else { 0.4 })
            .child(
                div()
                    .text_size(px(size))
                    .line_height(relative(1.28))
                    .font(font.clone())
                    .child(words),
            )
            .when(lyrics.romanization, |it| it.child(small(line.romanization)))
            .when(lyrics.translation, |it| {
                it.child(small((line.translation)()))
            })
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
        let styles = Item::block("page-style", text::style(), move |window, cx| {
            let choices = PageStyle::ALL
                .iter()
                .map(|&style| Picture::new(style, style_name(style), art::page(style, cx)));
            let choices: Vec<_> = choices.collect();
            let field = setting!(now_playing.style);
            pictures("page-style", Framing::Framed, choices, field, window, cx)
        })
        .words(text::style_words())
        .of(setting!(now_playing.style));
        let look = quiet_button(
            "see-page",
            text::style_see(),
            IconName::Maximize,
            |_, cx| {
                if services(cx).playback.read(cx).track().is_some() {
                    close(cx);
                    player::open(Door::Bar, cx);
                }
            },
        )
        .disabled(services(cx).playback.read(cx).track().is_none());

        let backdrops = Item::segments(
            "page-backdrop",
            text::backdrop(),
            setting!(now_playing.backdrop),
            &[
                (Backdrop::Clouds, text::backdrop_clouds()),
                (Backdrop::Mesh, text::backdrop_mesh()),
            ],
        )
        .hint(text::backdrop_hint())
        .dim(style != PageStyle::Lyrics)
        .words(text::backdrop_words());

        let shown = lyrics.clone();
        let previewed = Item::block("lyrics-preview", "", move |window, cx| {
            preview(&shown, window, cx)
        })
        .flush()
        .silent();
        let sizes = Item::segments(
            "lyric-size",
            text::lyric_size(),
            setting!(lyrics.size),
            &[
                (LyricSize::Small, text::lyric_size_small()),
                (LyricSize::Medium, text::lyric_size_medium()),
                (LyricSize::Large, text::lyric_size_large()),
            ],
        )
        .words(text::lyric_size_words());
        let fonts = self.fonts.clone();
        let fonts = fonts
            .into_iter()
            .map(|font| (font, SelectOption::new(font_name(font))));
        let fonts = Item::pick(
            "lyric-font",
            text::lyric_font(),
            setting!(lyrics.font),
            140.,
            fonts,
        )
        .words(text::lyric_font_words());
        let alignment = Item::row("lyric-alignment", text::lyric_alignment(), |_, cx| {
            let choices = [
                (LyricAlignment::Left, common::align_left()),
                (LyricAlignment::Center, common::align_center()),
                (LyricAlignment::Right, common::align_right()),
            ];
            segments("lyric-alignment", &choices, setting!(lyrics.alignment), cx).icons([
                IconName::AlignStart,
                IconName::AlignCenter,
                IconName::AlignEnd,
            ])
        })
        .words(text::lyric_alignment_words())
        .of(setting!(lyrics.alignment));
        let words = Item::switch(
            "lyric-words",
            text::word_by_word(),
            setting!(lyrics.word_by_word),
        )
        .hint(text::word_by_word_hint())
        .words(text::word_by_word_words());
        let translation = Item::switch(
            "lyric-translation",
            text::translation(),
            setting!(lyrics.translation),
        )
        .words(text::translation_words());
        let romanization = Item::switch(
            "lyric-romanization",
            text::romanization(),
            setting!(lyrics.romanization),
        )
        .words(text::romanization_words());

        let island = Item::switch("island", text::island(), setting!(lyric_island.shown))
            .hint(text::island_hint())
            .words(text::island_words());
        let is_off = !settings.lyric_island.shown;
        let island_position = Item::segments(
            "island-position",
            text::island_position(),
            setting!(lyric_island.position),
            &capsule::positions(),
        )
        .dim(is_off)
        .words(text::island_position_words());
        let island_romanization = Item::switch(
            "island-romanization",
            text::island_romanization(),
            setting!(lyric_island.romanization),
        )
        .hint(text::island_romanization_hint())
        .dim(is_off)
        .words(text::island_romanization_words());
        let island_translation = Item::switch(
            "island-translation",
            text::island_translation(),
            setting!(lyric_island.translation),
        )
        .hint(text::island_translation_hint())
        .dim(is_off)
        .words(text::island_translation_words());

        let play_next = settings.playback.play_next;
        let queue = Item::segments(
            "play-next",
            text::play_next(),
            setting!(playback.play_next),
            &[
                (PlayNext::Next, text::play_next_front()),
                (PlayNext::Line, text::play_next_line()),
            ],
        )
        .hint(match play_next {
            PlayNext::Next => text::play_next_hint_front(),
            PlayNext::Line => text::play_next_hint_line(),
        })
        .words(text::play_next_words());

        let heartbeat = Item::segments(
            "heartbeat-pick",
            text::heartbeat_pick(),
            setting!(playback.heartbeat_pick),
            &[
                (HeartbeatPick::Replace, text::heartbeat_pick_replace()),
                (HeartbeatPick::CutIn, text::heartbeat_pick_cut_in()),
                (HeartbeatPick::Restart, text::heartbeat_pick_restart()),
            ],
        )
        .hint(match settings.playback.heartbeat_pick {
            HeartbeatPick::Replace => text::heartbeat_pick_hint_replace(),
            HeartbeatPick::CutIn => text::heartbeat_pick_hint_cut_in(),
            HeartbeatPick::Restart => text::heartbeat_pick_hint_restart(),
        })
        .words(text::heartbeat_pick_words());

        let (animation, turns, this) = (now.mode_animation, self.turns, cx.weak_entity());
        let animations = Item::block(
            "mode-animation",
            text::mode_animation(),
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
                        Picture::new(*animation, name(), art).on_enter(move |_, cx| turn(index, cx))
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
        .words(text::mode_animation_words())
        .of(setting!(now_playing.mode_animation));

        vec![
            Group::titled(text::group_style())
                .tools(look)
                .item(styles)
                .item(backdrops),
            Group::titled(common::lyrics())
                .item(previewed)
                .item(sizes)
                .item(fonts)
                .item(alignment)
                .item(words)
                .item(translation)
                .item(romanization),
            Group::titled(common::lyric_island())
                .item(island)
                .item(island_position)
                .item(island_romanization)
                .item(island_translation),
            Group::titled(common::queue()).item(queue).item(heartbeat),
            Group::titled(text::mode_animation()).item(animations),
        ]
    }
}
