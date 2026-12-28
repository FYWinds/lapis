//! What the capsule shows at one time: a line with its romanization and
//! translation, or an instrumental gap.

use std::ops::Range;

use gpui::{
    Bounds, Effect, FontWeight, LinearMask, Pixels, Point, Window, fill, mask_stop, point, px, size,
};
use lapis_model::LyricLine;
use lapis_store::settings::LyricFont;
use lapis_text::Script;
use lapis_ui::{LyricFill, LyricStyle, LyricText, Theme, motion::mix};

use crate::lyrics::{
    Gap, Sheet, family,
    sheet::{seconds, timed},
};

/// Space between the edges of the capsule and the text.
pub const PAD_X: f32 = 18.;
pub const PAD_Y: f32 = 9.;
/// How long a word takes to rise when it is sung, in seconds.
const RISE: f32 = 0.8;
/// Length of the fade at the ends of a line that is too long, in font sizes.
const FADE: f32 = 1.6;

/// Everything besides the lyrics that the content depends on.
#[derive(Clone, Copy, PartialEq)]
pub struct Look {
    pub romanization: bool,
    pub translation: bool,
    pub word_by_word: bool,
    pub font: LyricFont,
    /// The font size of the line, which follows the text size of the interface.
    pub em: Pixels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Romanization,
    Line,
    Translation,
}

impl Part {
    /// The font size, weight and line height.
    fn style(self, theme: &Theme) -> (Pixels, f32, f32) {
        match self {
            Self::Romanization => (theme.text_small, 400., 1.4),
            Self::Line => (em(theme), 700., 1.32),
            Self::Translation => (theme.text_body, 500., 1.42),
        }
    }

    fn height(self, theme: &Theme) -> f32 {
        let (size, _, line_height) = self.style(theme);
        size.as_f32() * line_height
    }
}

/// The font size of the current line.
pub fn em(theme: &Theme) -> Pixels {
    theme.text_emphasis * 1.1
}

/// The height of a capsule with these rows in addition to the line itself.
pub fn height(romanization: bool, translation: bool, theme: &Theme) -> f32 {
    let mut height = 2. * PAD_Y + Part::Line.height(theme);
    if romanization {
        height += Part::Romanization.height(theme);
    }
    if translation {
        height += Part::Translation.height(theme);
    }
    height
}

/// The texts of a line that are shown, from top to bottom.
fn parts<'a>(line: &'a LyricLine, look: &Look) -> impl Iterator<Item = (Part, &'a str)> {
    let romanization = line.romanization.as_deref().filter(|_| look.romanization);
    let translation = line.translation.as_deref().filter(|_| look.translation);
    [
        (Part::Romanization, romanization),
        (Part::Line, Some(&*line.text)),
        (Part::Translation, translation),
    ]
    .into_iter()
    .filter_map(|(part, text)| Some((part, text?)))
}

struct Row {
    part: Part,
    text: LyricText,
    em: f32,
    /// Offset from the top of the capsule.
    top: f32,
}

enum Kind {
    Line {
        has_words: bool,
        /// When it is sung, in seconds. The last line has no end if the lyrics
        /// are only timed by line.
        start: f32,
        end: Option<f32>,
    },
    Gap(Gap),
}

/// Where the content is drawn. `origin` is the top left corner of the capsule's
/// area at its full width, without the padding.
#[derive(Clone, Copy)]
pub struct Place {
    pub origin: Point<Pixels>,
    pub room: f32,
    pub align: f32,
}

pub struct Content {
    kind: Kind,
    /// The length of the song in seconds, or zero if it is unknown.
    length: f32,
    rows: Vec<Row>,
    /// Without the padding, and not limited to the available space.
    width: f32,
    pub height: f32,
}

