//! The order a list of songs is shown in, and what the bubble beside its scroll
//! bar says. All of it goes through every song, so it is done away from the
//! interface.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::SharedString;
use icu_collator::options::CollatorOptions;
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::locale;
use lapis_model::{
    Access, AlbumRef, DeviceKind, Episode, PodcastId, Song, SongId, Track, TrackEntry,
};
use lapis_ui::format::Calendar;
use lapis_ui::{Place, TrackColumn, Wording};

use crate::text::song_list as text;

/// Rows from which the frame offers to drag along.
pub const LONG: usize = 400;
/// Of a hundred rows so many have to be in order of time for its months to
/// mean something. The service does not keep to it to the day.
const STEADY: usize = 95;

/// A row of a list before anything is done to it.
#[derive(Debug, Clone)]
pub struct Entry {
    pub track: Track,
    /// Given when the list came with its songs. The others are looked up.
    pub song: Option<Arc<Song>>,
    /// When it was added or played, in milliseconds since 1970.
    pub at: Option<i64>,
    pub plays: Option<u32>,
    pub file: Option<File>,
    /// Which one it is, for a list in which that is not the row.
    pub number: Option<u32>,
    /// Of an episode, without which nobody notes how far it is heard.
    pub podcast: Option<PodcastId>,
    /// Rows of one group follow each other, and have a heading if the list
    /// [has them](super::ListSpec::headings).
    pub group: u32,
    pub device: Option<DeviceKind>,
    /// Stands under the title: a line of its words, and which bytes of that
    /// were looked for.
    pub line: Option<(Wording, Vec<Range<usize>>)>,
    /// How many places it climbed on a chart. Those that are new climbed more
    /// than any other.
    pub climbed: Option<i32>,
}

/// What a list of files says besides the song.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub size: u64,
    pub format: SharedString,
    /// Where that kind stands among others.
    pub rank: u32,
}

impl Entry {
    pub fn new(track: Track) -> Self {
        Self {
            track,
            song: None,
            at: None,
            plays: None,
            file: None,
            number: None,
            podcast: None,
            group: 0,
            device: None,
            line: None,
            climbed: None,
        }
    }

    pub fn played(self, at: i64, device: Option<DeviceKind>) -> Self {
        let at = Some(at);
        Self { at, device, ..self }
    }
}

impl From<&TrackEntry> for Entry {
    fn from(entry: &TrackEntry) -> Self {
        Self {
            at: entry.added_at,
            ..Self::new(Track::Song(entry.song))
        }
    }
}

impl From<Arc<Song>> for Entry {
    fn from(song: Arc<Song>) -> Self {
        let track = Track::Song(song.id);
        Self {
            song: Some(song),
            ..Self::new(track)
        }
    }
}

/// A song that says what both have.
impl From<&Episode> for Entry {
    fn from(episode: &Episode) -> Self {
        let song = Song {
            id: SongId(0),
            title: episode.title.clone(),
            subtitle: None,
            artists: Arc::new([]),
            album: AlbumRef {
                id: None,
                name: episode.podcast.title.clone(),
                artwork: crate::things::episodes::picture(episode).clone(),
            },
            duration: episode.duration,
            disc: 0,
            number: 0,
            released_at: None,
            in_cloud: false,
            loudness: None,
            access: Access::FREE,
        };
        Self {
            song: Some(Arc::new(song)),
            at: episode.published_at,
            plays: Some(u32::try_from(episode.play_count).unwrap_or(u32::MAX))
                .filter(|plays| *plays > 0),
            podcast: Some(episode.podcast.id),
            ..Self::new(Track::Episode(episode.id))
        }
    }
}

/// A column the rows are in the order of, and whether from its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sorting {
    pub by: TrackColumn,
    pub from_end: bool,
}

impl Sorting {
    /// What a click on the name of `column` makes of `now`: from the start,
    /// from the end, then as the list is by itself.
    pub fn next(now: Option<Self>, column: TrackColumn) -> Option<Self> {
        match now {
            Some(now) if now.by == column => (!now.from_end).then_some(Self {
                by: column,
                from_end: true,
            }),
            _ => Some(Self {
                by: column,
                from_end: false,
            }),
        }
    }

    /// Whether it goes by something only the song itself says.
    pub fn needs_songs(self) -> bool {
        matches!(
            self.by,
            TrackColumn::Title
                | TrackColumn::Artists
                | TrackColumn::Album
                | TrackColumn::Duration
                | TrackColumn::Released
        )
    }
}

