//! A line of lyrics that is lit word by word. The glyphs are live text: only the
//! word being sung is drawn through a layer, whose mask is the soft edge.

use std::{iter, ops::Range};

use gpui::{
    Bounds, Effect, Font, FontFeatureTag, FontFeatures, FontId, Glow, GlyphId, Hsla, LinearMask,
    Pixels, Point, ShapedLine, SharedString, Size, TextRun, Window, black, mask_stop, point, px,
    radians, size,
};

/// From the middle of an ideograph down to the baseline, in ems.
const MIDDLE_TO_BASELINE: f32 = 0.38;
const OPENING: &str = "「『（《〈【〔([“‘";
const CLOSING: &str =
    "」』）》〉】〕)]”’、。，．！？：；…ー々ぁぃぅぇぉっゃゅょァィゥェォッャュョ,.!?:;";

/// A word and when it is sung, in seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct TimedWord {
    pub text: Range<usize>,
    pub start: f32,
    pub end: f32,
}

#[derive(Clone)]
pub struct LyricStyle {
    pub font: Font,
    pub size: Pixels,
    /// Of the font size.
    pub line_height: f32,
    /// How long a row may be; `None` keeps the line in one.
    pub wrap: Option<Pixels>,
    /// Top to bottom, rows from right to left.
    pub vertical: bool,
}

/// How a line that is being sung looks.
#[derive(Clone, Copy)]
pub struct LyricFill {
    pub lit: Hsla,
    pub unlit: Hsla,
    /// Width of the soft edge.
    pub soft: Pixels,
    /// How much lower words are before they are sung, and the seconds they
    /// take to rise.
    pub sink: Pixels,
    pub rise: f32,
}

/// What keeps lyrics readable on any background: an outline with soft shadows.
#[derive(Clone, Copy)]
pub struct LyricHalo {
    /// None at all leaves the shadows alone.
    pub outline: Pixels,
    pub color: Hsla,
    pub shadows: [Glow; 2],
}

impl LyricHalo {
    /// As thick as text of this size needs it.
    pub fn for_size(em: Pixels) -> Self {
        let shadow = |blur: f32, down: f32, alpha: f32| Glow {
            color: black().opacity(alpha),
            blur: em * blur,
            offset: point(px(0.), em * down),
        };
        Self {
            outline: (em * 0.034).max(px(1.)),
            color: black().opacity(0.62),
            shadows: [shadow(0.07, 0.0, 0.6), shadow(0.21, 0.05, 0.55)],
        }
    }
}

struct Glyph {
    font: FontId,
    id: GlyphId,
    /// Of its origin, on the baseline, from the line's top left corner.
    at: Point<Pixels>,
    emoji: bool,
}

/// Glyphs of one word that stand the same way.
struct Piece {
    glyphs: Vec<Glyph>,
    /// Before turning, for a piece that is turned.
    bounds: Bounds<Pixels>,
    em: Pixels,
    /// How far into the word it begins.
    lead: Pixels,
    turned: bool,
}

struct Placed {
    pieces: Vec<Piece>,
    row: usize,
    length: Pixels,
    start: f32,
    end: f32,
}

pub struct LyricText {
    words: Vec<Placed>,
    /// How long each row is.
    rows: Vec<Pixels>,
    size: Size<Pixels>,
    vertical: bool,
}

/// Where a line goes: the corner of its room, and how the rows share out what
/// is left of that along them, from 0 at their beginning to 1 at their end.
#[derive(Clone, Copy)]
pub struct LyricPlace {
    pub origin: Point<Pixels>,
    pub room: Pixels,
    pub align: f32,
}

impl From<Point<Pixels>> for LyricPlace {
    fn from(origin: Point<Pixels>) -> Self {
        Self {
            origin,
            room: px(0.),
            align: 0.,
        }
    }
}

