//! What the introduction of an episode says: its text, the times it names, the
//! parts those cut the episode into, and the songs heard in it.

use std::ops::{Deref, Range};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, FontWeight, InteractiveText, IntoElement, SharedString, StyledText,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use lapis_model::{Episode, Origin, Scene, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::{ActiveTheme, Toast, format, toast};

use crate::services::services;
use crate::song_rows::Group;
use crate::words;

/// Someone who was sent to a part is in it, not at the end of the one before.
const SLACK: Duration = Duration::from_millis(10);
/// Keeps a time in a text and the ground under it on one line.
const NARROW: char = '\u{202f}';

/// A part of an episode. The first one has no name if the introduction begins
/// with a later time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chapter {
    pub start: Duration,
    pub end: Duration,
    pub name: SharedString,
}

/// The parts of an episode in order: at least one, and the first begins with
/// it.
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

    /// Whether there is more than one place to go to.
    pub fn is_cut(&self) -> bool {
        self.len() > 1
    }

    /// The one a moment falls into.
    pub fn at(&self, moment: Duration) -> usize {
        self.partition_point(|chapter| chapter.start <= moment + SLACK)
            .saturating_sub(1)
    }

    /// What the part at a moment is called, if it has a name.
    pub fn name_at(&self, moment: Duration) -> Option<SharedString> {
        let name = &self[self.at(moment)].name;
        (!name.is_empty()).then(|| name.clone())
    }
}

/// A line that begins with a time inside the episode.
struct Mark {
    at: Duration,
    /// As the text has it.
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

/// The times inside an episode of this length that a text names, such as
/// `12:45` and `1:02:30`.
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
    /// A part to go to.
    Row(Mark),
    Heading(SharedString),
    /// The times in it, and where they are.
    Text(SharedString, Vec<(Range<usize>, Duration)>),
}

impl Block {
    /// The room before and after it. Between two the larger one counts.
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
            // A short line of its own above others.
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

/// Plays an episode from a moment on, whatever plays now.
pub fn play_from(episode: &Episode, at: Duration, cx: &mut App) {
    let track = Track::Episode(episode.id);
    let services = services(cx);
    let playback = services.playback.clone();
    let player = services.engine.player();
    if playback.read(cx).track() == Some(track) {
        player.seek(at);
        return player.resume();
    }
    player.set_start(track, Some(at));
    let podcast = &episode.podcast;
    let candidate = Candidate {
        track,
        play: None,
        podcast: Some(podcast.id),
    };
    let source = Source {
        origin: Origin::Podcast(podcast.id),
        name: podcast.title.clone(),
        scene: Scene::Elsewhere,
    };
    match player.play([candidate], Some(0), source) {
        Ok(_) => playback.update(cx, |playback, _| playback.place(track)),
        Err(why) => toast(cx, Toast::new(words::refused(why))),
    }
}

/// An introduction, taken apart once. Whoever shows it keeps it, and draws it
/// again while the episode plays: the part that is heard is lit.
pub struct Introduction {
    episode: Arc<Episode>,
    chapters: Chapters,
    blocks: Vec<Block>,
    songs: Option<Group>,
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
        Self {
            chapters: Chapters::of(&episode),
            blocks: blocks(text, episode.duration),
            songs: (!episode.songs.is_empty()).then(|| Group::new(songs, source)),
            episode,
        }
    }

    pub fn episode(&self) -> &Arc<Episode> {
        &self.episode
    }

    pub fn chapters(&self) -> &Chapters {
        &self.chapters
    }

    /// The part that is heard now; `None` while something else plays.
    pub fn current(&self, cx: &App) -> Option<usize> {
        let playback = services(cx).playback.read(cx);
        let is_it = playback.track() == Some(Track::Episode(self.episode.id));
        is_it.then(|| self.chapters.at(playback.position(cx).at))
    }