/// Which rows to show, and in what order.
pub struct Question {
    pub entries: Arc<[Entry]>,
    /// The list as it is by itself: indices of entries.
    pub order: Arc<[u32]>,
    /// One for each entry, as far as they are known.
    pub songs: Vec<Option<Arc<Song>>>,
    pub sorting: Option<Sorting>,
    /// Only songs that say this somewhere.
    pub words: SharedString,
    /// Only songs that are in every one of these.
    pub within: Vec<Arc<HashSet<SongId>>>,
    pub headings: Option<Headed>,
    /// So many of the first ones stand somewhere else.
    pub apart: usize,
}

/// When a list has headings between its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headed {
    /// While it is as it is by itself.
    Plain,
    /// Whenever its rows go by time, also while one looks for something.
    ByTime,
}

/// Rows with a heading before them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub group: u32,
    /// The first of them.
    pub row: usize,
    pub count: usize,
}

#[derive(Default)]
pub struct Answer {
    pub view: Vec<u32>,
    pub places: Vec<Place>,
    pub groups: Vec<Group>,
}

impl Question {
    pub fn answer(&self) -> Answer {
        let words = self.words.trim().to_lowercase();
        let mut view: Vec<u32> = (self.order.iter().copied().skip(self.apart))
            .filter(|&entry| self.is_within(entry) && self.says(entry, &words))
            .collect();
        if let Some(sorting) = self.sorting {
            self.sort(&mut view, sorting);
        }
        let places = self.places(&view);
        let groups = self.groups(&view, &words);
        Answer {
            view,
            places,
            groups,
        }
    }

    fn groups(&self, view: &[u32], words: &str) -> Vec<Group> {
        let has_them = match self.headings {
            None => false,
            Some(Headed::Plain) => self.sorting.is_none() && words.is_empty(),
            Some(Headed::ByTime) => self
                .sorting
                .is_none_or(|sorting| sorting.by == TrackColumn::Played),
        };
        let mut groups: Vec<Group> = Vec::new();
        if !has_them {
            return groups;
        }
        for (row, &entry) in view.iter().enumerate() {
            let group = self.entries[entry as usize].group;
            match groups.last_mut().filter(|last| last.group == group) {
                Some(last) => last.count += 1,
                None => groups.push(Group {
                    group,
                    row,
                    count: 1,
                }),
            }
        }
        groups
    }

    fn is_within(&self, entry: u32) -> bool {
        self.within.is_empty()
            || match self.entries[entry as usize].track {
                Track::Song(id) => self.within.iter().all(|songs| songs.contains(&id)),
                _ => false,
            }
    }

    fn says(&self, entry: u32, words: &str) -> bool {
        if words.is_empty() {
            return true;
        }
        self.songs[entry as usize]
            .as_ref()
            .is_some_and(|song| says(song, words))
    }

    /// Rows that say nothing about what it goes by come last, and equal ones
    /// stay as they were, both also from the end.
    fn sort(&self, view: &mut Vec<u32>, sorting: Sorting) {
        let from_end = sorting.from_end;
        let song = |entry: u32| self.songs[entry as usize].as_deref();
        let given = |entry: u32| &self.entries[entry as usize];
        match sorting.by {
            TrackColumn::Title => {
                let names = Names::new();
                sort_by_key(view, from_end, |it| Some(names.key(&song(it)?.title)));
            }
            TrackColumn::Album => {
                let names = Names::new();
                sort_by_key(view, from_end, |it| Some(names.key(&song(it)?.album.name)));
            }
            TrackColumn::Artists => {
                let names = Names::new();
                sort_by_key(view, from_end, |it| {
                    Some(names.key(&song(it)?.artists.first()?.name))
                });
            }
            TrackColumn::Duration => sort_by_key(view, from_end, |it| Some(song(it)?.duration)),
            // The latest are what one looks for.
            TrackColumn::Added | TrackColumn::Played => {
                sort_by_key(view, from_end, |it| Some(std::cmp::Reverse(given(it).at?)));
            }
            TrackColumn::Released => {
                sort_by_key(view, from_end, |it| {
                    Some(std::cmp::Reverse(song(it)?.released_at?))
                });
            }
            TrackColumn::Plays => {
                sort_by_key(view, from_end, |it| {
                    Some(std::cmp::Reverse(given(it).plays?))
                });
            }
            TrackColumn::Size => {
                sort_by_key(view, from_end, |it| Some(given(it).file.as_ref()?.size));
            }
            TrackColumn::Format => {
                sort_by_key(view, from_end, |it| Some(given(it).file.as_ref()?.rank));
            }
            TrackColumn::Move => {
                sort_by_key(view, from_end, |it| {
                    Some(std::cmp::Reverse(given(it).climbed?))
                });
            }
            TrackColumn::Index
            | TrackColumn::Reason
            | TrackColumn::Cover
            | TrackColumn::Like
            | TrackColumn::Guests
            | TrackColumn::Times
            | TrackColumn::Heard
            | TrackColumn::Published
            | TrackColumn::Device => {}
        }
    }

