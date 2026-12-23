//! What the two lines on the desktop say at a moment.

use std::sync::Arc;

use gpui::{App, SharedString};
use lapis_model::{ErrorKind, LyricLine, Phase, PlayState, Track};
use lapis_store::settings::SecondLine;
use lapis_ui::{TimedWord, Wording};

use crate::lyrics::{GapKind, Lack, Moment, Sheet, timed};
use crate::playing::now::{self, Now};
use crate::services::services;
use crate::text::{common, desktop, desktop_lyrics as text};

/// How a line is lit.
#[derive(Debug, Clone, PartialEq)]
pub enum Light {
    /// Not at all.
    Plain,
    Dim,
    Full,
    /// Word by word.
    Words(Arc<[TimedWord]>),
}

/// One of the two lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub text: Wording,
    pub light: Light,
    /// Three dots tell how much of a gap has passed: after the text, or alone.
    pub has_dots: bool,
    /// When it is sung, in seconds. What is too long slides along with that.
    pub span: Option<(f32, f32)>,
}

impl Row {
    fn new(text: impl Into<Wording>, light: Light) -> Self {
        Self {
            text: text.into(),
            light,
            has_dots: false,
            span: None,
        }
    }

    fn dots() -> Self {
        Self {
            has_dots: true,
            ..Self::new("", Light::Plain)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    pub first: Row,
    pub second: Option<Row>,
    /// The sentence that the first line sings.
    pub sings: Option<usize>,
    /// The sentence that the second line announces.
    pub announces: Option<usize>,
}

impl Scene {
    fn still(first: Row, second: Option<Row>) -> Self {
        Self {
            first,
            second,
            sings: None,
            announces: None,
        }
    }

    /// Whether the second line of the one before becomes the first of this.
    pub fn follows(&self, before: &Self) -> bool {
        self.sings.is_some() && self.sings == before.announces
    }

    pub fn now(wanted: SecondLine, moment: Option<Moment>, cx: &App) -> Self {
        let has_second = wanted != SecondLine::None;
        let playback = services(cx).playback.read(cx);
        let snapshot = playback.snapshot();
        let Some(track) = playback.track() else {
            return Self::still(Row::new(desktop::nothing_playing(), Light::Dim), None);
        };
        let Some(now) = Now::get(cx) else {
            return Self::still(Row::new(common::loading(), Light::Dim), None);
        };
        // A title, with what there is to say about it below or behind it.
        let titled = |below: Wording, behind: Option<Wording>| {
            if has_second {
                let first = Row::new(now.title.clone(), Light::Full);
                let second = (!below.is_empty()).then(|| Row::new(below, Light::Plain));
                Self::still(first, second)
            } else {
                let text = match behind.filter(|behind| !behind.is_empty()) {
                    Some(behind) => joined(&now.title, &behind),
                    None => now.title.clone(),
                };
                Self::still(Row::new(text, Light::Full), None)
            }
        };
        match &snapshot.state {
            PlayState::Failed(error) => {
                let why: SharedString = match (error.kind, &error.notice) {
                    (ErrorKind::Offline, None) => text::offline().into(),
                    _ => now::trouble(cx).map_or_else(Default::default, |it| it.text),
                };
                return if has_second {
                    titled(why.into(), None)
                } else {
                    Self::still(Row::new(why, Light::Full), None)
                };
            }
            // While more of the file comes, the words stay.
            PlayState::Loading if playback.position(cx).at.is_zero() => {
                return titled(common::loading().into(), None);
            }
            _ => {}
        }
        if matches!(track, Track::Episode(_)) {
            let podcast = now.by_text();
            return titled(podcast.clone(), Some(podcast));
        }
        let lyrics = services(cx).lyrics.read(cx);
        let (Some(sheet), Some(moment)) = (lyrics.sheet(), moment) else {
            let by = now.by_text();
            let is_failure = matches!(lyrics.load().phase(), Phase::Failed(_));
            let why = match lyrics.lack() {
                Some(Lack::Missing) => common::no_lyrics(),
                Some(Lack::Instrumental) => common::instrumental(),
                None if is_failure => common::lyrics_not_loaded(),
                None if lyrics.sheet().is_some() => text::untimed(),
                None => common::lyrics_loading(),
            };
            let below = if by.is_empty() {
                why.into()
            } else {
                joined(&by, &why.into())
            };
            return titled(below, Some(if is_failure { why.into() } else { by }));
        };
        match moment {
            Moment::Gap(gap) => match gap.kind {
                GapKind::Intro => {
                    let by = now.by_text();
                    let text = if by.is_empty() {
                        now.title.clone()
                    } else {
                        joined(&now.title, &by)
                    };
                    let first = Row {
                        has_dots: !has_second,
                        ..Row::new(text, Light::Full)
                    };
                    Self::still(first, has_second.then(Row::dots))
                }
                GapKind::Interlude => Self {
                    announces: has_second.then_some(gap.before),
                    ..Self::still(
                        Row::dots(),
                        has_second.then(|| announced(sheet, gap.before)).flatten(),
                    )
                },
                GapKind::Outro => {
                    let next = has_second.then(|| next_title(cx)).flatten();
                    let next = next.map(text::up_next);
                    Self::still(Row::dots(), next.map(|text| Row::new(text, Light::Plain)))
                }
            },
            Moment::Before => sung(sheet, 0, false, wanted),
            Moment::Line(number) => sung(sheet, number, true, wanted),
        }
    }
}

/// Both on one line, which is in one script.
fn joined(first: &Wording, second: &Wording) -> Wording {
    let (first, script) = (first.text(), first.script());
    let script = script.of_beside([&**first, &**second.text()]);
    Wording::new(format!("{first} · {}", second.text()), script)
}

/// The title of what plays next, unless nobody can know.
fn next_title(cx: &App) -> Option<Arc<str>> {
    let queue = &services(cx).playback.read(cx).snapshot().queue;
    if queue.is_roaming() {
        return None;
    }
    match queue.following()? {
        Track::Song(id) => Some(services(cx).songs.read(cx).song(id)?.title.clone()),
        Track::File(id) => Some(services(cx).engine.local_song(id)?.title),
        Track::Episode(_) => None,
    }
}

fn said(sheet: &Sheet, line: &LyricLine) -> Wording {
    Wording::new(line.text.clone(), sheet.script_of(&line.text))
}

fn announced(sheet: &Sheet, number: usize) -> Option<Row> {
    let line = sheet.lines.get(number)?;
    Some(Row::new(said(sheet, line), Light::Plain))
}

fn sung(sheet: &Sheet, number: usize, has_begun: bool, wanted: SecondLine) -> Scene {
    let line = &sheet.lines[number];
    let after = sheet.lines.get(number + 1);
    let end = (line.end.or(after.map(|next| next.start))).unwrap_or(line.start);
    let span = Some((line.start.as_secs_f32(), end.as_secs_f32()));
    let words: Arc<[TimedWord]> = timed(&line.words).into();
    let light = if !has_begun {
        Light::Plain
    } else if words.is_empty() {
        Light::Full
    } else {
        Light::Words(words)
    };
    let own = match wanted {
        SecondLine::Translation => line.translation.as_ref(),
        SecondLine::Romanization => line.romanization.as_ref(),
        SecondLine::None | SecondLine::Next => None,
    };
    let own = own.map(|text| Row::new(text.clone(), Light::Plain));
    let has_next = wanted != SecondLine::None && own.is_none() && after.is_some();
    let second = if has_next {
        announced(sheet, number + 1)
    } else {
        own
    };
    Scene {
        first: Row {
            span,
            ..Row::new(said(sheet, line), light)
        },
        second: second.map(|row| Row { span, ..row }),
        sings: Some(number),
        announces: has_next.then_some(number + 1),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn sheet() -> Sheet {
        let line = |start: u64, text: &str, translation: Option<&str>| LyricLine {
            start: Duration::from_secs(start),
            end: None,
            text: text.into(),
            words: Arc::new([]),
            translation: translation.map(Into::into),
            romanization: None,
        };
        let lines = [
            line(1, "one", Some("eins")),
            line(4, "two", None),
            line(9, "three", Some("drei")),
        ];
        Sheet::new(Arc::new([]), true, lines.into())
    }

    fn second(scene: &Scene) -> Option<&str> {
        scene.second.as_ref().map(|row| row.text.text().as_ref())
    }

    #[test]
    fn without_its_own_the_second_line_is_the_next_one() {
        let sheet = sheet();
        let scene = |number, wanted| sung(&sheet, number, true, wanted);
        let translated = scene(0, SecondLine::Translation);
        assert_eq!(
            (second(&translated), translated.announces),
            (Some("eins"), None)
        );
        let missing = scene(1, SecondLine::Translation);
        assert_eq!(
            (second(&missing), missing.announces),
            (Some("three"), Some(2))
        );
        assert_eq!(second(&scene(0, SecondLine::Romanization)), Some("two"));
        assert_eq!(second(&scene(2, SecondLine::Next)), None);
        assert_eq!(second(&scene(0, SecondLine::None)), None);
    }

    #[test]
    fn only_an_announced_line_moves_up() {
        let sheet = sheet();
        let scene = |number, wanted| sung(&sheet, number, true, wanted);
        let next = SecondLine::Next;
        assert!(scene(1, next).follows(&scene(0, next)));
        assert!(!scene(2, next).follows(&scene(0, next)));
        assert!(!scene(1, next).follows(&scene(0, SecondLine::Translation)));
        // Until the next line begins, or for ever, if nobody knows when.
        assert_eq!(scene(0, next).first.span, Some((1., 4.)));
        assert_eq!(scene(2, next).first.span, Some((9., 9.)));
    }
}