impl Content {
    pub fn line(
        sheet: &Sheet,
        number: usize,
        length: f32,
        look: &Look,
        theme: &Theme,
        window: &Window,
    ) -> Self {
        let line = &sheet.lines[number];
        let next = sheet.lines.get(number + 1);
        let end = line.end.or(next.map(|next| next.start));
        let words = if look.word_by_word {
            timed(&line.words)
        } else {
            Vec::new()
        };
        let mut top = PAD_Y;
        let rows: Vec<_> = parts(line, look)
            .map(|(part, text)| {
                let (size, weight, line_height) = part.style(theme);
                let mut font = match part {
                    Part::Line => theme.lyric_font(sheet.script_of(text)),
                    // Translations are in another language than the lyrics.
                    _ => theme.font_for(Script::Usual),
                };
                if let Some(family) = family(look.font) {
                    font.family = family.into();
                }
                font.weight = FontWeight(weight);
                let style = LyricStyle {
                    font,
                    size,
                    line_height,
                    wrap: None,
                    vertical: false,
                };
                let words = if part == Part::Line { &*words } else { &[] };
                let row = Row {
                    part,
                    text: LyricText::new(text, words, &style, window),
                    em: size.as_f32(),
                    top,
                };
                top += part.height(theme);
                row
            })
            .collect();
        let widths = rows.iter().map(|row| row.text.size().width.as_f32());
        Self {
            kind: Kind::Line {
                has_words: !words.is_empty(),
                start: seconds(line.start),
                end: end.map(seconds),
            },
            length,
            width: widths.fold(0., f32::max),
            rows,
            height: top + PAD_Y,
        }
    }

    pub fn gap(gap: Gap, look: &Look, theme: &Theme, window: &Window) -> Self {
        let mut font = theme.font();
        if let Some(family) = family(look.font) {
            font.family = family.into();
        }
        font.weight = FontWeight(500.);
        let style = LyricStyle {
            font,
            size: theme.text_body,
            line_height: Part::Line.height(theme) / theme.text_body.as_f32(),
            wrap: None,
            vertical: false,
        };
        let name = LyricText::new(gap.name(), &[], &style, window);
        let em = look.em.as_f32();
        Self {
            kind: Kind::Gap(gap),
            length: 0.,
            width: Dots::new(em).room() + name.size().width.as_f32(),
            rows: vec![Row {
                part: Part::Line,
                text: name,
                em,
                top: PAD_Y,
            }],
            height: height(false, false, theme),
        }
    }

    /// Updates the times of a gap. The end of the last one depends on the length
    /// of the song, which can become known later.
    pub fn set_gap(&mut self, now: Gap) {
        if let Kind::Gap(gap) = &mut self.kind {
            *gap = now;
        }
    }

    /// Updates the length of the song, which can become known later.
    pub fn set_length(&mut self, length: f32) {
        self.length = length;
    }

    /// The width it takes up if there is this much space.
    pub fn width(&self, room: f32) -> f32 {
        self.width.min(room)
    }

    /// How much of the line has been sung, from 0 to 1.
    fn sung(&self, at: f32) -> f32 {
        let Kind::Line {
            has_words,
            start,
            end,
        } = self.kind
        else {
            return 0.;
        };
        let line = self.rows.iter().find(|row| row.part == Part::Line);
        match line {
            Some(line) if has_words => {
                line.text.sung_length(at) / line.text.size().width.max(px(1.))
            }
            _ => passed(start..end.unwrap_or(self.length), at),
        }
    }

    /// The time in which a line without timed words slides. `None` if there is
    /// enough space for it.
    fn slide(&self, room: f32) -> Option<Range<f32>> {
        match self.kind {
            Kind::Line {
                has_words: false,
                start,
                end,
            } => slide(start..end.unwrap_or(self.length), self.width, room),
            _ => None,
        }
    }

    /// Returns whether the content changes with every frame during playback.
    pub fn is_moving(&self, at: f32, room: f32) -> bool {
        match self.kind {
            Kind::Line {
                has_words: true, ..
            } => {
                let is_sung = |row: &Row| row.part == Part::Line && row.text.is_moving(at, RISE);
                self.rows.iter().any(is_sung)
            }
            _ => self.slide(room).is_some_and(|slide| slide.contains(&at)),
        }
    }