    /// Where dragging the scroll bar rests: the months where the rows go by
    /// time, the first characters where they go by a name.
    fn places(&self, view: &[u32]) -> Vec<Place> {
        if view.len() < LONG {
            return Vec::new();
        }
        let named = |name: fn(&Song) -> Option<&str>| {
            let name = move |entry: u32| name(self.songs[entry as usize].as_deref()?);
            initials(view.iter().map(|&entry| name(entry)))
        };
        match self.sorting.map(|sorting| sorting.by) {
            None | Some(TrackColumn::Added) => months(
                &(view.iter())
                    .map(|&entry| self.entries[entry as usize].at)
                    .collect::<Vec<_>>(),
            ),
            Some(TrackColumn::Title) => named(|song| Some(&song.title)),
            Some(TrackColumn::Album) => named(|song| Some(&song.album.name)),
            Some(TrackColumn::Artists) => named(|song| Some(&song.artists.first()?.name)),
            Some(_) => Vec::new(),
        }
    }
}

/// Whether a song has these words in it, which are in lower case.
fn says(song: &Song, words: &str) -> bool {
    let says = |text: &str| text.to_lowercase().contains(words);
    says(&song.title)
        || says(&song.album.name)
        || song.artists.iter().any(|artist| says(&artist.name))
}

/// How many of a list would be found, for one that is not on screen. Its
/// entries have their songs.
pub fn count_found(entries: &[Entry], words: &str) -> usize {
    let words = words.trim().to_lowercase();
    let songs = entries.iter().filter_map(|entry| entry.song.as_ref());
    songs.filter(|song| says(song, &words)).count()
}

fn sort_by_key<K: Ord>(view: &mut Vec<u32>, from_end: bool, key: impl Fn(u32) -> Option<K>) {
    let mut keyed: Vec<_> = view.iter().map(|&entry| (key(entry), entry)).collect();
    keyed.sort_by(|(one, _), (other, _)| match (one, other) {
        (Some(one), Some(other)) if from_end => other.cmp(one),
        (Some(one), Some(other)) => one.cmp(other),
        (one, other) => one.is_none().cmp(&other.is_none()),
    });
    view.clear();
    view.extend(keyed.into_iter().map(|(_, entry)| entry));
}

/// Puts anything in the order of its name.
pub fn sort_by_name<T>(items: &mut [T], name: impl Fn(&T) -> &str) {
    let names = Names::new();
    items.sort_by_cached_key(|item| names.key(name(item)));
}

/// Names in the order a Chinese dictionary has them: Chinese by pinyin before
/// Latin letters, 2 before 10, `a` like `A`.
struct Names(CollatorBorrowed<'static>);

impl Names {
    fn new() -> Self {
        let mut preferences = CollatorPreferences::from(&locale!("zh"));
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
        let collator = Collator::try_new(preferences, CollatorOptions::default());
        Self(collator.expect("the data for it is compiled in"))
    }

    /// Compares like the name would.
    fn key(&self, name: &str) -> Vec<u8> {
        let mut key = Vec::with_capacity(name.len() * 2);
        let Ok(()) = self.0.write_sort_key_to(name, &mut key);
        key
    }
}

fn initials<'a>(names: impl Iterator<Item = Option<&'a str>>) -> Vec<Place> {
    let mut places: Vec<Place> = Vec::new();
    for (row, name) in names.enumerate() {
        let Some(first) = name.and_then(|name| name.trim_start().chars().next()) else {
            continue;
        };
        let label: String = first.to_uppercase().collect();
        if places.last().is_none_or(|last| *last.label != *label) {
            places.push(Place {
                row,
                label: label.into(),
                group: SharedString::default(),
            });
        }
    }
    places
}