impl LyricText {
    /// Without `words`, the line can be wrapped but not lit word by word.
    pub fn new(text: &str, words: &[TimedWord], style: &LyricStyle, window: &Window) -> Self {
        let units;
        let words = if words.is_empty() {
            units = split(text);
            &units
        } else {
            words
        };
        let em = style.size;
        let row = em * style.line_height;
        let mut placed: Vec<Placed> = Vec::with_capacity(words.len());
        // Lengths with and without the space after the word.
        let mut lengths = Vec::with_capacity(words.len());
        if style.vertical {
            for word in words {
                let text = text[word.text.clone()].trim_end();
                let (pieces, length) = stand(text, style, window);
                let space = if word.text.len() > text.len() {
                    em * 0.25
                } else {
                    px(0.)
                };
                lengths.push((length, length + space));
                placed.push(Placed {
                    pieces,
                    row: 0,
                    length,
                    start: word.start,
                    end: word.end,
                });
            }
        } else {
            let line = shape(text, style.font.clone(), em, window);
            let baseline = (row + line.ascent - line.descent) / 2.0;
            for word in words {
                let bare = word.text.start + text[word.text.clone()].trim_end().len();
                let left = line.x_for_index(word.text.start);
                let length = line.x_for_index(bare) - left;
                lengths.push((length, line.x_for_index(word.text.end) - left));
                let glyphs = glyphs(&line, &(word.text.start..bare))
                    .map(|(font, glyph)| Glyph {
                        font,
                        id: glyph.id,
                        at: point(glyph.position.x - left, baseline + glyph.position.y),
                        emoji: glyph.is_emoji,
                    })
                    .collect();
                let bounds = Bounds::new(Point::default(), size(length, row));
                let piece = Piece {
                    glyphs,
                    bounds,
                    em,
                    lead: px(0.),
                    turned: false,
                };
                placed.push(Placed {
                    pieces: vec![piece],
                    row: 0,
                    length,
                    start: word.start,
                    end: word.end,
                });
            }
        }

        let rows = break_rows(text, words, &lengths, style.wrap);
        let count = rows.len();
        let mut row_lengths = Vec::with_capacity(count);
        for (index, range) in rows.into_iter().enumerate() {
            let across = row
                * (if style.vertical {
                    count - 1 - index
                } else {
                    index
                }) as f32;
            let mut along = px(0.);
            let mut length = px(0.);
            for word in range {
                let offset = if style.vertical {
                    point(across, along)
                } else {
                    point(along, across)
                };
                placed[word].row = index;
                for piece in &mut placed[word].pieces {
                    piece.bounds.origin += offset;
                    for glyph in &mut piece.glyphs {
                        glyph.at += offset;
                    }
                }
                length = along + lengths[word].0;
                along += lengths[word].1;
            }
            row_lengths.push(length);
        }
        let longest = row_lengths.iter().copied().fold(px(0.), Pixels::max);
        let across = row * count as f32;
        Self {
            words: placed,
            rows: row_lengths,
            size: if style.vertical {
                size(across, longest)
            } else {
                size(longest, across)
            },
            vertical: style.vertical,
        }
    }

