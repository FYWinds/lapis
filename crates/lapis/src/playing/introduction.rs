//! The introduction of an episode: its text, the timestamps in it, the chapters
//! they define, and the songs used in the episode.

use std::ops::{Deref, Range};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, FontWeight, InteractiveText, IntoElement, SharedString, StyledText,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use lapis_model::{Episode, Origin, Scene, Track};
use lapis_player::queue::Source;
use lapis_ui::{ActiveTheme, Ground, Grounded, format};

use crate::services::services;
use crate::text::playing as text;
use crate::things::episodes;
use crate::things::song_rows::Group;

/// After a jump to a chapter the position can be slightly before its start.
/// This tolerance keeps it from counting as the previous chapter.
const SLACK: Duration = Duration::from_millis(10);
/// Keeps a timestamp and its background on one line.
const NARROW: char = '\u{202f}';

/// A chapter of an episode. The first one has no name unless a line of the
/// introduction starts with the timestamp 0:00.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub start: Duration,
    pub end: Duration,
    pub name: SharedString,
}

/// The chapters of an episode in order. There is always at least one, and the
/// first starts at zero.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapters(Rc<[Chapter]>);

impl Deref for Chapters {
    type Target = [Chapter];

    fn deref(&self) -> &[Chapter] {
        &self.0
    }
}

impl Chapters {
    pub fn of(episode: &Episode) -> Self {
        let text = episode.description.as_deref().unwrap_or_default();
        let named = text.lines().filter_map(|line| mark(line, episode.duration));
        let mut parts: Vec<_> = named.map(|mark| (mark.at, mark.name)).collect();
        parts.sort_by_key(|(at, _)| *at);
        parts.dedup_by_key(|(at, _)| *at);
        if parts.first().is_none_or(|(at, _)| !at.is_zero()) {
            parts.insert(0, (Duration::ZERO, SharedString::default()));
        }
        let ends: Vec<_> = (parts.iter().skip(1).map(|(at, _)| *at))
            .chain([episode.duration])
            .collect();
        let chapters = parts.into_iter().zip(ends);
        Self(
            chapters
                .map(|((start, name), end)| Chapter { start, end, name })
                .collect(),
        )
    }

    /// Whether there is more than one chapter.
    pub fn is_cut(&self) -> bool {
        self.len() > 1
    }

    /// The index of the chapter at `moment`.
    pub fn at(&self, moment: Duration) -> usize {
        self.partition_point(|chapter| chapter.start <= moment + SLACK)
            .saturating_sub(1)
    }

    /// The name of the chapter at `moment`, if it has one.
    pub fn name_at(&self, moment: Duration) -> Option<SharedString> {
        let name = &self[self.at(moment)].name;
        (!name.is_empty()).then(|| name.clone())
    }
}

/// A line that starts with a timestamp within the episode.
struct Mark {
    at: Duration,
    /// The timestamp as written in the text.
    written: SharedString,
    name: SharedString,
}

fn mark(line: &str, length: Duration) -> Option<Mark> {
    let line = line.trim();
    let (range, at) = times(line, length).next()?;
    if range.start > 0 {
        return None;
    }
    let is_between = |letter: char| letter.is_whitespace() || "-–—|｜:：·".contains(letter);
    Some(Mark {
        at,
        written: line[range.clone()].to_owned().into(),
        name: line[range.end..]
            .trim_start_matches(is_between)
            .to_owned()
            .into(),
    })
}

/// Finds timestamps such as `12:45` and `1:02:30` in a text. Those past the
/// `length` of the episode are ignored.
fn times(text: &str, length: Duration) -> impl Iterator<Item = (Range<usize>, Duration)> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        while let Some(found) = text[from..].find(|letter: char| letter.is_ascii_digit()) {
            let start = from + found;
            let rest = &text[start..];
            let end = rest
                .find(|letter: char| !letter.is_ascii_digit() && letter != ':')
                .unwrap_or(rest.len());
            from = start + end;
            let is_word = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
            if text[..start].ends_with(is_word) || rest[end..].starts_with(is_word) {
                continue;
            }
            let written = rest[..end].trim_end_matches(':');
            if let Some(at) = time(written).filter(|at| *at < length) {
                return Some((start..start + written.len(), at));
            }
        }
        None
    })
}