/// Where each month begins, if the rows go by time in one direction. A few that
/// are out of line are passed over.
fn months(added: &[Option<i64>]) -> Vec<Place> {
    let calendar = Calendar::now();
    let days: Vec<_> = (added.iter().enumerate())
        .filter_map(|(row, at)| {
            let day = calendar.day((*at)?);
            Some((row, day.year(), day.month(), day.day()))
        })
        .collect();
    let key = |&(_, year, month, day): &(usize, _, _, _)| {
        i64::from(year) * 372 + (month as i64) * 31 + day as i64
    };
    let steady = |sign: i64| longest_rise(days.iter().map(|day| sign * key(day)));
    let (back, forth) = (steady(-1), steady(1));
    let line = if back.len() >= forth.len() {
        back
    } else {
        forth
    };
    if line.len() * 100 < added.len() * STEADY {
        return Vec::new();
    }
    let mut places = Vec::new();
    let mut last = None;
    for at in line {
        let (row, year, month, _) = days[at];
        if last != Some((year, month)) {
            last = Some((year, month));
            places.push(Place {
                // What comes before the first one belongs to it as well.
                row: if places.is_empty() { 0 } else { row },
                label: text::month(year, month as u32).into(),
                group: year.to_string().into(),
            });
        }
    }
    places
}

/// The indices of the longest part that never falls, leaving out as few as
/// possible.
fn longest_rise(values: impl ExactSizeIterator<Item = i64>) -> Vec<usize> {
    let mut before = Vec::with_capacity(values.len());
    // For each length, the smallest value such a part can end with, and where.
    let mut ends: Vec<(i64, usize)> = Vec::new();
    for (at, value) in values.enumerate() {
        let length = ends.partition_point(|&(end, _)| end <= value);
        before.push(length.checked_sub(1).map(|shorter| ends[shorter].1));
        match ends.get_mut(length) {
            Some(end) => *end = (value, at),
            None => ends.push((value, at)),
        }
    }
    let mut part = Vec::with_capacity(ends.len());
    let mut next = ends.last().map(|&(_, at)| at);
    while let Some(at) = next {
        part.push(at);
        next = before[at];
    }
    part.reverse();
    part
}

/// The rows of `order` with those of `moved` taken out and put back together
/// before what is at `gap` now. `None` if that changes nothing.
pub fn rearranged(order: &[u32], moved: &HashSet<u32>, gap: usize) -> Option<Vec<u32>> {
    let stays =
        |range: Range<usize>| (order[range].iter().copied()).filter(|entry| !moved.contains(entry));
    let carried = order.iter().copied().filter(|entry| moved.contains(entry));
    let new: Vec<_> = stays(0..gap)
        .chain(carried)
        .chain(stays(gap..order.len()))
        .collect();
    (new != order).then_some(new)
}

/// `order` with `gone` back in it, each where it was `before`.
pub fn restored(order: &[u32], before: &[u32], gone: &HashSet<u32>) -> Vec<u32> {
    let there: HashSet<u32> = order.iter().copied().collect();
    let old: HashSet<u32> = before.iter().copied().collect();
    let new = order.iter().copied().filter(|entry| !old.contains(entry));
    let known =
        (before.iter().copied()).filter(|entry| there.contains(entry) || gone.contains(entry));
    new.chain(known).collect()
}

#[cfg(test)]
mod tests {
    use lapis_model::{Access, AlbumId, AlbumRef, ArtistId, ArtistRef, Artwork};

    use super::*;

    const DAY: i64 = 86_400_000;
    /// The fifteenth of June 2025, noon in UTC.
    const NEWEST: i64 = 1_749_988_800_000;

    fn song(id: u64, title: &str, seconds: u64) -> Arc<Song> {
        Arc::new(Song {
            id: SongId(id),
            title: title.into(),
            subtitle: None,
            artists: Arc::new([ArtistRef {
                id: Some(ArtistId(1)),
                name: "Someone".into(),
            }]),
            album: AlbumRef {
                id: Some(AlbumId(1)),
                name: "Something".into(),
                artwork: Artwork::None,
            },
            duration: std::time::Duration::from_secs(seconds),
            disc: 1,
            number: 1,
            released_at: None,
            in_cloud: false,
            loudness: None,
            access: Access::FREE,
        })
    }

    fn question(songs: Vec<Option<Arc<Song>>>, sorting: Option<Sorting>) -> Question {
        let entries: Arc<[Entry]> = (songs.iter().enumerate())
            .map(|(id, _)| Entry::new(Track::Song(SongId(id as u64))))
            .collect();
        Question {
            order: (0..entries.len() as u32).collect(),
            entries,
            songs,
            apart: 0,
            sorting,
            words: SharedString::default(),
            within: Vec::new(),
            headings: None,
        }
    }