    pub fn size(&self) -> Size<Pixels> {
        self.size
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// How long a row is.
    pub fn length(&self, row: usize) -> Pixels {
        self.rows.get(row).copied().unwrap_or_default()
    }

    /// How far into its room a row begins.
    pub fn inset(&self, row: usize, place: &LyricPlace) -> Pixels {
        (place.room - self.length(row)).max(px(0.)) * place.align
    }

    fn origin(&self, word: &Placed, place: &LyricPlace) -> Point<Pixels> {
        let inset = self.inset(word.row, place);
        place.origin
            + if self.vertical {
                point(px(0.), inset)
            } else {
                point(inset, px(0.))
            }
    }

    /// How far along the first row what is sung at `time` is.
    pub fn sung_length(&self, time: f32) -> Pixels {
        let mut sung = px(0.);
        for word in &self.words {
            if time < word.start {
                break;
            }
            let part = ((time - word.start) / (word.end - word.start).max(0.001)).min(1.);
            let Some(first) = word.pieces.first() else {
                continue;
            };
            let begin = if self.vertical {
                first.bounds.top()
            } else {
                first.bounds.left()
            };
            sung = begin + word.length * part;
        }
        sung
    }

    /// Whether anything about it changes at `time`, `rise` seconds being what
    /// words take to rise.
    pub fn is_moving(&self, time: f32, rise: f32) -> bool {
        let moves = |word: &Placed| time >= word.start && time < word.end.max(word.start + rise);
        self.words.iter().any(moves)
    }

    /// When the next word begins.
    pub fn next_start(&self, time: f32) -> Option<f32> {
        let starts = self.words.iter().map(|word| word.start);
        starts.filter(|start| *start > time).reduce(f32::min)
    }

    /// Paints the whole line in one colour.
    pub fn paint(&self, place: impl Into<LyricPlace>, color: Hsla, window: &mut Window) {
        let place = place.into();
        for word in &self.words {
            let origin = self.origin(word, &place);
            for piece in &word.pieces {
                self.turn(piece, origin, window, |window| {
                    piece.paint(origin, color, window);
                });
            }
        }
    }

    /// Paints the outline and its shadows, which go under the line.
    pub fn paint_halo(&self, place: impl Into<LyricPlace>, halo: &LyricHalo, window: &mut Window) {
        let place = place.into();
        let room = if self.vertical {
            size(self.size.width, self.size.height.max(place.room))
        } else {
            size(self.size.width.max(place.room), self.size.height)
        };
        let bounds = Bounds::new(place.origin, room);
        // Without an outline one copy, under the line, casts the shadows.
        let copies = if halo.outline > px(0.) { 8 } else { 1 };
        let [near, far] = halo.shadows.map(|shadow| Effect::new().glow(shadow));
        window.paint_effect(bounds, &far, |window| {
            window.paint_effect(bounds, &near, |window| {
                for word in &self.words {
                    let origin = self.origin(word, &place);
                    for piece in &word.pieces {
                        self.turn(piece, origin, window, |window| {
                            for step in 0..copies {
                                let (y, x) = (step as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
                                let offset = point(halo.outline * x, halo.outline * y);
                                piece.paint(origin + offset, halo.color, window);
                            }
                        });
                    }
                }
            });
        });
    }

    /// Paints the line as it is at `time`.
    pub fn paint_at(
        &self,
        place: impl Into<LyricPlace>,
        time: f32,
        fill: &LyricFill,
        window: &mut Window,
    ) {
        let place = place.into();
        let scale = window.scale_factor();
        for word in &self.words {
            let origin = self.origin(word, &place);
            let sung = ((time - word.start) / (word.end - word.start).max(0.001)).clamp(0.0, 1.0);
            let risen = ease_out(((time - word.start) / fill.rise.max(0.001)).clamp(0.0, 1.0));
            let sink = fill.sink * (1.0 - risen);
            for piece in &word.pieces {
                let paint = |origin: Point<Pixels>, window: &mut Window| {
                    self.turn(piece, origin, window, |window| {
                        self.paint_piece(piece, origin, word, sung, fill, window);
                    });
                };
                if risen > 0.0 && risen < 1.0 && fill.sink > px(0.) {
                    // Text snaps to whole pixels, which would show as steps.
                    let effect = Effect::new().translate(point(px(0.), sink));
                    let bounds = piece.bounds + origin;
                    window.paint_effect(bounds, &effect, |window| paint(origin, window));
                } else {
                    let sink = px((f32::from(sink) * scale).round() / scale);
                    paint(origin + point(px(0.), sink), window);
                }
            }
        }
    }

    fn paint_piece(
        &self,
        piece: &Piece,
        origin: Point<Pixels>,
        word: &Placed,
        sung: f32,
        fill: &LyricFill,
        window: &mut Window,
    ) {
        if sung <= 0.0 || sung >= 1.0 {
            let color = if sung <= 0.0 { fill.unlit } else { fill.lit };
            return piece.paint(origin, color, window);
        }
        piece.paint(origin, fill.unlit, window);
        // Glyphs reach out of their boxes, italics and flourishes above all.
        let room = piece.em * 0.3;
        let bounds = (piece.bounds + origin).dilate(room);
        let dark = (word.length + fill.soft) * sung - piece.lead + room;
        let ends = [dark - fill.soft, dark].map(|at| {
            if self.vertical && !piece.turned {
                point(px(0.), at)
            } else {
                point(at, px(0.))
            }
        });
        let mask = LinearMask::new(
            ends[0],
            ends[1],
            &[mask_stop(0.0, 1.0), mask_stop(1.0, 0.0)],
        );
        window.paint_effect(bounds, &Effect::new().mask(mask), |window| {
            piece.paint(origin, fill.lit, window);
        });
    }

    fn turn(
        &self,
        piece: &Piece,
        origin: Point<Pixels>,
        window: &mut Window,
        paint: impl FnOnce(&mut Window),
    ) {
        if piece.turned {
            let effect = Effect::new().rotate(radians(std::f32::consts::FRAC_PI_2));
            window.paint_effect(piece.bounds + origin, &effect, paint);
        } else {
            paint(window);
        }
    }
}

impl Piece {
    fn paint(&self, origin: Point<Pixels>, color: Hsla, window: &mut Window) {
        for glyph in &self.glyphs {
            let at = origin + glyph.at;
            let size = self.em;
            // A glyph that cannot be rasterized is left out, as in gpui's own lines.
            _ = if glyph.emoji {
                window.paint_emoji(at, glyph.font, glyph.id, size)
            } else {
                window.paint_glyph(at, glyph.font, glyph.id, size, color)
            };
        }
    }
}

/// Where a line without word timing can be broken: before every ideograph and
/// every word written with spaces.
fn split(text: &str) -> Vec<TimedWord> {
    let mut words: Vec<TimedWord> = Vec::new();
    let mut last = None;
    for (index, c) in text.char_indices() {
        let joined = last.is_some_and(|last: char| {
            c.is_whitespace() || (!is_upright(c) && !is_upright(last) && !last.is_whitespace())
        });
        match words.last_mut() {
            Some(word) if joined => word.text.end = index + c.len_utf8(),
            _ => words.push(TimedWord {
                text: index..index + c.len_utf8(),
                start: 0.0,
                end: 0.0,
            }),
        }
        last = Some(c);
    }
    words
}

/// Whether a character stands upright in vertical text, as ideographs and kana
/// do and Latin letters do not.
fn is_upright(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{2e80}'..='\u{a4cf}' | '\u{ac00}'..='\u{d7ff}'
        | '\u{f900}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff00}'..='\u{ffef}'
        | '\u{1f300}'..='\u{1faff}' | '\u{20000}'..='\u{3ffff}' | '\u{2026}' | '\u{2014}')
}

fn shape(text: &str, font: Font, em: Pixels, window: &Window) -> ShapedLine {
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), em, &[run], None)
}