    /// Returns when the content starts to move again: with the next word, or
    /// when a line that is too long starts to slide.
    pub fn next_change(&self, at: f32, room: f32) -> Option<f32> {
        if let Kind::Line {
            has_words: true, ..
        } = self.kind
        {
            let line = self.rows.iter().find(|row| row.part == Part::Line)?;
            return line.text.next_start(at);
        }
        let start = self.slide(room)?.start;
        (start > at).then_some(start)
    }

    /// `begun` is 0 before the first line and 1 from then on.
    pub fn paint(&self, place: Place, at: f32, begun: f32, theme: &Theme, window: &mut Window) {
        if let Kind::Gap(gap) = &self.kind {
            self.paint_gap(gap, place, at, theme, window);
            return;
        }
        let sung = self.sung(at);
        for row in &self.rows {
            let whole = row.text.size();
            let over = (whole.width.as_f32() - place.room).max(0.);
            let inset = (place.room - whole.width.as_f32()).max(0.) * place.align;
            let origin = point(
                window.pixel_snap(place.origin.x + px(inset)),
                place.origin.y + px(row.top),
            );
            if over <= 0. {
                self.paint_row(row, origin, at, begun, theme, window);
                continue;
            }
            let slid = slid(sung, whole.width.as_f32(), place.room);
            let seen = Bounds::new(origin, size(px(place.room), whole.height));
            let effect = Effect::new().mask(soft_ends(place.room, slid, over, row.em * FADE));
            window.paint_effect(seen, &effect, |window| {
                self.paint_row(
                    row,
                    origin - point(px(slid), px(0.)),
                    at,
                    begun,
                    theme,
                    window,
                );
            });
        }
    }

    fn paint_row(
        &self,
        row: &Row,
        origin: Point<Pixels>,
        at: f32,
        begun: f32,
        theme: &Theme,
        window: &mut Window,
    ) {
        match (row.part, &self.kind) {
            (
                Part::Line,
                Kind::Line {
                    has_words: true, ..
                },
            ) => {
                let em = px(row.em);
                let filled = LyricFill {
                    lit: theme.text,
                    unlit: theme.ink(0.42),
                    soft: em * 0.5,
                    sink: em * 0.045,
                    rise: RISE,
                };
                row.text.paint_at(origin, at, &filled, window);
            }
            (Part::Line, _) => {
                let ink = theme.text.opacity(mix(0.6, 1., begun));
                row.text.paint(origin, ink, window);
            }
            _ => row.text.paint(origin, theme.text_on_glass, window),
        }
    }

    fn paint_gap(&self, gap: &Gap, place: Place, at: f32, theme: &Theme, window: &mut Window) {
        let Some(row) = self.rows.first() else {
            return;
        };
        let dots = Dots::new(row.em);
        let inset = (place.room - self.width).max(0.) * place.align;
        let origin = point(
            window.pixel_snap(place.origin.x + px(inset)),
            place.origin.y + px(row.top),
        );
        let row_height = row.text.size().height;
        let area = Bounds::new(origin, size(px(dots.length()), row_height));
        // Based on the position, so that the dots stand still during a pause.
        let breath = Effect::new().scale(1. + 0.09 * (at * 2.4).sin());
        let done = gap.done(at);
        window.paint_effect(area, &breath, |window| {
            for number in 0..3 {
                let number = number as f32;
                let left = px(number * (dots.side + dots.apart));
                let dot = Bounds::new(
                    origin + point(left, (row_height - px(dots.side)) / 2.),
                    size(px(dots.side), px(dots.side)),
                );
                let round = px(dots.side / 2.);
                window.paint_quad(fill(dot, theme.ink(0.22)).corner_radii(round));
                let lit = (done * 3. - number).clamp(0., 1.);
                if lit > 0. {
                    window.paint_quad(fill(dot, theme.text.opacity(lit)).corner_radii(round));
                }
            }
        });
        let origin = origin + point(px(dots.room()), px(0.));
        row.text.paint(origin, theme.text_on_glass, window);
    }
}

