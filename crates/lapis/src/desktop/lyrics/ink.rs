//! The colors of the desktop lyrics. They follow the user's setting instead of
//! the theme, because the desktop behind them does not follow the theme either.

use gpui::{Glow, Hsla, Pixels, black, point, px, rgb, white};
use lapis_store::settings::LyricColor;
use lapis_ui::{Appearance, LyricHalo, Palette, Rgb, Tone};

use crate::text::desktop_lyrics as text;

pub fn name(color: LyricColor) -> &'static str {
    match color {
        LyricColor::White => text::color_white(),
        LyricColor::Cover => text::color_cover(),
        LyricColor::Red => text::color_red(),
        LyricColor::Amber => text::color_amber(),
        LyricColor::Green => text::color_green(),
        LyricColor::Blue => text::color_blue(),
        LyricColor::Violet => text::color_violet(),
        LyricColor::Ink => text::color_ink(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ink {
    /// The part of the current line that has been sung.
    pub lit: Hsla,
    /// The rest of the current line.
    pub unlit: Hsla,
    /// A line that is not being sung.
    pub plain: Hsla,
    /// Outline and shadow color that keeps the text readable on any
    /// background: dark for light text, light for dark text.
    edge: Hsla,
    pub is_dark: bool,
}

impl Ink {
    /// `cover` is the palette of the current cover, once it is known.
    pub fn new(color: LyricColor, cover: Option<&Palette>) -> Self {
        let lit: Hsla = match color {
            LyricColor::White => white(),
            LyricColor::Cover => cover.map_or(white(), |cover| {
                Tone::Header.apply(cover.vibrant, Appearance::Light).into()
            }),
            LyricColor::Red => rgb(0xff99a3).into(),
            LyricColor::Amber => rgb(0xfbcd68).into(),
            LyricColor::Green => rgb(0x80efb7).into(),
            LyricColor::Blue => rgb(0x87d5ff).into(),
            LyricColor::Violet => rgb(0xceb6fc).into(),
            LyricColor::Ink => rgb(0x17171b).into(),
        };
        let is_dark = color == LyricColor::Ink;
        let edge = if is_dark { white() } else { black() };
        let towards_edge = |amount: f32| Hsla::from(Rgb::from(lit).blend(Rgb::from(edge), amount));
        Self {
            lit,
            unlit: towards_edge(if is_dark { 0.44 } else { 0.34 }),
            plain: towards_edge(0.12),
            edge,
            is_dark,
        }
    }

    /// The color of sung text while playback is paused. `rest` is the progress
    /// of the fade, from 0 to 1.
    pub fn resting(&self, rest: f32) -> Hsla {
        let faded = Rgb::from(self.lit).blend(Rgb::from(self.unlit), 0.38 * rest);
        faded.into()
    }

    /// Outline and shadows that keep text of this size readable. They are
    /// weaker for the second line.
    pub fn halo(&self, em: Pixels, is_second: bool, outline: bool) -> LyricHalo {
        let shadow = |blur: f32, down: f32, strength: f32| Glow {
            color: self.edge.opacity(strength),
            blur: em * blur,
            offset: point(px(0.), em * down),
        };
        let strength = match (self.is_dark, is_second) {
            (false, false) => 0.62,
            (false, true) => 0.46,
            (true, false) => 0.92,
            (true, true) => 0.9,
        };
        LyricHalo {
            outline: match (outline, is_second) {
                (false, _) => px(0.),
                (true, true) => px(1.),
                (true, false) => outline_of(em),
            },
            color: self.edge.opacity(strength),
            shadows: [shadow(0.07, 0., 0.6), shadow(0.21, 0.05, 0.55)],
        }
    }

    /// The color of unsung text while the upcoming line turns into the current
    /// one. `part` is the progress, from 0 to 1.
    pub fn towards_unlit(&self, part: f32) -> Hsla {
        let mixed = Rgb::from(self.plain).blend(Rgb::from(self.unlit), part);
        mixed.into()
    }

    pub fn edge(&self, strength: f32) -> Hsla {
        self.edge.opacity(strength)
    }
}

pub fn outline_of(em: Pixels) -> Pixels {
    (em * 0.034).max(px(1.))
}

/// The background of the lyrics and the control strip. The glass effect is not
/// available in a separate window, so it is nearly opaque.
#[derive(Clone, Copy)]
pub struct Ground {
    ink: Hsla,
    pub color: Hsla,
    pub text: Hsla,
}

impl Ground {
    pub fn under(ink: &Ink) -> Self {
        if ink.is_dark {
            Self {
                ink: black(),
                color: Hsla::from(rgb(0xf4f4f7)).opacity(0.86),
                text: rgb(0x18181c).into(),
            }
        } else {
            Self {
                ink: white(),
                color: Hsla::from(rgb(0x232328)).opacity(0.82),
                text: rgb(0xf3f3f6).into(),
            }
        }
    }

    pub fn ink(&self, strength: f32) -> Hsla {
        self.ink.opacity(strength)
    }

    pub fn hover(&self) -> Hsla {
        self.ink(if self.ink.l > 0.5 { 0.1 } else { 0.06 })
    }

    pub fn pressed(&self) -> Hsla {
        self.ink(if self.ink.l > 0.5 { 0.16 } else { 0.11 })
    }
}