fn glyphs<'a>(
    line: &'a ShapedLine,
    text: &'a Range<usize>,
) -> impl Iterator<Item = (FontId, &'a gpui::ShapedGlyph)> {
    line.runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
        .filter(|(_, glyph)| text.contains(&glyph.index))
}

/// Sets a word top to bottom: ideographs upright one below the other, with the
/// font's vertical punctuation, and Latin runs on their side.
fn stand(text: &str, style: &LyricStyle, window: &Window) -> (Vec<Piece>, Pixels) {
    let em = style.size;
    let row = em * style.line_height;
    let mut pieces = Vec::new();
    let mut along = px(0.);
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let upright = is_upright(first);
        let end = rest
            .find(|c| is_upright(c) != upright)
            .unwrap_or(rest.len());
        let (run, after) = rest.split_at(end);
        rest = after;
        let mut font = style.font.clone();
        if upright {
            font.features = FontFeatures::new([(FontFeatureTag::expect_valid(*b"vert"), 1)]);
        }
        let line = shape(run, font, em, window);
        let length = line.width();
        let whole = 0..run.len();
        let glyphs: Vec<_> = glyphs(&line, &whole).collect();
        let glyphs = glyphs.iter().enumerate().map(|(index, (font, glyph))| {
            let left = glyph.position.x;
            let at = if upright {
                let advance = glyphs
                    .get(index + 1)
                    .map_or(length, |(_, next)| next.position.x)
                    - left;
                let middle = along + left + advance / 2.0;
                point((row - advance) / 2.0, middle + em * MIDDLE_TO_BASELINE)
            } else {
                // Around the middle of where the turned run ends up.
                point(
                    (row - length) / 2.0 + left,
                    along + length / 2.0 + em * MIDDLE_TO_BASELINE,
                )
            };
            Glyph {
                font: *font,
                id: glyph.id,
                at,
                emoji: glyph.is_emoji,
            }
        });
        let glyphs = glyphs.collect();
        let bounds = if upright {
            Bounds::new(point(px(0.), along), size(row, length))
        } else {
            let middle = point(row / 2.0, along + length / 2.0);
            Bounds::centered_at(middle, size(length, row))
        };
        pieces.push(Piece {
            glyphs,
            bounds,
            em,
            lead: along,
            turned: !upright,
        });
        along += length;
    }
    (pieces, along)
}