/// How much of a time has passed, from 0 to 1. It has not begun if its end is
/// unknown, which is then before its start.
fn passed(time: Range<f32>, at: f32) -> f32 {
    if time.is_empty() {
        return 0.;
    }
    ((at - time.start) / (time.end - time.start)).clamp(0., 1.)
}

/// How far a text that is longer than the room is moved to the left. Keeps the
/// sung position in the middle, until an end is reached.
fn slid(sung: f32, whole: f32, room: f32) -> f32 {
    (sung * whole - room / 2.).clamp(0., (whole - room).max(0.))
}

/// The part of `time` in which [`slid`] changes, for a text that is sung evenly.
fn slide(time: Range<f32>, whole: f32, room: f32) -> Option<Range<f32>> {
    if whole <= room || time.is_empty() {
        return None;
    }
    let wait = (time.end - time.start) * room / 2. / whole;
    Some(time.start + wait..time.end - wait)
}

/// Fades out the ends beyond which there is more text. `slid` is the length
/// hidden at the start, and `over` the length hidden at both ends together.
fn soft_ends(room: f32, slid: f32, over: f32, fade: f32) -> LinearMask {
    let end = |beyond: f32| 1. - (beyond / fade).min(1.);
    let left = over - slid;
    LinearMask::new(
        Point::default(),
        point(px(room), px(0.)),
        &[
            mask_stop(0., end(slid)),
            mask_stop(fade / room, 1.),
            mask_stop(1. - fade / room, 1.),
            mask_stop(1., end(left)),
        ],
    )
}

/// The dimensions of the three dots of a gap, as in [`crate::lyrics::LyricsView`].
struct Dots {
    side: f32,
    apart: f32,
    /// Space between the dots and the name of the gap.
    beside: f32,
}

impl Dots {
    fn new(em: f32) -> Self {
        Self {
            side: (em * 0.28).max(6.),
            apart: (em * 0.24).max(5.),
            beside: (em * 0.36).max(10.),
        }
    }

    fn length(&self) -> f32 {
        3. * self.side + 2. * self.apart
    }

    fn room(&self) -> f32 {
        self.length() + self.beside
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use super::*;

    #[test]
    fn a_long_line_moves_only_while_it_slides() {
        let (whole, room) = (900., 600.);
        let at = |time: f32| slid(passed(10.0..19., time), whole, room);
        let slide = slide(10.0..19., whole, room).unwrap();
        assert_eq!((slide.start, slide.end), (13., 16.));
        assert_eq!((at(10.), at(slide.start)), (0., 0.));
        assert!((at(14.5) - 150.).abs() < 0.01);
        assert_eq!((at(slide.end), at(19.)), (300., 300.));
        // The last line of a song whose length is not known.
        assert_eq!(slid(passed(10.0..0., 12.), whole, room), 0.);
        assert_eq!(super::slide(10.0..0., whole, room), None);
        assert_eq!(super::slide(10.0..19., 500., room), None);
    }

    #[test]
    fn only_the_wanted_texts_of_a_line_that_exist_are_shown() {
        let line = |romanization: Option<&str>, translation: Option<&str>| LyricLine {
            start: Duration::ZERO,
            end: None,
            text: "line".into(),
            words: Arc::default(),
            translation: translation.map(Into::into),
            romanization: romanization.map(Into::into),
        };
        let shown = |line: &LyricLine, romanization, translation| {
            let look = Look {
                romanization,
                translation,
                word_by_word: true,
                font: LyricFont::Interface,
                em: px(16.),
            };
            let parts: Vec<_> = parts(line, &look)
                .map(|(_, text)| text.to_owned())
                .collect();
            parts.join(", ")
        };
        let whole = line(Some("above"), Some("below"));
        assert_eq!(shown(&whole, true, true), "above, line, below");
        assert_eq!(shown(&whole, false, true), "line, below");
        assert_eq!(shown(&whole, false, false), "line");
        assert_eq!(shown(&line(None, Some("below")), true, true), "line, below");
        assert_eq!(shown(&line(None, None), true, true), "line");
    }
}