fn time(written: &str) -> Option<Duration> {
    let mut parts = written.rsplit(':');
    let mut part = |most: usize| {
        let digits = parts.next()?;
        let fits = (1..=most).contains(&digits.len());
        fits.then(|| digits.parse::<u64>().ok()).flatten()
    };
    let (seconds, minutes) = (part(2)?, part(3)?);
    let hours = part(2);
    let is_whole = written.matches(':').count() == if hours.is_some() { 2 } else { 1 };
    let two_digits = written.len() - written.rfind(':')? == 3;
    (is_whole && two_digits && seconds < 60)
        .then(|| Duration::from_secs(hours.unwrap_or(0) * 3600 + minutes * 60 + seconds))
}

enum Block {
    /// A chapter that can be clicked.
    Row(Mark),
    Heading(SharedString),
    /// A paragraph, and the timestamps in it with their positions.
    Text(SharedString, Vec<(Range<usize>, Duration)>),
}

impl Block {
    /// The margins above and below. Between two blocks the larger one applies.
    fn margins(&self, after_row: bool) -> (f32, f32) {
        match self {
            Self::Row(_) => (0., 0.),
            Self::Heading(_) => (if after_row { 18. } else { 20. }, 8.),
            Self::Text(..) => (if after_row { 18. } else { 0. }, 14.),
        }
    }
}

fn blocks(text: &str, length: Duration) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let is_empty = |at: Option<usize>| {
        at.and_then(|at| lines.get(at))
            .is_none_or(|line| line.is_empty())
    };
    let blocks = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !line.is_empty());
    blocks
        .map(|(at, line)| {
            if let Some(mark) = mark(line, length) {
                return Block::Row(mark);
            }
            // A short line that starts a paragraph, with text right below it.
            let is_heading = line.chars().count() < 9
                && is_empty(at.checked_sub(1))
                && !is_empty(Some(at + 1))
                && !line.contains(['。', '，', '！', '？']);
            if is_heading {
                return Block::Heading((*line).to_owned().into());
            }
            let (mut text, mut links) = (String::with_capacity(line.len()), Vec::new());
            let mut from = 0;
            for (range, time) in times(line, length) {
                text.push_str(&line[from..range.start]);
                let start = text.len();
                text.push(NARROW);
                text.push_str(&line[range.clone()]);
                text.push(NARROW);
                links.push((start..text.len(), time));
                from = range.end;
            }
            text.push_str(&line[from..]);
            Block::Text(text.into(), links)
        })
        .collect()
}

/// A parsed introduction. Views keep it instead of parsing again, because they
/// redraw during playback to highlight the current chapter.
pub struct Introduction {
    episode: Arc<Episode>,
    chapters: Chapters,
    blocks: Vec<Block>,
    songs: Option<Group>,
    among: (episodes::Group, usize),
}

impl Introduction {
    pub fn new(episode: Arc<Episode>) -> Self {
        let text = episode.description.as_deref().unwrap_or_default();
        let songs = episode.songs.iter().cloned().map(Arc::new);
        let source = Source {
            origin: Origin::Other,
            name: episode.title.clone(),
            scene: Scene::Elsewhere,
        };
        let podcast = episodes::source(episode.podcast.id, &episode.podcast.title);
        Self {
            chapters: Chapters::of(&episode),
            blocks: blocks(text, episode.duration),
            songs: (!episode.songs.is_empty()).then(|| Group::new(songs, source)),
            among: (episodes::Group::new([episode.clone()], podcast), 0),
            episode,
        }
    }

    pub fn episode(&self) -> &Arc<Episode> {
        &self.episode
    }

    pub fn chapters(&self) -> &Chapters {
        &self.chapters
    }