    fn by(by: TrackColumn, from_end: bool) -> Option<Sorting> {
        Some(Sorting { by, from_end })
    }

    #[test]
    fn names_go_as_in_a_chinese_dictionary() {
        let titles = [
            "かなしみ",
            "10 Years",
            "banana",
            "张三",
            "한국",
            "2 Hearts",
            "Apple",
            "阿里",
            "!Bang",
            "北京",
        ];
        let songs = |id| (titles.iter().map(move |title| Some(song(id, title, 1)))).collect();
        let named = |from_end| {
            let answer = question(songs(0), by(TrackColumn::Title, from_end)).answer();
            let names: Vec<_> = answer.view.iter().map(|&it| titles[it as usize]).collect();
            names
        };
        let mut sorted = named(false);
        assert_eq!(
            sorted,
            [
                "!Bang",
                "2 Hearts",
                "10 Years",
                "阿里",
                "北京",
                "张三",
                "Apple",
                "banana",
                "한국",
                "かなしみ",
            ]
        );
        sorted.reverse();
        assert_eq!(named(true), sorted);
    }

    #[test]
    fn equal_rows_keep_their_order_and_unknown_ones_come_last_both_ways() {
        let songs = || {
            vec![
                None,
                Some(song(1, "a", 9)),
                Some(song(2, "b", 5)),
                Some(song(3, "c", 9)),
            ]
        };
        let view = |from_end| {
            question(songs(), by(TrackColumn::Duration, from_end))
                .answer()
                .view
        };
        assert_eq!(view(false), [2, 1, 3, 0]);
        assert_eq!(view(true), [1, 3, 2, 0]);
    }

    #[test]
    fn words_are_found_in_any_name_whatever_their_case() {
        let mut question = question(
            vec![Some(song(0, "Rain", 1)), None, Some(song(2, "Snow", 1))],
            None,
        );
        question.words = " rAI ".into();
        assert_eq!(question.answer().view, [0]);
        question.words = "someone".into();
        assert_eq!(question.answer().view, [0, 2]);
    }

    #[test]
    fn a_column_goes_from_the_start_then_from_the_end_then_not_at_all() {
        let once = Sorting::next(None, TrackColumn::Title);
        assert_eq!(once, by(TrackColumn::Title, false));
        let twice = Sorting::next(once, TrackColumn::Title);
        assert_eq!(twice, by(TrackColumn::Title, true));
        assert_eq!(Sorting::next(twice, TrackColumn::Title), None);
        assert_eq!(
            Sorting::next(twice, TrackColumn::Album),
            by(TrackColumn::Album, false)
        );
    }

    #[test]
    fn months_begin_where_the_dates_change() {
        let back: Vec<_> = (0..400).map(|row| Some(NEWEST - row * DAY)).collect();
        let places = months(&back);
        assert_eq!(places[0].row, 0);
        assert_eq!(places[0].label, text::month(2025, 6));
        assert_eq!(places[1].row, 15);
        assert_eq!(places[1].label, text::month(2025, 5));
        assert_eq!(places[6].group, "2024");
        let forth: Vec<_> = back.into_iter().rev().collect();
        let places = months(&forth);
        assert_eq!(places.last().unwrap().label, text::month(2025, 6));
        assert!(places.is_sorted_by_key(|place| place.row));
    }

    #[test]
    fn a_few_dates_out_of_line_do_not_matter_but_many_do() {
        let with = |every: i64| -> Vec<_> {
            let jump = |row: i64| if row % every == 7 { 300 } else { 0 };
            (0..400)
                .map(|row| Some(NEWEST - (row + jump(row)) * DAY))
                .collect()
        };
        assert_eq!(months(&with(400)).len(), months(&with(100)).len());
        assert!(months(&with(9)).is_empty());
        assert!(months(&vec![None; 400]).is_empty());
    }

    #[test]
    fn rows_are_put_between_others_and_back() {
        let moved = HashSet::from([1, 3]);
        assert_eq!(
            rearranged(&[0, 1, 2, 3, 4], &moved, 5),
            Some(vec![0, 2, 4, 1, 3])
        );
        assert_eq!(rearranged(&[0, 1, 2], &HashSet::from([1]), 2), None);
        // One came in and one more went since.
        assert_eq!(
            restored(&[9, 0, 4], &[0, 1, 2, 3, 4], &moved),
            [9, 0, 1, 3, 4]
        );
    }
}