/// Fills rows with words, keeping closing punctuation off their beginning and
/// opening punctuation off their end.
fn break_rows(
    text: &str,
    words: &[TimedWord],
    lengths: &[(Pixels, Pixels)],
    wrap: Option<Pixels>,
) -> Vec<Range<usize>> {
    let Some(wrap) = wrap else {
        return iter::once(0..words.len()).collect();
    };
    let mut rows = Vec::new();
    let mut first = 0;
    let mut used = px(0.);
    let mut index = 0;
    while index < words.len() {
        if index > first && used + lengths[index].0 > wrap {
            let sticks = |at: usize| {
                let before = text[words[at - 1].text.clone()].trim_end();
                text[words[at].text.clone()].starts_with(|c| CLOSING.contains(c))
                    || before.ends_with(|c| OPENING.contains(c))
            };
            let at = (first + 1..=index)
                .rev()
                .find(|&at| !sticks(at))
                .unwrap_or(index);
            rows.push(first..at);
            first = at;
            index = at;
            used = px(0.);
        }
        used += lengths[index].1;
        index += 1;
    }
    rows.push(first..words.len());
    rows
}

fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, wrap: f32) -> Vec<String> {
        let words = split(text);
        let lengths: Vec<_> = words
            .iter()
            .map(|word| {
                let count = |text: &str| px(text.chars().count() as f32);
                let text = &text[word.text.clone()];
                (count(text.trim_end()), count(text))
            })
            .collect();
        break_rows(text, &words, &lengths, Some(px(wrap)))
            .into_iter()
            .map(|row| text[words[row.start].text.start..words[row.end - 1].text.end].to_owned())
            .collect()
    }

    #[test]
    fn rows_break_between_words_and_ideographs() {
        assert_eq!(
            rows("最后的列车开往哪里", 4.0),
            ["最后的列", "车开往哪", "里"]
        );
        assert_eq!(
            rows("over the hills 我们", 9.0),
            ["over the ", "hills 我们"]
        );
        // The space at the end of a row does not count.
        assert_eq!(rows("over the hills", 8.0), ["over the ", "hills"]);
        // Too long for any row.
        assert_eq!(
            rows("a supercalifragilistic b", 5.0),
            ["a ", "supercalifragilistic ", "b"]
        );
    }

    #[test]
    fn punctuation_stays_with_its_word() {
        assert_eq!(rows("你好，世界", 2.0), ["你", "好，", "世界"]);
        assert_eq!(rows("他说「你好」", 3.0), ["他说", "「你", "好」"]);
    }
}