    /// The episodes to play from when the user clicks a timestamp, and the index
    /// of this one. Only this episode unless [`Self::set_among`] was called.
    pub fn among(&self) -> &(episodes::Group, usize) {
        &self.among
    }

    pub fn set_among(&mut self, group: episodes::Group, at: usize) {
        self.among = (group, at);
    }

    /// The index of the current chapter; `None` if this is not the current
    /// track.
    pub fn current(&self, cx: &App) -> Option<usize> {
        let playback = services(cx).playback.read(cx);
        let is_it = playback.track() == Some(Track::Episode(self.episode.id));
        is_it.then(|| self.chapters.at(playback.position(cx).at))
    }

    /// The text, which inherits its size, color and line height. Chapter rows
    /// extend 8 px past it on both sides.
    pub fn text(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        if self.blocks.is_empty() {
            return div()
                .text_color(cx.theme().text_tertiary)
                .child(text::no_introduction())
                .into_any_element();
        }
        let now = self.current(cx).map(|at| self.chapters[at].start);
        let mut below = 0.;
        let mut was_row = false;
        let rows: Vec<_> = (self.blocks.iter().enumerate())
            .map(|(index, block)| {
                let (above, after) = block.margins(was_row);
                let gap = if index == 0 { 0. } else { above.max(below) };
                below = after;
                was_row = matches!(block, Block::Row(_));
                div().mt(px(gap)).child(match block {
                    Block::Row(mark) => self.row(index, mark, now == Some(mark.at), cx),
                    Block::Heading(text) => heading(cx).child(text.clone()).into_any_element(),
                    Block::Text(text, links) if links.is_empty() => {
                        div().child(text.clone()).into_any_element()
                    }
                    Block::Text(text, links) => self.linked(index, text, links, window, cx),
                })
            })
            .collect();
        div().flex().flex_col().children(rows).into_any_element()
    }

    fn row(&self, index: usize, mark: &Mark, is_now: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let ground = Ground::new(theme.radius_md)
            .hover(theme.hover)
            .pressed(theme.pressed);
        let (time, name) = if is_now {
            (theme.accent, theme.accent)
        } else {
            (theme.text_tertiary, theme.text)
        };
        let ((among, at), moment) = (self.among.clone(), mark.at);
        div()
            .id(("chapter", index))
            .mx(px(-8.))
            .min_h(px(34.))
            .px(px(8.))
            .py(px(6.))
            .flex()
            .items_baseline()
            .gap(px(14.))
            .ground(ground)
            .cursor_pointer()
            .on_click(move |_, _, cx| among.play_from(at, moment, cx))
            .child(
                div()
                    .flex_none()
                    .min_w(px(40.))
                    .text_size(theme.text_small)
                    .text_color(time)
                    .font_features(format::tabular())
                    .child(mark.written.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_color(name)
                    .when(is_now, |name| name.font_weight(FontWeight::MEDIUM))
                    .child(mark.name.clone()),
            )
            .into_any_element()
    }

    /// A paragraph with timestamps, each drawn on its own background.
    fn linked(
        &self,
        index: usize,
        text: &SharedString,
        links: &[(Range<usize>, Duration)],
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let hovered = window.use_keyed_state(("time-hovered", index), cx, |_, _| None);
        let lit: Option<usize> = *hovered.read(cx);
        let ink = cx.theme().text;
        let highlight = |(range, _): &(Range<usize>, Duration)| (range.clone(), ink.into());
        let styled = StyledText::new(text.clone()).with_highlights(links.iter().map(highlight));
        let layout = styled.layout().clone();
        let ranges: Vec<_> = links.iter().map(|(range, _)| range.clone()).collect();
        let grounds = ranges.clone();
        let ground = canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let theme = cx.theme();
                let line = layout.line_height();
                let height = (theme.text_small * 1.6).min(line);
                for (index, range) in grounds.iter().enumerate() {
                    let ends = (range.start, range.end);
                    let (Some(from), Some(to)) = (
                        layout.position_for_index(ends.0),
                        layout.position_for_index(ends.1),
                    ) else {
                        continue;
                    };
                    let place = Bounds::new(
                        from + point(px(-2.), (line - height) / 2.),
                        size(to.x - from.x + px(4.), height),
                    );
                    let ink = theme.ink(if lit == Some(index) { 0.14 } else { 0.08 });
                    window.paint_quad(fill(place, ink).corner_radii(theme.radius_xs));
                }
            },
        )
        .absolute()
        .inset_0();
        let times: Vec<_> = links.iter().map(|(_, at)| *at).collect();
        let ((among, at), places) = (self.among.clone(), ranges.clone());
        let text = InteractiveText::new(("text", index), styled)
            .on_click(ranges, move |index, _, cx| {
                among.play_from(at, times[index], cx);
            })
            .on_hover(move |at, _, _, cx| {
                let now = at.and_then(|at| places.iter().position(|range| range.contains(&at)));
                if *hovered.read(cx) != now {
                    hovered.update(cx, |hovered, cx| {
                        *hovered = now;
                        cx.notify();
                    });
                }
            });
        // The canvas paints before the text, whose layout is known by then.
        div()
            .relative()
            .child(ground)
            .child(text)
            .into_any_element()
    }

    /// The songs used in the episode, with a heading; `None` if there are none.
    /// The rows extend 8 px past the text on both sides.
    pub fn songs(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let songs = self.songs.as_ref()?;
        let count = songs.picks.len();
        let rows: Vec<_> = (0..count).map(|at| songs.row(at, window, cx)).collect();
        let theme = cx.theme();
        let title = heading(cx)
            .mt(px(20.))
            .mb(px(8.))
            .flex()
            .items_baseline()
            .gap(px(6.))
            .child(text::songs_used())
            .child(
                div()
                    .text_size(theme.text_small)
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_tertiary)
                    .child(count.to_string()),
            );
        Some(
            div()
                .child(title)
                .child(div().mx(px(-8.)).children(rows))
                .into_any_element(),
        )
    }
}

