//! Sorting and filtering of a song list, and the labels shown next to its
//! scroll bar. All of it iterates over every song, so long lists are processed
//! on a background thread.

use std::collections::HashSet;
use std::ops::Range;
use std::sync::Arc;

use gpui::SharedString;
use icu_collator::options::CollatorOptions;
use icu_collator::preferences::CollationNumericOrdering;
use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};
use icu_locale_core::locale;
use lapis_find::Query;
use lapis_model::{
    Access, AlbumRef, DeviceKind, Episode, PodcastId, Song, SongId, Track, TrackEntry,
};
use lapis_ui::format::Calendar;
use lapis_ui::{Place, TrackColumn, Wording};

use crate::text::song_list as text;

/// Minimum number of rows for labels along the scroll bar.
pub const LONG: usize = 400;
/// Percentage of rows that must be in chronological order for month labels to
/// be useful. Lists from the service are not sorted exactly to the day.
const STEADY: usize = 95;

/// A row of a list, before sorting and filtering.
#[derive(Debug, Clone)]
pub struct Entry {
    pub track: Track,
    /// Set if the list came with its songs. Otherwise the song is looked up.
    pub song: Option<Arc<Song>>,
    /// When it was added or played, in milliseconds since 1970.
    pub at: Option<i64>,
    pub plays: Option<u32>,
    pub file: Option<File>,
    /// The number to show, if it is not the row number.
    pub number: Option<u32>,
    /// Set for episodes. Listening progress is not saved without it.
    pub podcast: Option<PodcastId>,
    /// Rows of a group are adjacent, and get a heading if the list
    /// [has headings](super::ListSpec::headings).
    pub group: u32,
    pub device: Option<DeviceKind>,
    /// Shown under the title: a line of the lyrics, and the byte ranges that
    /// match the search.
    pub line: Option<(Wording, Vec<Range<usize>>)>,
    /// How many places the song climbed on a chart. New songs have a higher
    /// value than any other.
    pub climbed: Option<i32>,
}

/// File details for lists of files.
#[derive(Debug, Clone, PartialEq)]
pub struct File {
    pub size: u64,
    pub format: SharedString,
    /// Sort position of the format.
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

/// Represents the episode as a song, using the fields both have.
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

/// The column the rows are sorted by, and whether the order is reversed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sorting {
    pub by: TrackColumn,
    pub from_end: bool,
}

impl Sorting {
    /// The sorting after a click on the header of `column`: first normal, then
    /// reversed, then the list's original order.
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

    /// Whether sorting requires the songs to be loaded.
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
    /// The original order of the list, as indices into `entries`.
    pub order: Arc<[u32]>,
    /// One per entry, `None` if the song is not loaded.
    pub songs: Vec<Option<Arc<Song>>>,
    pub sorting: Option<Sorting>,
    /// Keeps only songs that match this text by title, album or artists.
    pub words: SharedString,
    /// Keeps only songs that are in all of these sets.
    pub within: Vec<Arc<HashSet<SongId>>>,
    pub headings: Option<Headed>,
    /// Number of leading entries to skip because the page shows them elsewhere.
    pub apart: usize,
}

/// When a list shows headings between its rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Headed {
    /// While the list is not sorted or searched.
    Plain,
    /// While the rows are in chronological order, even during a search.
    ByTime,
}

