//! The settings of the desktop lyrics. This section only stores them; the lyrics
//! window applies them.

use gpui::{
    AnyElement, App, Context, Div, Effect, Font, FontWeight, Hsla, IntoElement, SharedString,
    TextRun, Window, black, div, linear_color_stop, linear_gradient, prelude::*, px, relative, rgb,
    white, with_effect,
};
use lapis_store::settings::{
    Action, DesktopAlignment, DesktopLyrics, LyricColor, LyricDirection, Reach, SecondLine,
};
use lapis_text::Script;
use lapis_ui::{ActiveTheme, IconName, Toast, toast};

use super::Shows;
use super::item::{Group, Item, setting};
use super::parts::{self, Slide, button, dots};
use crate::desktop::lyrics::{
    ink::{self, Ink},
    names::{alignments, directions, second_lines},
};
use crate::playing::now::Now;
use crate::text::settings_desktop as text;

pub struct Content {
    size: Slide,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let artwork = crate::services::services(cx).artwork.clone();
        // One of the colors is taken from the cover.
        cx.observe(&artwork, |_, _, cx| cx.notify()).detach();
        Self {
            size: Slide::new((20., 72., 2.), &[], setting!(desktop_lyrics.size), cx),
        }
    }
}

/// The color of the part that has already been sung.
fn lit(color: LyricColor, cx: &App) -> Hsla {
    let cover = Now::get(cx).and_then(|now| now.palette(cx));
    Ink::new(color, cover.as_ref()).lit
}

struct Sample {
    script: Script,
    /// The part that has been sung, and the rest.
    line: (&'static str, &'static str),
    next: &'static str,
    translation: fn() -> &'static str,
    /// `None` if the song has no romanization.
    romanization: Option<&'static str>,
}

/// Horizontal lyrics use an English sample, vertical lyrics a Japanese one.
const ACROSS: Sample = Sample {
    script: Script::Usual,
    line: ("We lit the p", "aper lanterns by the shore"),
    next: "And watched them drift where we had been before",
    translation: text::sample_across,
    romanization: None,
};
const DOWN: Sample = Sample {
    script: Script::Japanese,
    line: ("夜明け前", "の駅で"),
    next: "君の声を探していた",
    translation: text::sample_down,
    romanization: Some("yoake mae no eki de"),
};

/// A line of text with an optional outline that keeps it readable on any
/// background.
struct Words {
    sung: SharedString,
    rest: SharedString,
    colors: (Hsla, Hsla),
    font: Font,
    size: f32,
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
            .font(self.font.clone())
            .text_size(px(self.size))
            .line_height(relative(if self.is_down { 1. } else { self.height }))
            .when(!self.sung.is_empty(), |text| {
                text.child(part(&self.sung, sung))
            })
            .child(part(&self.rest, rest))
    }

    fn draw(self) -> Div {
        // Copies of the text, slightly offset in every direction, form the
        // outline.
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

/// Preview of the lyrics on a desktop with two windows.
fn preview(lyrics: &DesktopLyrics, room: f32, window: &Window, cx: &App) -> AnyElement {
    const TASKBAR: f32 = 12.;
    let is_down = lyrics.direction == LyricDirection::Vertical;
    let sample = if is_down { &DOWN } else { &ACROSS };
    let second = match lyrics.second_line {
        SecondLine::None => "",
        SecondLine::Next => sample.next,
        SecondLine::Translation => (sample.translation)(),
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
    let font = |script, weight| Font {
        weight,
        ..cx.theme().lyric_font(script)
    };
    let second_script = match lyrics.second_line {
        SecondLine::Next => sample.script,
        _ => Script::Usual,
    };
    let words = Words {
        sung: sung.into(),
        rest: rest.into(),
        colors: (lit(lyrics.color, cx), white()),
        font: font(sample.script, FontWeight::BOLD),
        size: first,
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
        font: font(second_script, FontWeight::MEDIUM),
        size: small,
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
        // The first line is on the right, as in a book.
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
            preview(&lyrics, super::room(window), window, cx)
        })
        .flush()
        .silent();
        let shortcuts = &settings.shortcuts;
        let keys = shortcuts
            .get(Action::DesktopLyrics, Reach::Global)
            .filter(|_| shortcuts.global_enabled)
            .map(|keys| text::shown_hint(crate::app::keys::written(keys)));
        let shown = Item::switch(
            "desktop-shown",
            text::shown(),
            setting!(desktop_lyrics.shown),
        )
        .hint(keys.unwrap_or_default());
        let locked = Item::switch(
            "desktop-locked",
            text::locked(),
            setting!(desktop_lyrics.locked),
        )
        .hint(text::locked_hint())
        .words(text::locked_words());

        let second = Item::segments(
            "desktop-second",
            text::second_line(),
            setting!(desktop_lyrics.second_line),
            &second_lines(),
        )
        .hint(match now.second_line {
            SecondLine::Translation | SecondLine::Romanization => text::second_line_hint(),
            _ => "",
        })
        .words(text::second_line_words());
        let said = format!("{} px", now.size);
        let size = self
            .size
            .item("desktop-size", text::size(), said)
            .words(text::size_words());
        let colors = Item::row("desktop-color", text::sung_color(), move |window, cx| {
            let choices: Vec<_> = LyricColor::ALL
                .iter()
                .map(|&it| (it, ink::name(it).into(), lit(it, cx)))
                .collect();
            // Without the ring, white would be invisible on a light page and
            // dark ink on a dark one.
            let ring = cx.theme().ink(0.5);
            dots(
                "desktop-color",
                choices,
                setting!(desktop_lyrics.color),
                Some(ring),
                window,
                cx,
            )
        })
        .of(setting!(desktop_lyrics.color));
        let direction = Item::segments(
            "desktop-direction",
            text::direction(),
            setting!(desktop_lyrics.direction),
            &directions(),
        )
        .words(text::direction_words());
        let alignment = Item::segments(
            "desktop-alignment",
            text::alignment(),
            setting!(desktop_lyrics.alignment),
            &alignments(now.direction),
        )
        .words(text::alignment_words());
        let outline = Item::switch(
            "desktop-outline",
            text::outline(),
            setting!(desktop_lyrics.outline),
        )
        .hint(text::outline_hint())
        .words(text::outline_words());

        let full_screen = Item::switch(
            "desktop-full-screen",
            text::full_screen(),
            setting!(desktop_lyrics.hide_in_full_screen),
        )
        .words(text::full_screen_words());
        let paused = Item::switch(
            "desktop-paused",
            text::paused(),
            setting!(desktop_lyrics.hide_when_paused),
        );
        let place = Item::row("desktop-place", text::place(), |_, _| {
            button("desktop-place", text::place_back(), |_, cx| {
                parts::change(cx, |settings| {
                    settings.remembered.horizontal_lyrics = None;
                    settings.remembered.vertical_lyrics = None;
                });
                let back = Toast::new(text::place_done()).icon(IconName::Captions);
                toast(cx, back);
            })
        })
        .words(text::place_words());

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
