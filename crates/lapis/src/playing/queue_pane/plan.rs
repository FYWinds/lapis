//! Where everything of the queue is, without anything that is drawn.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use lapis_model::Track;
use lapis_player::queue::{Entry, Queue, Section};

/// Above and below the rows.
pub const TOP: f32 = 6.;
pub const BOTTOM: f32 = 16.;

/// A row, wherever it is: the same track can be in both sections.
pub type Key = (Section, Track);

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Line {
    /// The heading of the whole list.
    Title,
    /// What the recommendations were made from.
    Heart,
    Now,
    Current,
    Heading(Section),
    /// There is nothing more to come.
    End,
    /// There is, but nobody can say what.
    Hidden,
}

pub struct Fixed {
    pub line: Line,
    pub top: f32,
    pub height: f32,
}

/// Where everything of the list is, for one state of the queue.
pub struct Plan {
    pub queue: Arc<Queue>,
    /// The tracks of the line and of the list.
    pub line: Vec<Track>,
    pub list: Vec<Track>,
    /// Those of the list the service recommended.
    pub recommended: HashSet<Track>,
    /// Everything but the rows of the two sections.
    pub fixed: Vec<Fixed>,
    /// Where the rows of the line and of the list begin.
    starts: [f32; 2],
    pub height: f32,
    /// Of a row, as it is drawn.
    pub row: f32,
    /// Tracks are counted as episodes, not as songs.
    pub only_episodes: bool,
    /// It begins with what is to come.
    pub is_brief: bool,
}

impl Plan {
    pub fn new(queue: Arc<Queue>, is_brief: bool, row: f32) -> Self {
        let tracks = |entries: &mut dyn Iterator<Item = Entry<'_>>| -> Vec<Track> {
            entries.map(|entry| entry.track).collect()
        };
        let line = tracks(&mut queue.line());
        let list = tracks(&mut queue.upcoming());
        let recommended = queue.upcoming().filter(|entry| entry.recommended);
        let recommended = recommended.map(|entry| entry.track).collect();
        let is_episode = |track: &Track| matches!(track, Track::Episode(_));
        let current = queue.current().map(|entry| entry.track);
        let only_episodes = current.iter().chain(&line).chain(&list).all(is_episode);

        let mut fixed = Vec::new();
        let mut at = TOP;
        let mut put = |line: Line, height: f32, at: &mut f32| {
            let top = *at;
            fixed.push(Fixed { line, top, height });
            *at += height;
        };
        if !is_brief {
            put(Line::Title, 34., &mut at);
        }
        if queue.heartbeat().is_some() {
            put(Line::Heart, 4. + 38., &mut at);
        }
        if !is_brief {
            put(Line::Now, 33., &mut at);
            put(Line::Current, row, &mut at);
        }
        let mut starts = [0.; 2];
        // The headings are taller while they have a button.
        let heading = if line.is_empty() && !is_brief {
            34.
        } else {
            38.
        };
        let sections = [(Section::Line, &line), (Section::List, &list)];
        for ((section, tracks), start) in sections.into_iter().zip(&mut starts) {
            if !tracks.is_empty() {
                put(Line::Heading(section), heading, &mut at);
                *start = at;
                at += tracks.len() as f32 * row;
            }
        }
        if queue.is_roaming() {
            put(Line::Hidden, 10. + 38., &mut at);
        } else if line.is_empty() && list.is_empty() {
            put(Line::End, 34., &mut at);
        }
        Self {
            line,
            list,
            recommended,
            fixed,
            starts,
            height: at + BOTTOM,
            row,
            only_episodes,
            is_brief,
            queue,
        }
    }

    pub fn tracks(&self, section: Section) -> &[Track] {
        match section {
            Section::Line => &self.line,
            Section::List => &self.list,
        }
    }

    pub fn start(&self, section: Section) -> f32 {
        match section {
            Section::Line => self.starts[0],
            Section::List => self.starts[1],
        }
    }

    /// How many are to come.
    pub fn count(&self) -> usize {
        self.line.len() + self.list.len()
    }

    /// The rows of a section that are between two heights.
    pub fn seen(&self, section: Section, from: f32, to: f32) -> Range<usize> {
        let (start, count) = (self.start(section), self.tracks(section).len());
        let row = |y: f32| ((y - start) / self.row).clamp(0., count as f32);
        row(from).floor() as usize..row(to).ceil() as usize
    }

    /// The place between two rows that is nearest to a height: before which row
    /// of which section, and how high it is.
    pub fn gap(&self, y: f32) -> Option<(Section, usize, f32)> {
        [Section::Line, Section::List]
            .into_iter()
            .filter(|&section| !self.tracks(section).is_empty())
            .map(|section| {
                let count = self.tracks(section).len();
                let start = self.start(section);
                let before = ((y - start) / self.row).round().clamp(0., count as f32);
                (section, before as usize, start + before * self.row)
            })
            .min_by(|a, b| (a.2 - y).abs().total_cmp(&(b.2 - y).abs()))
    }

    /// Where every row is.
    pub fn places(&self) -> HashMap<Key, f32> {
        let of = |section: Section| {
            let start = self.start(section);
            let rows = self.tracks(section).iter().enumerate();
            rows.map(move |(at, &track)| ((section, track), start + at as f32 * self.row))
        };
        of(Section::Line).chain(of(Section::List)).collect()
    }

    /// The row a number of steps away from another one, or the first.
    pub fn step(&self, from: Option<Key>, by: isize) -> Option<Key> {
        let all = || {
            let of = |section: Section| {
                let rows = self.tracks(section).iter();
                rows.map(move |&track| (section, track))
            };
            of(Section::Line).chain(of(Section::List))
        };
        let at = from.and_then(|from| all().position(|key| key == from));
        let last = self.count().checked_sub(1)?;
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        all().nth(to)
    }
}