/// Rows that share a heading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Group {
    pub group: u32,
    /// The first row of the group.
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
        let query = Query::new(&self.words);
        let mut view: Vec<u32> = (self.order.iter().copied().skip(self.apart))
            .filter(|&entry| self.is_within(entry) && self.says(entry, &query))
            .collect();
        if let Some(sorting) = self.sorting {
            self.sort(&mut view, sorting);
        }
        let places = self.places(&view);
        let groups = self.groups(&view, !query.is_empty());
        Answer {
            view,
            places,
            groups,
        }
    }

    fn groups(&self, view: &[u32], is_searched: bool) -> Vec<Group> {
        let has_them = match self.headings {
            None => false,
            Some(Headed::Plain) => self.sorting.is_none() && !is_searched,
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

    fn says(&self, entry: u32, query: &Query) -> bool {
        if query.is_empty() {
            return true;
        }
        self.songs[entry as usize]
            .as_ref()
            .is_some_and(|song| says(song, query))
    }

    /// Rows without a value for the sort column come last, and equal rows keep
    /// their order. Both also apply to the reversed order.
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
            // Newest first, because those are what users usually look for.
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

    /// The points where dragging the scroll bar snaps: months if the rows are
    /// in chronological order, first characters if they are sorted by name.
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

fn says(song: &Song, query: &Query) -> bool {
    let names = [
        Some(&song.title),
        song.subtitle.as_ref(),
        Some(&song.album.name),
    ];
    let artists = song.artists.iter().map(|artist| &artist.name);
    query.is_in(names.into_iter().flatten().chain(artists).map(|it| &**it))
}

/// Counts the search results in a list that is not on screen. Entries without
/// their song are not counted.
pub fn count_found(entries: &[Entry], words: &str) -> usize {
    let query = Query::new(words);
    let songs = entries.iter().filter_map(|entry| entry.song.as_ref());
    songs.filter(|song| says(song, &query)).count()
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

/// Sorts items by name.
pub fn sort_by_name<T>(items: &mut [T], name: impl Fn(&T) -> &str) {
    let names = Names::new();
    items.sort_by_cached_key(|item| names.key(name(item)));
}

/// Compares names in Chinese dictionary order: Chinese by pinyin before Latin
/// letters, 2 before 10, `a` like `A`.
struct Names(CollatorBorrowed<'static>);

impl Names {
    fn new() -> Self {
        let mut preferences = CollatorPreferences::from(&locale!("zh"));
        preferences.numeric_ordering = Some(CollationNumericOrdering::True);
        let collator = Collator::try_new(preferences, CollatorOptions::default());
        Self(collator.expect("collation data is compiled in"))
    }

    /// A sort key that compares like the name.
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

/// The first row of each month, if the rows are in chronological order in
/// either direction. A few rows that are out of order are ignored.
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
                // Rows before the first match belong to its month as well.
                row: if places.is_empty() { 0 } else { row },
                label: text::month(year, month as u32).into(),
                group: year.to_string().into(),
            });
        }
    }
    places
}

/// The indices of the longest non-decreasing subsequence.
fn longest_rise(values: impl ExactSizeIterator<Item = i64>) -> Vec<usize> {
    let mut before = Vec::with_capacity(values.len());
    // For each length, the smallest value a subsequence can end with, and its
    // index.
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

/// `order` with the `moved` entries placed together at `gap`, counted in rows
/// of the current order. `None` if that changes nothing.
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

/// `order` with the `gone` entries restored to their positions in `before`.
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
    use super::*;

    #[test]
    fn names_go_as_in_a_chinese_dictionary() {
        let mut names = ["10 Years", "banana", "张三", "2 Hearts", "Apple", "阿里"];
        sort_by_name(&mut names, |name| name);
        assert_eq!(
            names,
            ["2 Hearts", "10 Years", "阿里", "张三", "Apple", "banana"]
        );
    }

    #[test]
    fn equal_rows_keep_their_order_and_unknown_ones_come_last_both_ways() {
        let keys = [None, Some(9), Some(5), Some(9)];
        let sorted = |from_end| {
            let mut view = vec![0, 1, 2, 3];
            sort_by_key(&mut view, from_end, |entry| keys[entry as usize]);
            view
        };
        assert_eq!(sorted(false), [2, 1, 3, 0]);
        assert_eq!(sorted(true), [1, 3, 2, 0]);
    }

    #[test]
    fn a_few_dates_out_of_line_do_not_matter_but_many_do() {
        const DAY: i64 = 86_400_000;
        /// 15 June 2025, 12:00 UTC.
        const NEWEST: i64 = 1_749_988_800_000;
        let with = |every: i64| -> Vec<_> {
            let jump = |row: i64| if row % every == 7 { 300 } else { 0 };
            (0..400)
                .map(|row| Some(NEWEST - (row + jump(row)) * DAY))
                .collect()
        };
        assert_eq!(months(&with(100)).len(), 14);
        assert!(months(&with(9)).is_empty());
    }

    #[test]
    fn rows_are_put_between_others_and_back() {
        let moved = HashSet::from([1, 3]);
        assert_eq!(
            rearranged(&[0, 1, 2, 3, 4], &moved, 5),
            Some(vec![0, 2, 4, 1, 3])
        );
        assert_eq!(rearranged(&[0, 1, 2], &HashSet::from([1]), 2), None);
        // Since then, one entry was added and another one removed.
        assert_eq!(
            restored(&[9, 0, 4], &[0, 1, 2, 3, 4], &moved),
            [9, 0, 1, 3, 4]
        );
    }
}