    /// The text, in the size, the colour and the line height around it. The
    /// rows of the parts reach 8 beyond it on both sides.
    pub fn text(&self, window: &mut Window, cx: &mut App) -> AnyElement {
        if self.blocks.is_empty() {
            return div()
                .text_color(cx.theme().text_tertiary)
                .child("主播没有写介绍。")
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
        let (hover, pressed) = (theme.hover, theme.pressed);
        let (time, name) = if is_now {
            (theme.accent, theme.accent)
        } else {
            (theme.text_tertiary, theme.text)
        };
        let (episode, at) = (self.episode.clone(), mark.at);
        div()
            .id(("chapter", index))
            .mx(px(-8.))
            .min_h(px(34.))
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_baseline()
            .gap(px(14.))
            .rounded(theme.radius_md)
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            .on_click(move |_, _, cx| play_from(&episode, at, cx))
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

    /// A paragraph with times in it, each on a ground of its own.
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
        let (episode, places) = (self.episode.clone(), ranges.clone());
        let text = InteractiveText::new(("text", index), styled)
            .on_click(ranges, move |index, _, cx| {
                play_from(&episode, times[index], cx);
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
        // The ground is painted first, and the text knows by then where it is.
        div()
            .relative()
            .child(ground)
            .child(text)
            .into_any_element()
    }

    /// The songs heard in it, with their heading; `None` without any. The rows
    /// reach 8 beyond the text on both sides.
    pub fn songs(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let songs = self.songs.as_ref()?;
        let count = songs.songs.len();
        let rows: Vec<_> = (0..count).map(|at| songs.row(at, window, cx)).collect();
        let theme = cx.theme();
        let title = heading(cx)
            .mt(px(20.))
            .mb(px(8.))
            .flex()
            .items_baseline()
            .gap(px(6.))
            .child("用到的歌曲")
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

    fn found(text: &str) -> Vec<(&str, u64)> {
        times(text, HOUR)
            .map(|(range, at)| (&text[range], at.as_secs()))
            .collect()
    }

    #[test]
    fn a_text_names_times_in_every_way_people_write_them() {
        assert_eq!(found("00:00 开场"), [("00:00", 0)]);
        assert_eq!(found("原话在 13:50 左右"), [("13:50", 830)]);
        assert_eq!(
            found("63:15，1:02:30："),
            [("63:15", 3_795), ("1:02:30", 3_750)]
        );
        assert_eq!(found("00:12:45：正题"), [("00:12:45", 765)]);
    }

    #[test]
    fn numbers_that_are_no_times_stay_text() {
        // Past the end, no seconds, part of a word, an aspect of a picture.
        for text in [
            "99:00",
            "12:75",
            "v1:20",
            "12:45pm",
            "1:2",
            "2026-12-22",
            "1:2:3:04",
        ] {
            assert_eq!(found(text), [], "{text}");
        }
    }

    fn episode(text: &str) -> Episode {
        Episode {
            id: EpisodeId(1),
            title: "".into(),
            artwork: Artwork::None,
            podcast: PodcastRef {
                id: PodcastId(1),
                title: "".into(),
            },
            host: None,
            play_count: 0,
            mark: None,
            number: None,
            published_at: 0,
            duration: HOUR,
            description: Some(text.into()),
            songs: Vec::new(),
        }
    }

    #[test]
    fn times_at_the_beginning_of_lines_cut_the_episode() {
        let text = "先说 01:00 的事\n\n时间点\n03:20 - 晚饭\n12:45 一碗面\n12:45 又一次";
        let chapters = Chapters::of(&episode(text));
        let parts: Vec<_> = (chapters.iter())
            .map(|it| (it.start.as_secs(), it.end.as_secs(), it.name.as_ref()))
            .collect();
        assert_eq!(
            parts,
            [(0, 200, ""), (200, 765, "晚饭"), (765, 4_000, "一碗面")]
        );
        let at = |seconds: f32| chapters.at(Duration::from_secs_f32(seconds));
        assert_eq!([at(0.), at(199.), at(199.995), at(3_999.)], [0, 0, 1, 2]);
        assert_eq!(chapters.name_at(Duration::ZERO), None);
        assert!(!Chapters::of(&episode("没有时间点")).is_cut());
    }

    #[test]
    fn a_short_line_above_others_is_a_heading() {
        let kinds = |text: &str| -> String {
            let blocks = blocks(text, HOUR);
            let kind = |block: &Block| match block {
                Block::Row(_) => 'r',
                Block::Heading(_) => 'h',
                Block::Text(..) => 't',
            };
            blocks.iter().map(kind).collect()
        };
        assert_eq!(
            kinds("一段话\n\n时间点\n00:00 开场\n\n主播\n两个人。"),
            "thrht"
        );
        assert_eq!(kinds("你好。\n接着说"), "tt");
    }
}