#[cfg(test)]
mod tests {
    use lapis_model::{Origin, Playability, Scene, SongId};
    use lapis_player::queue::{Candidate, Source};

    use super::*;

    const ROW: f32 = 52.;

    fn song(id: u64) -> Track {
        Track::Song(SongId(id))
    }

    /// The first of `list` plays, and all of `line` waits before the others.
    fn plan(list: Range<u64>, line: Range<u64>) -> Plan {
        let source = || Source {
            origin: Origin::Other,
            name: "list".into(),
            scene: Scene::Elsewhere,
        };
        let candidates = |ids: Range<u64>| {
            ids.map(|id| Candidate {
                track: song(id),
                play: Some(Playability::Playable),
                podcast: None,
            })
        };
        let mut queue = Queue::new(1);
        let _ = queue.play(candidates(list), Some(0), source());
        let _ = queue.line_up(candidates(line), source());
        Plan::new(Arc::new(queue), false, ROW)
    }

    #[test]
    fn a_row_goes_to_the_nearest_gap_of_either_section() {
        let plan = plan(1..5, 10..12);
        let (line, list) = (plan.start(Section::Line), plan.start(Section::List));
        let gap = |y: f32| plan.gap(y).map(|(section, place, _)| (section, place));

        assert_eq!(gap(-500.), Some((Section::Line, 0)));
        assert_eq!(gap(line + ROW * 1.4), Some((Section::Line, 1)));
        // The heading in between belongs to whichever is nearer.
        assert_eq!(gap(line + ROW * 2. + 2.), Some((Section::Line, 2)));
        assert_eq!(gap(list - 2.), Some((Section::List, 0)));
        assert_eq!(gap(f32::from(u16::MAX)), Some((Section::List, 3)));
    }

    #[test]
    fn the_keys_walk_from_one_section_into_the_other() {
        let plan = plan(1..4, 10..12);
        let last_in_line = Some((Section::Line, song(11)));
        let first_in_list = Some((Section::List, song(2)));

        assert_eq!(plan.step(None, 1), Some((Section::Line, song(10))));
        assert_eq!(plan.step(last_in_line, 1), first_in_list);
        assert_eq!(plan.step(first_in_list, -1), last_in_line);
        let end = Some((Section::List, song(3)));
        assert_eq!(plan.step(end, 1), end);
    }

    #[test]
    fn only_rows_that_can_be_seen_are_drawn() {
        let plan = plan(1..10_001, 0..0);
        let start = plan.start(Section::List);
        assert_eq!(plan.seen(Section::List, 0., start), 0..0);
        let seen = plan.seen(Section::List, start + ROW * 100.5, start + ROW * 103.5);
        assert_eq!(seen, 100..104);
        let end = plan.seen(Section::List, plan.height - ROW, plan.height + ROW);
        assert_eq!(end.end, 9_999);
    }
}
