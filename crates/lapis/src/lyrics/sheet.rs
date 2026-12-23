//! Lyrics and their timing.

use std::{sync::Arc, time::Duration};

use lapis_model::{LyricCredit, LyricLine, LyricWord, Lyrics};
use lapis_text::Script;
use lapis_ui::TimedWord;

use crate::text::lyrics as text;

/// The shortest break in the vocals that is shown as a gap, in seconds.
const LONG: f32 = 5.;

#[derive(Debug, Clone, PartialEq)]
pub enum Words {
    /// There are no lyrics for the track.
    Missing,
    Instrumental,
    Written(Arc<Sheet>),
}

impl From<Lyrics> for Words {
    fn from(lyrics: Lyrics) -> Self {
        match lyrics {
            Lyrics::Missing => Self::Missing,
            Lyrics::Instrumental => Self::Instrumental,
            Lyrics::Written(sheet) if sheet.lines.is_empty() => Self::Missing,
            Lyrics::Written(sheet) => Self::Written(Arc::new(Sheet::new(
                sheet.credits,
                sheet.timed,
                sheet.lines,
            ))),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Sheet {
    pub credits: Arc<[LyricCredit]>,
    /// Whether the lines have timestamps, which are needed to follow playback.
    pub timed: bool,
    /// Never empty.
    pub lines: Arc<[LyricLine]>,
    script: Option<Script>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GapKind {
    Intro,
    Interlude,
    Outro,
}

/// A break in the vocals before the line with the index `before`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    pub before: usize,
    pub kind: GapKind,
    pub start: f32,
    pub end: f32,
}

impl Gap {
    pub fn name(&self) -> &'static str {
        match self.kind {
            GapKind::Intro => text::intro(),
            GapKind::Interlude => text::interlude(),
            GapKind::Outro => text::outro(),
        }
    }

    /// Returns how much of the gap has passed, from 0 to 1.
    pub fn done(&self, at: f32) -> f32 {
        ((at - self.start) / (self.end - self.start)).clamp(0., 1.)
    }

    /// Returns the scale of the gap indicator, which grows when the gap begins
    /// and shrinks to nothing when it ends.
    pub fn presence(&self, at: f32) -> f32 {
        const TURN: f32 = 0.5;
        let near = (at - self.start).min(self.end - at) / TURN;
        1. - (1. - near.clamp(0., 1.)).powi(3)
    }
}

/// The part of the lyrics at a playback position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moment {
    /// The first line has not started yet.
    Before,
    Line(usize),
    Gap(Gap),
}

/// Adds the byte range of each word within the line.
pub fn timed(words: &[LyricWord]) -> Vec<TimedWord> {
    let mut at = 0;
    let words = words.iter().map(|word| {
        let text = at..at + word.text.len();
        at = text.end;
        TimedWord {
            text,
            start: seconds(word.start),
            end: seconds(word.end),
        }
    });
    words.collect()
}

pub fn seconds(time: Duration) -> f32 {
    time.as_secs_f32()
}

impl Sheet {
    pub fn new(credits: Arc<[LyricCredit]>, timed: bool, lines: Arc<[LyricLine]>) -> Self {
        Self {
            script: Script::of_lines(lines.iter().map(|line| &*line.text)),
            credits,
            timed,
            lines,
        }
    }

    /// Returns the script of the original lyrics, without the translation.
    /// `None` if it cannot be determined.
    pub fn script(&self) -> Option<Script> {
        self.script
    }

    /// Returns the script of a single line, or of the names in the credits.
    pub fn script_of(&self, line: &str) -> Script {
        match self.script {
            Some(Script::Japanese) => Script::Japanese.of_beside([line]),
            _ => Script::Usual,
        }
    }

    pub fn has_translation(&self) -> bool {
        self.lines.iter().any(|line| line.translation.is_some())
    }

    pub fn has_romanization(&self) -> bool {
        self.lines.iter().any(|line| line.romanization.is_some())
    }

    /// Returns the index of the last line that has started.
    fn begun(&self, at: f32) -> Option<usize> {
        let after = self.lines.partition_point(|line| seconds(line.start) <= at);
        after.checked_sub(1)
    }

    /// Returns the gap after a line, or before the first line for `None`, if it
    /// lasts at least [`LONG`].
    fn gap_after(&self, line: Option<usize>, length: f32) -> Option<Gap> {
        let before = line.map_or(0, |line| line + 1);
        let next = self.lines.get(before).map(|line| seconds(line.start));
        let end = next.unwrap_or(length);
        let start = match line {
            None => 0.,
            // A line without an end lasts until the next one.
            Some(line) => seconds(self.lines[line].end?),
        };
        (end - start >= LONG).then_some(Gap {
            before,
            kind: match (line, next) {
                (None, _) => GapKind::Intro,
                (_, None) => GapKind::Outro,
                _ => GapKind::Interlude,
            },
            start,
            end,
        })
    }

    /// `length` is the duration of the song, or zero if it is unknown.
    pub fn gaps(&self, length: f32) -> Vec<Gap> {
        std::iter::once(None)
            .chain((0..self.lines.len()).map(Some))
            .filter_map(|line| self.gap_after(line, length))
            .collect()
    }

    pub fn moment(&self, at: f32, length: f32) -> Moment {
        let line = self.begun(at);
        match (self.gap_after(line, length), line) {
            (Some(gap), _) if at >= gap.start && at < gap.end => Moment::Gap(gap),
            (_, Some(line)) => Moment::Line(line),
            (_, None) => Moment::Before,
        }
    }

    /// Returns the time of the next change of [`Self::moment`].
    pub fn next_change(&self, at: f32, length: f32) -> Option<f32> {
        let line = self.begun(at);
        let next = self.lines.get(line.map_or(0, |line| line + 1));
        let gap = self.gap_after(line, length);
        [
            next.map(|line| seconds(line.start)),
            gap.map(|gap| gap.start),
            gap.map(|gap| gap.end),
        ]
        .into_iter()
        .flatten()
        .filter(|&change| change > at)
        .reduce(f32::min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_without_an_end_last_until_the_next_one() {
        let line = |start: f32, end: Option<f32>| LyricLine {
            start: Duration::from_secs_f32(start),
            end: end.map(Duration::from_secs_f32),
            text: "la".into(),
            words: Arc::new([]),
            translation: None,
            romanization: None,
        };
        let lines = [line(2., None), line(30., Some(32.)), line(60., None)];
        let sheet = Sheet::new(Arc::new([]), true, lines.into());
        assert_eq!(sheet.moment(1., 90.), Moment::Before);
        assert_eq!(sheet.moment(29., 90.), Moment::Line(0));
        assert!(matches!(sheet.moment(40., 90.), Moment::Gap(gap) if gap.before == 2));
        assert_eq!(sheet.moment(89., 90.), Moment::Line(2));
        assert_eq!(sheet.next_change(5., 90.), Some(30.));
        assert_eq!(sheet.next_change(61., 90.), None);
    }
}