fn heading(cx: &App) -> gpui::Div {
    let theme = cx.theme();
    div()
        .text_size(theme.text_body)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text)
}

#[cfg(test)]
mod tests {
    use lapis_model::{Artwork, EpisodeId, PodcastId, PodcastRef};

    use super::*;

    const HOUR: Duration = Duration::from_secs(4_000);

    #[test]
    fn times_are_told_from_other_numbers() {
        let found = |text: &str| -> Vec<(String, u64)> {
            let times = times(text, HOUR);
            times
                .map(|(range, at)| (text[range].to_owned(), at.as_secs()))
                .collect()
        };
        let times = [("63:15".into(), 3_795), ("1:02:30".into(), 3_750)];
        assert_eq!(found("原话在 63:15，1:02:30："), times);
        // Past the end, invalid seconds, part of a word, an aspect ratio.
        assert_eq!(found("99:00 12:75 v1:20 12:45pm 1:2 1:2:3:04"), []);
    }

    fn episode(text: &str) -> Episode {
        Episode {
            id: EpisodeId(1),
            title: "".into(),
            artwork: Artwork::None,
            podcast: PodcastRef {
                id: PodcastId(1),
                title: "".into(),
                artwork: Artwork::None,
            },
            host: None,
            play_count: 0,
            mark: None,
            number: None,
            published_at: None,
            duration: HOUR,
            description: Some(text.into()),
            songs: Vec::new(),
        }
    }

    #[test]
    fn times_at_the_beginning_of_lines_cut_the_episode() {
        let text = "先说 01:00 的事\n\n12:45 一碗面\n03:20 - 晚饭\n12:45 又一次";
        let chapters = Chapters::of(&episode(text));
        let parts: Vec<_> = (chapters.iter())
            .map(|it| (it.start.as_secs(), it.end.as_secs(), it.name.as_ref()))
            .collect();
        assert_eq!(
            parts,
            [(0, 200, ""), (200, 765, "晚饭"), (765, 4_000, "一碗面")]
        );
        assert!(!Chapters::of(&episode("没有时间点")).is_cut());
    }
}
