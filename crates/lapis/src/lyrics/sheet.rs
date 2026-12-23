//! What is sung when.

use std::{sync::Arc, time::Duration};

use lapis_model::{LyricCredit, LyricLine, LyricWord, Lyrics};
use lapis_text::Script;
use lapis_ui::TimedWord;

use crate::text::lyrics as text;

/// This long without singing, in seconds, is worth telling about.
const LONG: f32 = 5.;

#[derive(Debug, Clone, PartialEq)]
pub enum Words {
    /// Nobody has written them down.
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
    /// Without, nothing can follow the music.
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

/// A stretch without singing, before the line of this number.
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

    /// How much of it has passed.
    pub fn done(&self, at: f32) -> f32 {
        ((at - self.start) / (self.end - self.start)).clamp(0., 1.)
    }

    /// How large its sign is: it grows when the gap begins and is gone when it
    /// ends.
    pub fn presence(&self, at: f32) -> f32 {
        const TURN: f32 = 0.5;
        let near = (at - self.start).min(self.end - at) / TURN;
        1. - (1. - near.clamp(0., 1.)).powi(3)
    }
}

/// What happens at a time of the song.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Moment {
    /// The first line is about to begin.
    Before,
    Line(usize),
    Gap(Gap),
}

/// With the places the words have in the line.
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

    /// Of all that is sung; not of the translation. `None` where nothing tells
    /// it.
    pub fn script(&self) -> Option<Script> {
        self.script
    }

    /// Of a single line, or of the names of who made it.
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

    /// The last line that has begun.
    fn begun(&self, at: f32) -> Option<usize> {
        let after = self.lines.partition_point(|line| seconds(line.start) <= at);
        after.checked_sub(1)
    }

    /// The stretch after the line of this number, or before the first one, if
    /// it is a long one.
    fn gap_after(&self, line: Option<usize>, length: f32) -> Option<Gap> {
        let before = line.map_or(0, |line| line + 1);
        let next = self.lines.get(before).map(|line| seconds(line.start));
        let end = next.unwrap_or(length);
        let start = match line {
            None => 0.,
            // Without an end a line lasts until the next one.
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

    /// `length` is that of the song, zero if nobody knows it.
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

    /// When the moment changes next.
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

    fn sheet(lines: &[(f32, Option<f32>)]) -> Sheet {
        let line = |&(start, end): &(f32, Option<f32>)| LyricLine {
            start: Duration::from_secs_f32(start),
            end: end.map(Duration::from_secs_f32),
            text: "la".into(),
            words: Arc::new([]),
            translation: None,
            romanization: None,
        };
        Sheet::new(Arc::new([]), true, lines.iter().map(line).collect())
    }

    #[test]
    fn long_silences_are_told_from_short_ones() {
        let sheet = sheet(&[(8., Some(10.)), (11., Some(14.)), (20., Some(22.))]);
        let kinds: Vec<_> = (sheet.gaps(40.).into_iter())
            .map(|gap| (gap.before, gap.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                (0, GapKind::Intro),
                (2, GapKind::Interlude),
                (3, GapKind::Outro)
            ]
        );
        assert!(matches!(sheet.moment(3., 40.), Moment::Gap(gap) if gap.before == 0));
        assert_eq!(sheet.moment(8., 40.), Moment::Line(0));
        // Too short to be a gap: the line before is still the one.
        assert_eq!(sheet.moment(10.5, 40.), Moment::Line(0));
        assert!(matches!(sheet.moment(15., 40.), Moment::Gap(gap) if gap.before == 2));
        // Nothing is known about what comes after the last line.
        assert_eq!(sheet.moment(30., 0.), Moment::Line(2));
    }

    #[test]
    fn lines_without_an_end_leave_no_gap() {
        let sheet = sheet(&[(2., None), (30., None)]);
        assert_eq!(sheet.moment(1., 90.), Moment::Before);
        assert_eq!(sheet.moment(29., 90.), Moment::Line(0));
        assert_eq!(sheet.gaps(90.), []);
        assert_eq!(sheet.next_change(5., 90.), Some(30.));
        assert_eq!(sheet.next_change(31., 90.), None);
    }

    #[test]
    fn a_gap_grows_and_shrinks_at_its_ends() {
        let gap = Gap {
            before: 0,
            kind: GapKind::Intro,
            start: 0.,
            end: 10.,
        };
        assert_eq!(gap.presence(0.), 0.);
        assert_eq!(gap.presence(5.), 1.);
        assert_eq!(gap.presence(10.), 0.);
        assert_eq!(gap.done(5.), 0.5);
    }
}
