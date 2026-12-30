//! The song list used by every page: row content, sorting, searching,
//! selection, playback and keyboard navigation. A page describes its list with
//! a [`ListSpec`], puts the list into its frame, and passes the frame the
//! list's [`guide`](SongList::guide) and the overlays from
//! [`above`](SongList::above).

mod batch;
mod drag;
mod hold;
mod keys;
mod kind;
mod order;
mod row;

#[cfg(feature = "devtools")]
pub use self::keys::report;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, IntoElement, Pixels, Render, SharedString,
    Subscription, Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_base::Easing;
use lapis_model::{ArtistId, PlayMode, Playability, Song, SongId, Track};
use lapis_player::queue::{Candidate, Source};
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, Headings, IconName, InputState, ListGuide, MenuItem, Message, PageRoom,
    PageScroll, Picked, Place, Spinner, Toast, TrackColumn, TrackRow, TrackTable, metrics, motion,
    toast,
};

use self::drag::Drag;
use self::hold::Hold;
pub use self::keys::{arrived, come_back, enter, is_elsewhere};
pub use self::kind::{BatchAct, Drawn, Kind, Start};
use self::order::{Answer, Question};
pub use self::order::{Entry, File, Group, Headed, Sorting, count_found, sort_by_name};
use crate::data::artwork;
use crate::data::own_files::blocked;
use crate::data::stock::Known;
use crate::playing::playback::Turned;
use crate::search;
use crate::services::services;
use crate::shell::navigator;
use crate::text::{common, song_list as text};
use crate::things::song_actions::{Noun, Pick};
use crate::words;

/// With more songs than this, even a narrow list has the "added" column.
const MANY: usize = 200;
/// Lists at least this wide always have the "added" column.
const WIDE: f32 = 1060.;
/// Lists up to this length load all their songs at once, so that the total
/// duration is known and sorting does not have to wait.
const SHORT: usize = 1_000;
/// Songs per request when loading those that are not on screen, and the number
/// of parallel requests.
const LOT: usize = 500;
const LANES: usize = 2;
/// Lists up to this length are sorted while the click is handled, so that the
/// result shows in the next frame.
const AT_ONCE: usize = 600;
/// How long removed rows take to fade out, and how long the others take to
/// close the gap.
const FADE: Duration = Duration::from_millis(160);
const SLIDE: Duration = Duration::from_millis(300);
/// The longest slide, in rows. Movement from farther away would not be visible.
const FARTHEST: f32 = 12.;
/// How long the loading status line takes to fade out.
const STATUS_GOES: Duration = Duration::from_millis(200);
/// Covers are requested this many rows ahead.
const AHEAD: usize = 6;
/// The height of a group heading.
const HEADING: f32 = 44.;

pub type Columns = Rc<dyn Fn(Pixels, usize) -> Vec<TrackColumn>>;
type TakeOut = Rc<dyn Fn(WeakEntity<SongList>, Rc<Gone>, &mut App)>;
type Ordered = Rc<dyn Fn(WeakEntity<SongList>, Moved, &mut App)>;
type Ask = Rc<dyn Fn(Vec<Pick>, &mut App)>;
type DrawHeading = Rc<dyn Fn(Group, &mut Window, &mut App) -> AnyElement>;
type PlayFrom = Rc<dyn Fn(usize, &mut App)>;
type NearEnd = Rc<dyn Fn(&mut App)>;
type Dress = Rc<dyn Fn(TrackRow, Track, &mut App) -> TrackRow>;
type Also = Rc<dyn Fn(&[Pick], &mut App) -> Option<MenuItem>>;
type Wording = fn(&Calendar, i64) -> String;

/// Page-specific settings of a list.
#[derive(Clone)]
pub struct ListSpec {
    /// The playback source reported to the player.
    pub source: Source,
    /// The columns for a given width and number of songs, in display order.
    /// Columns that do not fit are left out automatically.
    pub columns: Columns,
    /// Replacement names for some of the columns.
    pub labels: Vec<(TrackColumn, SharedString)>,
    /// The action that removes songs from this list.
    pub taking_out: Option<TakingOut>,
    /// Called after rows were dragged. Rows cannot be dragged without it.
    pub on_order: Option<Ordered>,
    /// For rows that are not just catalog songs.
    pub kind: Option<Rc<dyn Kind>>,
    /// The actions on the batch bar, apart from removing rows.
    pub batch: Vec<BatchAct>,
    /// Whether the rows are songs or episodes.
    pub noun: Noun,
    /// Shows each row as a single line.
    pub dense: bool,
    /// Hides the column headers.
    pub headless: bool,
    /// Clicking a column header sorts the rows.
    pub sortable: bool,
    /// Hides the price marks, because the page already shows that information.
    pub free: bool,
    /// The main artists of the list. If set, rows only name other artists, in
    /// the [guests column](TrackColumn::Guests).
    pub hosts: Option<Rc<[ArtistId]>>,
    /// Draws the heading before each group of rows.
    pub headings: Option<(Headed, DrawHeading)>,
    /// Formats the time of an entry.
    pub time: Wording,
    /// Number of leading songs that the page shows elsewhere. Applies only
    /// while the list is not sorted, filtered or in selection mode.
    pub apart: usize,
    /// Customizes a row before the controls common to all lists are added.
    pub dress: Option<Dress>,
    /// An additional item in the menu for one or more rows.
    pub also: Option<Also>,
    /// Replaces playback from a row, for a list that is only the beginning of a
    /// longer one.
    pub play_from: Option<PlayFrom>,
    /// The highest play count in the list, used to scale the bars of the
    /// [`Times`](TrackColumn::Times) column.
    pub most_plays: Option<u32>,
    /// Called when the user is about to reach the last rows, for a list that
    /// loads in pages.
    pub near_end: Option<NearEnd>,
}

impl ListSpec {
    /// A list with the columns of a playlist and no way to edit it.
    pub fn new(source: Source) -> Self {
        Self {
            source,
            columns: Rc::new(|width, count| {
                use TrackColumn::*;
                let mut columns = vec![Index, Cover, Title, Album, Like];
                if count > MANY || width >= px(WIDE) {
                    columns.push(Added);
                }
                columns.push(Duration);
                columns
            }),
            labels: Vec::new(),
            taking_out: None,
            on_order: None,
            kind: None,
            batch: vec![
                BatchAct::Play,
                BatchAct::Next,
                BatchAct::Keep,
                BatchAct::Download,
            ],
            noun: Noun::Songs,
            dense: false,
            headless: false,
            sortable: true,
            free: false,
            hosts: None,
            headings: None,
            time: Calendar::ago,
            apart: 0,
            dress: None,
            also: None,
            play_from: None,
            most_plays: None,
            near_end: None,
        }
    }
}

#[derive(Clone)]
pub struct TakingOut {
    pub icon: IconName,
    /// The label in the menu of a row, and the shorter one on the batch bar.
    pub label: &'static str,
    pub short: &'static str,
    /// Whether it only undoes something, so that it need not stand out.
    pub is_harmless: bool,
    pub run: TakingOutRun,
}

#[derive(Clone)]
pub enum TakingOutRun {
    /// Called when the rows start to fade out. It has to update the source of
    /// the list, and to [restore the rows](SongList::put_back) if that fails.
    AtOnce(TakeOut),
    /// Called with the songs to remove. The rows stay until the list is
    /// [renewed](SongList::renew) without them.
    Asks(Ask),
}

/// Rows that were removed from a list.
pub struct Gone {
    /// The [version](SongList::version) of the list they were removed from.
    version: usize,
    entries: HashSet<u32>,
    /// All rows in their order before the removal.
    before: Arc<[u32]>,
    /// The removed songs.
    pub songs: Vec<SongId>,
    /// All songs before the removal.
    pub all: Vec<SongId>,
    /// The title of the first removed song, if it is loaded.
    pub title: Option<SharedString>,
}

/// Rows that were moved by dragging.
pub struct Moved {
    /// The [version](SongList::version) of the list.
    version: usize,
    before: Arc<[u32]>,
    /// All songs in their new order, and in the previous one.
    pub songs: Vec<SongId>,
    pub back: Vec<SongId>,
}

impl Gone {
    /// Whether the list still exists and has not been reloaded since. Otherwise
    /// it has to be reloaded again to show later changes.
    pub fn fits(&self, list: &WeakEntity<SongList>, cx: &App) -> bool {
        is_version(list, self.version, cx)
    }

    /// Songs from a list that is no longer there.
    #[cfg(all(test, feature = "devtools"))]
    pub fn elsewhere(songs: Vec<SongId>, all: Vec<SongId>) -> Self {
        Self {
            version: 0,
            entries: HashSet::new(),
            before: Arc::default(),
            songs,
            all,
            title: None,
        }
    }
}

impl Moved {
    /// Like [`Gone::fits`].
    pub fn fits(&self, list: &WeakEntity<SongList>, cx: &App) -> bool {
        is_version(list, self.version, cx)
    }
}

fn is_version(list: &WeakEntity<SongList>, version: usize, cx: &App) -> bool {
    let is_same = list.read_with(cx, |list, _| list.version == version);
    is_same.unwrap_or(false)
}

/// Loading state and totals of the songs in a list.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Knowledge {
    /// Songs that are not loaded yet and have not failed to load.
    pub missing: usize,
    /// Songs that failed to load.
    pub failed: usize,
    /// Total duration of the loaded songs.
    pub length: Duration,
    /// Songs that cannot be played.
    pub blocked: usize,
}

/// Animation of rows moving to new positions.
struct Slide {
    since: Instant,
    /// The initial offset of each row from its new position, in rows.
    from: Vec<f32>,
}

/// Animation of a row whose song is being replaced.
struct Exchange {
    entry: u32,
    since: Instant,
    /// The old song has faded out, and the new one is fading in.
    is_new: bool,
    _then: Task<()>,
}

/// How long the old song takes to fade out, and the new one to fade in.
const GIVE_WAY: Duration = Duration::from_millis(120);
const TAKE_PLACE: Duration = Duration::from_millis(360);

struct Leaving {
    entries: HashSet<u32>,
    since: Instant,
    then: Task<()>,
}

pub struct SongList {
    entries: Arc<[Entry]>,
    /// Counts how often the list was reloaded. The numbers of the entries are only
    /// valid for one version.
    version: usize,
    at: HashMap<Track, u32>,
    /// The original order of the list, without removed entries.
    order: Arc<[u32]>,
    /// The entries after sorting and filtering, and the row of each entry.
    view: Rc<[u32]>,
    rows: Vec<u32>,
    places: Rc<[Place]>,
    groups: Rc<[Group]>,
    sorting: Option<Sorting>,
    words: SharedString,
    within: Vec<Arc<HashSet<SongId>>>,
    is_apart: bool,
    spec: ListSpec,
    scroll: PageScroll,

    known: Knowledge,
    /// The expected number of songs, while the list itself is still loading.
    awaited: Option<usize>,
    /// Requests for the songs that are not on screen.
    filling: Vec<Task<()>>,
    /// Newly loaded songs may change the order or the search results.
    is_stale: bool,
    arranging: Option<Task<()>>,
    status: Option<(Status, Option<Instant>)>,

    picked: HashSet<u32>,
    /// Selection mode: the rows have checkboxes.
    is_picking: bool,
    /// The count on the batch bar, kept while the bar animates out.
    batched: usize,
    /// The batch bar on screen belongs to this list.
    has_bar: bool,
    /// The start of a range selection, and the row with the keyboard cursor.
    anchor: Option<u32>,
    cursor: Option<u32>,
    /// The cursor was moved with the keyboard, not by a click.
    is_steered: bool,
    /// The cursor was on a selected song when the user left the page.
    returns: bool,
    /// Take the focus the next time the list is drawn.
    takes_focus: bool,
    leaving: Option<Leaving>,
    /// The row whose song is being replaced, or was replaced last.
    exchange: Option<Exchange>,
    /// The new entries, applied once the removed rows have faded out.
    coming: Option<(Arc<[Entry]>, Task<()>)>,
    /// An entry to keep at its position on screen, and the row it was in.
    held: Option<(u32, usize)>,
    slide: Option<Slide>,
    /// The track to scroll to once the rows are arranged.
    sought: Option<Track>,
    drag: Option<Drag>,
    hold: Option<Hold>,
    /// The click that is about to arrive ends a preview.
    ignores_click: bool,
    focus: FocusHandle,
    /// The page currently shows this list, and not another tab.
    is_shown: bool,
    following: Option<Subscription>,
    _watching: [Subscription; 5],
}

/// The status line above the rows about songs that are not loaded.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Status {
    Fetching { known: usize, all: usize },
    Failed(usize),
}

/// How rows get to their new positions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moves {
    Jump,
    Slide,
}

const NOWHERE: u32 = u32::MAX;

fn index(entries: &[Entry]) -> HashMap<Track, u32> {
    let numbered = entries.iter().zip(0..);
    numbered.map(|(entry, at)| (entry.track, at)).collect()
}

impl SongList {
    pub fn new(
        entries: Arc<[Entry]>,
        spec: ListSpec,
        scroll: PageScroll,
        cx: &mut Context<Self>,
    ) -> Self {
        let (songs, library, playback, own_files) = {
            let services = services(cx);
            (
                services.songs.clone(),
                services.library.clone(),
                services.playback.clone(),
                services.own_files.clone(),
            )
        };
        let mut this = Self {
            at: index(&entries),
            order: (0..entries.len() as u32).collect(),
            entries,
            version: 0,
            view: Rc::new([]),
            rows: Vec::new(),
            places: Rc::new([]),
            groups: Rc::new([]),
            sorting: None,
            words: SharedString::default(),
            within: Vec::new(),
            is_apart: false,
            spec,
            scroll,
            known: Knowledge::default(),
            awaited: None,
            filling: Vec::new(),
            is_stale: false,
            arranging: None,
            status: None,
            picked: HashSet::new(),
            is_picking: false,
            batched: 0,
            has_bar: false,
            anchor: None,
            cursor: None,
            is_steered: false,
            returns: false,
            takes_focus: false,
            leaving: None,
            exchange: None,
            coming: None,
            held: None,
            slide: None,
            sought: None,
            drag: None,
            hold: None,
            ignores_click: false,
            focus: cx.focus_handle().tab_stop(true),
            is_shown: true,
            following: None,
            _watching: [
                cx.observe(&songs, |this, _, cx| this.songs_came(cx)),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&own_files, |this, _, cx| {
                    this.count(cx);
                    cx.notify();
                }),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                cx.on_release(|this, cx| {
                    if this.has_bar {
                        PageRoom::update(cx, |room| room.batch = false);
                    }
                    if let Some(drag) = &this.drag {
                        drag::rest_sidebar(drag, cx);
                    }
                }),
            ],
        };
        keys::listen(cx);
        this.count(cx);
        this.arrange(Moves::Jump, cx);
        if this.order.len() <= SHORT {
            this.fill(cx);
        }
        this
    }

    /// Replaces the rows after the list was reloaded. Keeps the sorting, the
    /// search and the selection.
    pub fn replace(&mut self, entries: Arc<[Entry]>, cx: &mut Context<Self>) {
        let at = index(&entries);
        let moved = |old: &u32| at.get(&self.entries[*old as usize].track).copied();
        self.picked = self.picked.iter().filter_map(moved).collect();
        self.anchor = self.anchor.as_ref().and_then(moved);
        self.cursor = self.cursor.as_ref().and_then(moved);
        (self.leaving, self.slide) = (None, None);
        self.end_drag(cx);
        self.silence(cx);
        self.order = (0..entries.len() as u32).collect();
        self.entries = entries;
        self.version += 1;
        self.at = at;
        self.picks_changed(cx);
        self.count(cx);
        self.arrange(Moves::Jump, cx);
        if self.order.len() <= SHORT || self.needs_songs() {
            self.fill(cx);
        }
    }

    /// Replaces the rows of a list that also changes from outside. With
    /// [`Moves::Slide`], removed rows fade out first. While the top of the list
    /// is scrolled out of view, the visible rows keep their position.
    pub fn renew(&mut self, entries: Arc<[Entry]>, moves: Moves, cx: &mut Context<Self>) {
        if let Some((coming, _)) = &mut self.coming {
            *coming = entries;
            return;
        }
        let at = index(&entries);
        let goes = |entry: &u32| !at.contains_key(&self.entries[*entry as usize].track);
        let going: HashSet<u32> = if moves == Moves::Slide {
            self.view.iter().copied().filter(goes).collect()
        } else {
            HashSet::new()
        };
        if going.is_empty() {
            return self.take_in(entries, at, moves, cx);
        }
        self.leaving = Some(Leaving {
            entries: going,
            since: Instant::now(),
            then: Task::ready(()),
        });
        let faded = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = this.update(cx, |this, cx| {
                if let Some((entries, task)) = this.coming.take() {
                    // This is the running task. Dropping it would cancel it.
                    task.detach();
                    let at = index(&entries);
                    this.take_in(entries, at, Moves::Slide, cx);
                }
            });
        });
        self.coming = Some((entries, faded));
        cx.notify();
    }

    fn take_in(
        &mut self,
        entries: Arc<[Entry]>,
        at: HashMap<Track, u32>,
        moves: Moves,
        cx: &mut Context<Self>,
    ) {
        let moved = |old: &u32| at.get(&self.entries[*old as usize].track).copied();
        let picked: HashSet<u32> = self.picked.iter().filter_map(moved).collect();
        // Leave selection mode if all selected rows are gone.
        self.is_picking &= self.picked.is_empty() || !picked.is_empty();
        let anchor = self.anchor.as_ref().and_then(moved);
        let cursor = self.cursor.as_ref().and_then(moved);
        let first = self
            .scroll
            .first_row()
            .filter(|_| !self.scroll.is_dragged());
        let held = first.and_then(|first| {
            let rows = self.view.iter().enumerate().skip(first);
            rows.filter_map(|(row, entry)| Some((moved(entry)?, row)))
                .next()
        });
        let mut rows = vec![NOWHERE; entries.len()];
        for (old, &row) in (0..).zip(&self.rows) {
            if let Some(new) = moved(&old) {
                rows[new as usize] = row;
            }
        }
        let grows = entries.len() >= self.entries.len()
            && (self.entries.iter().zip(&*entries)).all(|(old, new)| old.track == new.track);
        // Show the old rows until the new ones are sorted.
        self.view = self.view.iter().filter_map(moved).collect();
        (self.picked, self.anchor, self.cursor) = (picked, anchor, cursor);
        (self.leaving, self.slide) = (None, None);
        // New rows at the end do not disturb a drag or a preview.
        if !grows {
            self.end_drag(cx);
            self.silence(cx);
        }
        self.rows = rows;
        self.held = held;
        self.order = (0..entries.len() as u32).collect();
        self.entries = entries;
        self.version += 1;
        self.at = at;
        self.picks_changed(cx);
        self.count(cx);
        self.arrange_soon(moves, cx);
    }

    /// Sets the expected number of songs while the list itself is still
    /// loading, or `None` once it is complete.
    pub fn await_more(&mut self, awaited: Option<usize>, cx: &mut Context<Self>) {
        self.awaited = awaited;
        self.refresh_status();
        cx.notify();
    }

    // Contents.

    /// Whether the rows are sorted or filtered by a search.
    pub fn is_arranged(&self) -> bool {
        self.sorting.is_some() || !self.words.trim().is_empty()
    }

    /// The number of songs, including those hidden by a filter.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether the list was given exactly these tracks, in this order.
    pub fn is_of(&self, tracks: impl IntoIterator<Item = Track>) -> bool {
        self.entries.iter().map(|entry| entry.track).eq(tracks)
    }

    /// Whether the list is empty and no removed row is still fading out.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.leaving.is_none()
    }

    /// The number of rows after filtering, on screen or not.
    pub fn found(&self) -> usize {
        self.view.len()
    }

    pub fn known(&self) -> Knowledge {
        self.known
    }

    /// The loaded songs, in the list's original order.
    pub fn songs<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a Arc<Song>> {
        self.order.iter().filter_map(|&entry| self.song(entry, cx))
    }

    pub fn ids(&self) -> Vec<SongId> {
        self.ids_of(&self.order)
    }

    fn ids_of(&self, entries: &[u32]) -> Vec<SongId> {
        let id = |&entry: &u32| match self.entries[entry as usize].track {
            Track::Song(id) => Some(id),
            Track::Episode(_) | Track::File(_) => None,
        };
        entries.iter().filter_map(id).collect()
    }

    fn song<'a>(&'a self, entry: u32, cx: &'a App) -> Option<&'a Arc<Song>> {
        let entry = &self.entries[entry as usize];
        if self.spec.kind.is_none()
            && let Track::Song(id) = entry.track
            && let Some(song) = services(cx).songs.read(cx).song(id)
        {
            return Some(song);
        }
        entry.song.as_ref()
    }

    /// The song of a row in the catalog, if it is there.
    fn catalog_id(&self, entry: u32, cx: &App) -> Option<SongId> {
        match self.entries[entry as usize].track {
            Track::Song(id) => Some(id),
            Track::File(_) => {
                let id = self.song(entry, cx)?.id;
                (id != SongId(0)).then_some(id)
            }
            Track::Episode(_) => None,
        }
    }

    fn count(&mut self, cx: &App) {
        let songs = services(cx).songs.read(cx);
        let mut known = Knowledge::default();
        for &entry in &*self.order {
            let entry = &self.entries[entry as usize];
            let looked_up = match entry.track {
                Track::Song(id) if self.spec.kind.is_none() => songs.get(id),
                _ => None,
            };
            let song = match (looked_up, &entry.song) {
                (Some(Known::Here(song)), _) | (_, Some(song)) => song,
                (Some(Known::Gone), _) => {
                    let file = services(cx).engine.file_of(entry.track);
                    known.blocked += usize::from(file.is_none());
                    continue;
                }
                (Some(Known::Failed), _) => {
                    known.failed += 1;
                    continue;
                }
                (None, _) => {
                    known.missing += 1;
                    continue;
                }
            };
            known.length += song.duration;
            known.blocked += usize::from(blocked(entry.track, song, cx).is_some());
        }
        self.known = known;
    }

    // Loading songs.

    /// Requests every song that is not loaded yet, a few hundred at a time.
    pub fn fill(&mut self, cx: &mut Context<Self>) {
        self.filling.retain(|lane| !lane.is_ready());
        while self.known.missing > 0 && self.filling.len() < LANES {
            let lane = cx.spawn(async move |this, cx| {
                while let Ok(Some(asked)) = this.update(cx, Self::ask_for_more) {
                    asked.await;
                }
            });
            self.filling.push(lane);
        }
    }

    fn ask_for_more(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        let songs = services(cx).songs.clone();
        let ids: Vec<SongId> = {
            let songs = songs.read(cx);
            let ids =
                self.order
                    .iter()
                    .filter_map(|&entry| match self.entries[entry as usize].track {
                        Track::Song(id) if songs.is_missing(id) => Some(id),
                        _ => None,
                    });
            ids.take(LOT).collect()
        };
        if ids.is_empty() {
            return None;
        }
        Some(songs.update(cx, |songs, cx| songs.fetch(ids, cx)))
    }

    /// Tries again to load the songs that failed.
    pub fn retry(&mut self, cx: &mut Context<Self>) {
        let songs = services(cx).songs.clone();
        songs.update(cx, |songs, cx| songs.retry(cx));
        self.count(cx);
        self.fill(cx);
        self.refresh_status();
        cx.notify();
    }

    fn songs_came(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.known.missing == 0 && self.known.failed == 0 {
            return;
        }
        let before = self.known;
        self.count(cx);
        if self.known == before {
            return;
        }
        // A search shows more results as songs load. Sorted rows would jump
        // around, so sorting waits until all songs are loaded.
        if !self.words.is_empty() || (self.needs_songs() && self.known.missing == 0) {
            self.is_stale = true;
        }
        self.refresh_status();
    }

    /// Whether sorting or searching depends on songs that may not be loaded.
    fn needs_songs(&self) -> bool {
        !self.words.is_empty() || self.sorting.is_some_and(Sorting::needs_songs)
    }

    fn refresh_status(&mut self) {
        let status = if !self.needs_songs() {
            None
        } else if let Some(all) = self.awaited {
            let known = self.order.len();
            Some(Status::Fetching { known, all })
        } else if self.known.missing > 0 {
            let all = self.order.len();
            let known = all - self.known.missing - self.known.failed;
            Some(Status::Fetching { known, all })
        } else if self.known.failed > 0 {
            Some(Status::Failed(self.known.failed))
        } else {
            None
        };
        match (status, &mut self.status) {
            (Some(status), _) => self.status = Some((status, None)),
            (None, Some((_, going @ None))) => *going = Some(Instant::now()),
            (None, _) => {}
        }
    }

    // Sorting and filtering.

    /// Handles a click on a column header.
    pub fn sort_by(&mut self, column: TrackColumn, cx: &mut Context<Self>) {
        self.sorting = Sorting::next(self.sorting, column);
        self.look_again(cx);
    }

    /// Sets the sorting, for a page that has its own sort control.
    pub fn put_in_order(&mut self, sorting: Option<Sorting>, cx: &mut Context<Self>) {
        if self.sorting != sorting {
            self.sorting = sorting;
            self.look_again(cx);
        }
    }

    /// Shows only songs that match `words` by title, album or artists.
    pub fn look_for(&mut self, words: SharedString, cx: &mut Context<Self>) {
        if words != self.words {
            self.words = words;
            self.look_again(cx);
        }
    }

    /// Searches for the text of an input field, now and whenever it changes.
    pub fn follow(&mut self, find: &Entity<InputState>, cx: &mut Context<Self>) {
        cx.observe(find, |this, find, cx| {
            if let Some(words) = search::typed(find.read(cx)) {
                this.look_for(words, cx);
            }
        })
        .detach();
        self.look_for(find.read(cx).value(), cx);
    }

    /// Shows only songs that are in all of these sets.
    pub fn keep_within(&mut self, within: Vec<Arc<HashSet<SongId>>>, cx: &mut Context<Self>) {
        self.within = within;
        self.look_again(cx);
    }

    fn look_again(&mut self, cx: &mut Context<Self>) {
        self.arrange_soon(Moves::Jump, cx);
        if self.needs_songs() {
            self.fill(cx);
        }
        self.refresh_status();
        cx.notify();
    }

    /// Whether the list is not sorted or filtered, so that rows can be
    /// reordered by dragging.
    fn is_plain(&self) -> bool {
        self.sorting.is_none() && self.words.trim().is_empty() && self.within.is_empty()
    }

    /// Whether the first songs are [shown elsewhere](ListSpec::apart).
    pub fn is_apart(&self) -> bool {
        self.is_apart
    }

    /// The entries to play when the list is played: the visible rows, plus the
    /// songs the page shows elsewhere.
    fn playable(&self) -> &[u32] {
        if self.is_apart {
            &self.order
        } else {
            &self.view
        }
    }

    /// Updates the rows immediately, even if that blocks the interface. Long
    /// lists still use the background if sorting or searching needs the songs.
    fn arrange(&mut self, moves: Moves, cx: &mut Context<Self>) {
        let is_quick = !self.needs_songs();
        self.work_out(moves, is_quick, cx);
    }

    /// Updates the rows, in the background if the list is long.
    fn arrange_soon(&mut self, moves: Moves, cx: &mut Context<Self>) {
        self.work_out(moves, false, cx);
    }

    fn work_out(&mut self, moves: Moves, at_once: bool, cx: &mut Context<Self>) {
        self.is_stale = false;
        self.is_apart = self.spec.apart > 0 && self.is_plain() && !self.is_picking;
        let count = self.order.len();
        let question = Question {
            entries: self.entries.clone(),
            order: self.order.clone(),
            songs: if self.needs_songs() {
                (0..self.entries.len() as u32)
                    .map(|entry| self.song(entry, cx).cloned())
                    .collect()
            } else {
                Vec::new()
            },
            sorting: self.sorting,
            words: self.words.clone(),
            within: self.within.clone(),
            headings: self.spec.headings.as_ref().map(|(headed, _)| *headed),
            apart: if self.is_apart { self.spec.apart } else { 0 },
        };
        if at_once || count <= AT_ONCE {
            self.arranging = None;
            let answer = question.answer();
            self.arranged(answer, moves, cx);
            return;
        }
        let work = cx.background_spawn(async move { question.answer() });
        self.arranging = Some(cx.spawn(async move |this, cx| {
            let answer = work.await;
            let _ = this.update(cx, |this, cx| this.arranged(answer, moves, cx));
        }));
    }

    fn arranged(&mut self, answer: Answer, moves: Moves, cx: &mut Context<Self>) {
        let mut rows = vec![NOWHERE; self.entries.len()];
        for (&entry, row) in answer.view.iter().zip(0..) {
            rows[entry as usize] = row;
        }
        // Rows inserted above the held row shift the page.
        let shift = (self.held.take())
            .filter(|(entry, _)| rows[*entry as usize] != NOWHERE)
            .map_or(0., |(entry, row)| rows[entry as usize] as f32 - row as f32);
        if shift != 0. {
            self.scroll.shift_rows(shift);
        }
        self.slide = (moves == Moves::Slide).then(|| {
            let came = |(&entry, row): (&u32, usize)| {
                let old = self.rows.get(entry as usize).copied().unwrap_or(NOWHERE);
                if old == NOWHERE {
                    return 0.;
                }
                (old as f32 + shift - row as f32).clamp(-FARTHEST, FARTHEST)
            };
            Slide {
                since: Instant::now(),
                from: answer.view.iter().zip(0..).map(came).collect(),
            }
        });
        self.rows = rows;
        self.view = answer.view.into();
        self.places = answer.places.into();
        self.groups = answer.groups.into();
        if let Some(track) = self.sought.take()
            && let Some(row) = self.row_with(track)
        {
            // The page still has the height of the previous rows.
            self.scroll.jump(px(0.));
            self.scroll.reveal_row(row);
        }
        cx.notify();
    }

    fn row_of(&self, entry: u32) -> Option<usize> {
        let row = *self.rows.get(entry as usize)?;
        (row != NOWHERE).then_some(row as usize)
    }

    // Removing, restoring and moving rows.

    /// Runs the list's removal action on some of its rows.
    fn take_out(&mut self, entries: HashSet<u32>, cx: &mut Context<Self>) {
        // Removed rows stay on screen while they fade out, and the cursor may
        // still be on one of them.
        let stay: HashSet<u32> = self.order.iter().copied().collect();
        let out: Vec<u32> = (self.view.iter().copied())
            .filter(|entry| entries.contains(entry) && stay.contains(entry))
            .collect();
        let Some(taking_out) = self.spec.taking_out.clone().filter(|_| !out.is_empty()) else {
            return;
        };
        let run = match taking_out.run {
            TakingOutRun::AtOnce(run) => run,
            TakingOutRun::Asks(ask) => {
                let entries = out.iter().copied().collect();
                let picks = self.picks_of(&entries, cx).collect();
                return cx.defer(move |cx| ask(picks, cx));
            }
        };
        let gone = self.fade_out(&out, cx);
        let this = cx.entity().downgrade();
        // Deferred because the callback reads this list.
        cx.defer(move |cx| run(this, gone, cx));
    }

    /// Removes rows from the list. They are in the order they have on screen.
    fn fade_out(&mut self, out: &[u32], cx: &mut Context<Self>) -> Rc<Gone> {
        let entries: HashSet<u32> = out.iter().copied().collect();
        let before = self.order.clone();
        let title = out.first().and_then(|&entry| self.song(entry, cx));
        let gone = Rc::new(Gone {
            version: self.version,
            title: title.map(|song| song.title.clone().into()),
            songs: self.ids_of(out),
            all: self.ids_of(&before),
            entries,
            before,
        });
        let stays = |entry: &u32| !gone.entries.contains(entry);
        self.order = self.order.iter().copied().filter(stays).collect();
        self.picked.clear();
        self.is_picking = false;
        self.picks_changed(cx);
        self.count(cx);
        let then = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FADE).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(leaving) = this.leaving.take() {
                    leaving.then.detach();
                }
                this.arrange(Moves::Slide, cx);
            });
        });
        let mut leaving = gone.entries.clone();
        if let Some(last) = self.leaving.take() {
            leaving.extend(last.entries);
        }
        self.leaving = Some(Leaving {
            entries: leaving,
            since: Instant::now(),
            then,
        });
        cx.notify();
        gone
    }

    /// Replaces the entry of a track. The row keeps its position.
    pub fn exchange(&mut self, old: Track, new: Entry, cx: &mut Context<Self>) {
        let Some(&entry) = self.at.get(&old) else {
            return;
        };
        let then = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(motion::paced(GIVE_WAY))
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut entries = this.entries.to_vec();
                entries[entry as usize] = new;
                this.entries = entries.into();
                this.at = index(&this.entries);
                if let Some(exchange) = &mut this.exchange {
                    (exchange.is_new, exchange.since) = (true, Instant::now());
                }
                this.count(cx);
                this.arrange(Moves::Jump, cx);
                cx.notify();
            });
        });
        self.exchange = Some(Exchange {
            entry,
            since: Instant::now(),
            is_new: false,
            _then: then,
        });
        cx.notify();
    }

    /// Restores removed rows to their previous positions, if they still
    /// [fit](Gone::fits).
    pub fn put_back(&mut self, gone: &Gone, cx: &mut Context<Self>) {
        if gone.version != self.version {
            return;
        }
        self.leaving = None;
        self.order = order::restored(&self.order, &gone.before, &gone.entries).into();
        self.count(cx);
        self.arrange(Moves::Slide, cx);
        cx.notify();
    }

    /// Reverts a move by dragging, if it still [fits](Moved::fits).
    pub fn move_back(&mut self, moved: &Moved, cx: &mut Context<Self>) {
        if moved.version != self.version {
            return;
        }
        let none = HashSet::new();
        self.order = order::restored(&self.order, &moved.before, &none).into();
        self.arrange(Moves::Slide, cx);
    }

    fn drop_at(&mut self, entries: &HashSet<u32>, gap: usize, cx: &mut Context<Self>) {
        let Some(on_order) = self.spec.on_order.clone().filter(|_| self.is_plain()) else {
            return;
        };
        let Some(order) = order::rearranged(&self.order, entries, gap) else {
            return;
        };
        let before = std::mem::replace(&mut self.order, order.into());
        let moved = Moved {
            version: self.version,
            songs: self.ids(),
            back: self.ids_of(&before),
            before,
        };
        self.arrange(Moves::Slide, cx);
        let this = cx.entity().downgrade();
        cx.defer(move |cx| on_order(this, moved, cx));
    }

    // Playback.

    fn row_with(&self, track: Track) -> Option<usize> {
        self.row_of(*self.at.get(&track)?)
    }

    fn playing_row(&self, cx: &App) -> Option<usize> {
        self.row_with(services(cx).playback.read(cx).track()?)
    }

    /// The scroll bar labels and the current row, for the page frame.
    pub fn guide(&self, cx: &App) -> ListGuide {
        ListGuide {
            places: self.places.clone(),
            playing: self.playing_row(cx),
        }
    }

    /// Scrolls to the row of the current track, if there is one.
    pub fn show_playing(&self, cx: &App) {
        if let Some(row) = self.playing_row(cx) {
            self.scroll.reveal_row(row);
        }
    }

    /// Scrolls to the row of a track, and shows all rows if a search is active.
    pub fn show_track(&mut self, track: Track, cx: &mut Context<Self>) {
        self.sought = Some(track);
        // Arranging the rows again also scrolls to the track.
        self.look_for(SharedString::default(), cx);
        if self.arranging.is_none()
            && self.sought.is_some()
            && let Some(row) = self.row_with(track)
        {
            self.sought = None;
            self.scroll.reveal_row(row);
        }
    }

    fn candidate(&self, entry: u32, cx: &App) -> Candidate {
        let Entry { track, podcast, .. } = self.entries[entry as usize];
        let candidate = match (track, self.song(entry, cx)) {
            (Track::Song(id), None) => services(cx).songs.read(cx).candidate(id),
            (_, Some(song)) => Candidate {
                track,
                ..Candidate::from(&**song)
            },
            _ => track.into(),
        };
        let is_blocked = matches!(candidate.play, Some(Playability::Blocked(_)));
        let has_file = || services(cx).engine.file_of(track).is_some();
        Candidate {
            podcast,
            play: match is_blocked && has_file() {
                true => Some(Playability::Playable),
                false => candidate.play,
            },
            ..candidate
        }
    }

    /// Plays these entries. The player tells the user if that is not possible.
    fn start(&self, entries: &[u32], at: Option<usize>, cx: &mut App) {
        let list: Vec<_> = (entries.iter())
            .map(|&entry| self.candidate(entry, cx))
            .collect();
        let playback = services(cx).playback.clone();
        let source = self.spec.source.clone();
        playback.update(cx, |playback, cx| playback.play_list(list, at, source, cx));
    }

    /// Plays the visible rows from this entry on. If it is the current track,
    /// pauses or resumes playback instead.
    fn play(&self, entry: u32, cx: &mut App) {
        let candidate = self.candidate(entry, cx);
        let playback = services(cx).playback.read(cx);
        if playback.track() == Some(candidate.track) {
            return playback.toggle(cx);
        }
        if let Some(kind) = self.spec.kind.clone()
            && kind.stops(candidate.track, cx)
        {
            return;
        }
        if let Some(Playability::Blocked(why)) = candidate.play {
            return toast(cx, Toast::new(words::blocked(why)).icon(IconName::Ban));
        }
        if let Some(row) = self.row_of(entry) {
            self.play_from(row, cx);
        } else if self.is_apart {
            self.start(self.playable(), Some(entry as usize), cx);
        }
    }

    /// Plays the visible rows, starting at `row`.
    pub fn play_from(&self, row: usize, cx: &mut App) {
        match &self.spec.play_from {
            Some(play_from) => play_from(row, cx),
            None => {
                let before = if self.is_apart { self.spec.apart } else { 0 };
                self.start(self.playable(), Some(row + before), cx);
            }
        }
    }

    /// Whether this list is the current playback source and is not paused.
    pub fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.plays_list(&self.spec.source) == Some(true)
    }

    /// Plays the whole list, or pauses or resumes it if it is already current.
    pub fn play_all(&self, cx: &mut App) {
        let playback = services(cx).playback.read(cx);
        if playback.plays_list(&self.spec.source).is_some() && playback.track().is_some() {
            playback.toggle(cx);
        } else {
            self.start(self.playable(), None, cx);
        }
    }

    /// Plays the whole list from the start, even if it is already playing.
    pub fn play_anew(&self, cx: &mut App) {
        self.start(self.playable(), None, cx);
    }

    pub fn play_shuffled(&self, cx: &mut App) {
        let playback = services(cx).playback.clone();
        playback.update(cx, |playback, cx| {
            playback.choose_mode(PlayMode::Shuffle, cx);
        });
        self.start(self.playable(), None, cx);
    }

    /// Does the same as playing from the track's row, for a track that
    /// [has no row now](ListSpec::apart).
    pub fn play_track(&self, track: Track, cx: &mut App) {
        if let Some(&entry) = self.at.get(&track) {
            self.play(entry, cx);
        }
    }

    // Selection.

    fn is_batching(&self) -> bool {
        self.is_shown && (self.is_picking || self.picked.len() > 1)
    }

    fn picks_changed(&mut self, cx: &mut Context<Self>) {
        let batch = self.is_batching();
        if batch {
            self.batched = self.picked.len();
        }
        if self.spec.apart > 0 && self.is_apart == (self.is_picking || !self.is_plain()) {
            self.arrange(Moves::Jump, cx);
        }
        // Lists that are not on screen also get here. They must not hide the
        // bar of the visible list.
        if self.has_bar != batch {
            self.has_bar = batch;
            cx.defer(move |cx| PageRoom::update(cx, |room| room.batch = batch));
        }
        cx.notify();
    }

    /// Whether the user is doing something with the rows.
    pub fn is_in_use(&self) -> bool {
        self.is_picking
            || self.returns
            || self.drag.is_some()
            || self.hold.is_some()
            || !self.picked.is_empty()
    }

    pub fn is_picking(&self) -> bool {
        self.is_picking
    }

    /// Shows a checkbox in every row.
    pub fn start_picking(&mut self, cx: &mut Context<Self>) {
        self.is_picking = true;
        self.picks_changed(cx);
    }

    pub fn toggle_picking(&mut self, cx: &mut Context<Self>) {
        if self.is_picking {
            self.drop_picks(cx);
        } else {
            self.start_picking(cx);
        }
    }

    pub fn drop_picks(&mut self, cx: &mut Context<Self>) {
        self.is_picking = false;
        self.picked.clear();
        self.picks_changed(cx);
    }

    /// Sets whether the page shows this list, and not another tab.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.is_shown != shown {
            self.is_shown = shown;
            self.end_drag(cx);
            self.silence(cx);
            self.takes_focus = false;
            if self.is_picking || !self.picked.is_empty() {
                self.drop_picks(cx);
            }
        }
    }

    fn picked_all(&self) -> Picked {
        let picked = (self.view.iter())
            .filter(|entry| self.picked.contains(entry))
            .count();
        match picked {
            0 => Picked::None,
            count if count == self.view.len() => Picked::All,
            _ => Picked::Some,
        }
    }

    fn pick_all(&mut self, cx: &mut Context<Self>) {
        self.picked = self.view.iter().copied().collect();
        self.picks_changed(cx);
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.picked_all() == Picked::All {
            self.picked.clear();
            self.picks_changed(cx);
        } else {
            self.pick_all(cx);
        }
    }

    fn pick_only(&mut self, entry: u32, cx: &mut Context<Self>) {
        self.picked = HashSet::from([entry]);
        (self.anchor, self.cursor) = (Some(entry), Some(entry));
        self.picks_changed(cx);
    }

    fn toggle_pick(&mut self, entry: u32, cx: &mut Context<Self>) {
        if !self.picked.remove(&entry) {
            self.picked.insert(entry);
        }
        (self.anchor, self.cursor) = (Some(entry), Some(entry));
        self.picks_changed(cx);
    }

    /// Selects all rows from the start of the last range to this one.
    fn pick_to(&mut self, entry: u32, cx: &mut Context<Self>) {
        let anchor = self.anchor.and_then(|anchor| self.row_of(anchor));
        let (Some(from), Some(to)) = (anchor, self.row_of(entry)) else {
            return self.pick_only(entry, cx);
        };
        self.picked = self.view[from.min(to)..=from.max(to)]
            .iter()
            .copied()
            .collect();
        self.cursor = Some(entry);
        self.picks_changed(cx);
    }

    /// The selected songs from top to bottom, without those not loaded yet.
    fn picks(&self, cx: &App) -> Vec<Pick> {
        self.picks_of(&self.picked, cx).collect()
    }

    fn picks_of<'a>(
        &'a self,
        entries: &'a HashSet<u32>,
        cx: &'a App,
    ) -> impl Iterator<Item = Pick> + 'a {
        (self.view.iter())
            .filter(|entry| entries.contains(entry))
            .filter_map(|&entry| {
                let given = &self.entries[entry as usize];
                Some(Pick {
                    track: given.track,
                    song: self.song(entry, cx)?.clone(),
                    podcast: given.podcast,
                })
            })
    }

    /// Plays only the selected rows, starting with the first playable one.
    fn play_picks(&self, cx: &mut App) {
        let entries: Vec<u32> = (self.view.iter().copied())
            .filter(|entry| self.picked.contains(entry))
            .collect();
        let plays = |&entry: &u32| {
            !matches!(
                self.candidate(entry, cx).play,
                Some(Playability::Blocked(_))
            )
        };
        let first = entries.iter().position(plays);
        self.start(&entries, first, cx);
    }

    // Rendering.

    /// What the page draws above the list: the batch bar and the dragged rows.
    pub fn above(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let bar = batch::bar(this, window, cx);
        let dragged = drag::layer(this, window, cx);
        let held = hold::layer(this, cx);
        bar.into_iter().chain(dragged).chain(held).collect()
    }

    /// Ends a preview and clears the selection when the user goes to another
    /// page.
    fn follow_pages(&mut self, cx: &mut Context<Self>) {
        if self.following.is_none()
            && let Some(navigator) = navigator::installed(cx)
        {
            self.following = Some(cx.observe(&navigator, |this, navigator, cx| {
                let is_here = navigator.read(cx).current().scroll == this.scroll;
                if !is_here {
                    this.leave(cx);
                }
            }));
        }
    }

    /// Requests songs and covers for the visible rows and a few around them.
    fn drawn(&self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut App) {
        let songs = services(cx).songs.clone();
        let count = self.view.len();
        let wanted = range.start.saturating_sub(10)..(range.end + 20).min(count);
        let list = window.current_view();
        songs.update(cx, |songs, cx| {
            let ids = self.ids_of(&self.view[wanted]);
            songs.want_on_screen(list, ids.into_iter(), cx);
        });
        let size = TrackRow::cover_size(self.spec.dense, cx);
        let ahead = range.end..(range.end + AHEAD).min(count);
        let before = range.start.saturating_sub(AHEAD)..range.start;
        for row in ahead.chain(before) {
            if let Some(song) = self.song(self.view[row], cx).cloned() {
                artwork::cover(
                    &song.album.artwork,
                    artwork::seed(&song.album),
                    size,
                    window,
                    cx,
                );
            }
        }
        if range.end + AHEAD >= count
            && let Some(near_end) = self.spec.near_end.clone()
        {
            cx.defer(move |cx| near_end(cx));
        }
    }

    fn status_line(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (status, going) = self.status?;
        let gone = going.map_or(0., |since| {
            motion::since(since, STATUS_GOES, Easing::EaseOut, window, cx)
        });
        if gone >= 1. {
            self.status = None;
            return None;
        }
        let theme = cx.theme();
        let line = div()
            .h(px(40.))
            .px(px(metrics::GUTTER))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .opacity(1. - gone);
        Some(match status {
            Status::Fetching { known, all } => {
                let (known, all) = (thousands(known), thousands(all));
                let said = if self.sorting.is_some_and(Sorting::needs_songs) {
                    text::fetching_to_sort(known, all)
                } else {
                    text::fetching(known, all)
                };
                line.child(Spinner::new(px(14.), theme.text_secondary))
                    .child(said)
                    .into_any_element()
            }
            Status::Failed(count) => line
                .child(text::not_fetched(count))
                .child(
                    Button::new("retry-songs", common::retry())
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                )
                .into_any_element(),
        })
    }

    fn nothing_found(&self) -> Message {
        let is_partly = self.known.missing > 0 || self.awaited.is_some();
        let is_looking = !self.words.is_empty() && is_partly;
        if is_looking {
            Message::new(IconName::Search, text::still_looking()).text(text::still_looking_hint())
        } else {
            Message::new(IconName::Search, common::nothing_found()).text(common::try_other_words())
        }
    }
}

impl Render for SongList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_pages(cx);
        // Reordering rows while the user drags the scroll bar would be
        // disorienting.
        if self.is_stale && !self.scroll.is_dragged() {
            self.arrange_soon(Moves::Jump, cx);
        }
        self.drawn_again(window, cx);
        let status = self.status_line(window, cx);
        let list = div()
            .id("song-list")
            .on_action(cx.listener(Self::play_next))
            .on_key_up(cx.listener(|this, event, _, cx| this.key_released(event, cx)))
            .when(self.drag.is_some(), |list| {
                // Shift changes what happens to the dragged songs.
                list.on_modifiers_changed(cx.listener(|_, _, _, cx| cx.notify()))
            })
            .children(status);
        if self.view.is_empty() {
            return list.child(self.nothing_found());
        }

        let (count, all) = (self.view.len(), self.order.len());
        let (rows, wanted, head) = (cx.entity(), cx.entity(), cx.entity());
        let calendar = Calendar::now();
        let columns = self.spec.columns.clone();
        let is_picking = self.is_picking;
        let mut table = TrackTable::new("songs", count, &self.scroll, move |at, window, cx| {
            row::draw(&rows, at, &calendar, window, cx)
        })
        .columns(move |width| {
            let mut columns = columns(width, all);
            // The checkboxes are in the index column.
            if is_picking && !columns.contains(&TrackColumn::Index) {
                columns.insert(0, TrackColumn::Index);
            }
            columns
        })
        .labels(self.spec.labels.iter().cloned())
        .sorted(self.sorting.map(|sorting| (sorting.by, sorting.from_end)))
        .on_range(move |range, window, cx| {
            let list = wanted.clone();
            // The range may be older than the removal of some rows.
            let range = range.start..range.end.min(list.read(cx).view.len());
            list.update(cx, |list, cx| list.drawn(range, window, cx));
        })
        .keyboard(
            &self.focus,
            cx.listener(|this, event, window, cx| this.key(event, window, cx)),
        )
        .gap(self.drag.as_ref().and_then(Drag::gap));
        if self.spec.sortable {
            table = table
                .on_sort(move |column, _, cx| head.update(cx, |this, cx| this.sort_by(column, cx)));
        }
        if self.spec.dense {
            table = table.dense();
        }
        if self.spec.headless {
            table = table.headless();
        }
        if let Some((_, draw)) = self.spec.headings.clone()
            && !self.groups.is_empty()
        {
            let groups = self.groups.clone();
            let before: Rc<[usize]> = groups.iter().map(|group| group.row).collect();
            table = table.headings(Headings::new(before, px(HEADING)), move |at, window, cx| {
                draw(groups[at], window, cx)
            });
        }
        if self.is_picking {
            let all = cx.entity();
            table = table.picked(self.picked_all(), move |_, cx| {
                all.update(cx, |this, cx| this.toggle_all(cx));
            });
        }
        if let Some(slide) = &self.slide {
            let left = 1. - motion::since(slide.since, SLIDE, motion::EMPHASIZED_OUT, window, cx);
            if left <= 0. {
                self.slide = None;
            } else {
                let height = TrackRow::height(self.spec.dense, cx);
                let from = slide.from.clone();
                table = table.drifting(height * FARTHEST, move |row| {
                    height * from.get(row).copied().unwrap_or(0.) * left
                });
            }
        }
        list.child(table)
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use std::cell::RefCell;

    use gpui::{Modifiers, MouseButton, TestAppContext, point, size};
    use lapis_model::{Origin, Scene};
    use lapis_ui::PageFrame;

    use super::*;
    use crate::made_up;

    struct Alone(Entity<SongList>);

    impl Render for Alone {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let list = self.0.read(cx);
            let frame = PageFrame::new("alone", &list.scroll).guide(list.guide(cx));
            SongList::above(&self.0, window, cx)
                .into_iter()
                .fold(frame, PageFrame::above)
                .child(self.0.clone())
        }
    }

    #[gpui::test]
    fn a_track_is_shown_although_a_search_hides_it(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        // Only the longer list is searched in the background.
        for count in [AT_ONCE / 2, AT_ONCE * 2] {
            shows_what_a_search_hides(count, &mut cx.clone());
        }
    }

    fn shows_what_a_search_hides(count: usize, cx: &mut TestAppContext) {
        let source = Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        };
        let songs = lapis_fixtures::picks(SongId(100_000), count as u64).songs;
        let wanted = Track::Song(songs[count / 2].id);
        let words = songs[3].title.to_string();
        let entries: Arc<[Entry]> = (songs.into_iter())
            .map(|song| Arc::new(song).into())
            .collect();
        let (page, cx) = cx.add_window_view(|_, cx| {
            let spec = ListSpec::new(source);
            Alone(cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx)))
        });
        let list = page.read_with(cx, |page, _| page.0.clone());
        list.update(cx, |list, cx| list.look_for(words.into(), cx));
        cx.run_until_parked();
        assert!(list.read_with(cx, |list, _| list.view.len() < count));

        list.update(cx, |list, cx| list.show_track(wanted, cx));
        cx.run_until_parked();
        // Lays out the rows, then scrolls.
        for _ in 0..2 {
            page.update(cx, |_, cx| cx.notify());
            cx.run_until_parked();
        }
        list.read_with(cx, |list, cx| {
            let row = list.row_with(wanted).expect("the row should be back");
            let first = list.scroll.first_row().expect("the page should scroll");
            assert!((first..first + list.scroll.rows_in_view(cx)).contains(&row));
        });
    }

    #[gpui::test]
    fn dragging_a_row_that_is_not_selected_closes_the_batch_bar(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        spec.on_order = Some(Rc::new(|_, _, _| {}));
        let songs = lapis_fixtures::picks(SongId(100_000), 5).songs;
        let entries: Arc<[Entry]> = (songs.into_iter())
            .map(|song| Arc::new(song).into())
            .collect();
        let (page, cx) = cx.add_window_view(|_, cx| {
            Alone(cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx)))
        });
        let list = page.read_with(cx, |page, _| page.0.clone());
        cx.simulate_resize(size(px(1200.), px(800.)));
        list.update(cx, |list, cx| {
            list.pick_only(0, cx);
            list.pick_to(2, cx);
        });
        cx.run_until_parked();

        // Drags a row a little and returns whether the bar still takes up space.
        let mut drag = |row: usize| {
            let at = list.read_with(cx, |list, _| list.scroll.row_bounds(row).unwrap().center());
            let (to, left) = (at + point(px(0.), px(10.)), MouseButton::Left);
            cx.simulate_mouse_down(at, left, Modifiers::default());
            cx.simulate_mouse_move(to, left, Modifiers::default());
            let has_room = cx.read(|cx| PageRoom::get(cx).batch);
            list.update(cx, |list, cx| list.end_drag(cx));
            cx.simulate_mouse_up(to, left, Modifiers::default());
            has_room
        };
        assert!(drag(1));
        assert!(!drag(4));
        list.read_with(cx, |list, _| assert_eq!(list.picked, HashSet::from([4])));
    }

    #[gpui::test]
    fn removed_rows_do_not_come_back_to_a_reloaded_list(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let told = Rc::new(RefCell::new(None));
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        let tell = told.clone();
        spec.taking_out = Some(TakingOut {
            icon: IconName::Trash,
            label: "",
            short: "",
            is_harmless: false,
            run: TakingOutRun::AtOnce(Rc::new(move |_, gone, _| {
                *tell.borrow_mut() = Some(gone);
            })),
        });
        let entries = |ids: &[u64]| -> Arc<[Entry]> {
            let ids = ids.iter().map(|&id| Entry::new(Track::Song(SongId(id))));
            ids.collect()
        };
        let all = entries(&[1, 2, 3]);
        let list = cx.new(|cx| SongList::new(all.clone(), spec, PageScroll::new(), cx));
        list.update(cx, |list, cx| list.take_out(HashSet::from([2]), cx));
        cx.run_until_parked();
        let gone = told.take().expect("the row was removed");
        // The first song was removed on another device.
        list.update(cx, |list, cx| {
            list.replace(entries(&[2]), cx);
            list.put_back(&gone, cx);
            assert_eq!(list.ids(), [SongId(2)]);
        });
        cx.read(|cx| assert!(!gone.fits(&list.downgrade(), cx)));
    }

    #[gpui::test]
    fn what_is_gone_is_not_taken_out_again(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let told = Rc::new(RefCell::new(Vec::new()));
        let mut spec = ListSpec::new(Source {
            origin: Origin::Other,
            name: "some".into(),
            scene: Scene::Elsewhere,
        });
        let tell = told.clone();
        spec.taking_out = Some(TakingOut {
            icon: IconName::Trash,
            label: "",
            short: "",
            is_harmless: false,
            run: TakingOutRun::AtOnce(Rc::new(move |_, gone, _| {
                tell.borrow_mut().push(gone.songs.clone());
            })),
        });
        let entries = (1..=3).map(|id| Entry::new(Track::Song(SongId(id))));
        let entries: Arc<[Entry]> = entries.collect();
        let list = cx.new(|cx| SongList::new(entries, spec, PageScroll::new(), cx));
        let mut take_out = |entries: &[u32]| {
            let entries = entries.iter().copied().collect();
            list.update(cx, |list, cx| list.take_out(entries, cx));
        };
        take_out(&[1]);
        // The row has not faded yet, and holding the key repeats the request.
        take_out(&[1]);
        cx.executor().advance_clock(FADE * 2);
        cx.run_until_parked();
        list.update(cx, |list, cx| {
            assert_eq!(list.view.len(), 2);
            list.take_out(HashSet::from([1]), cx);
            list.take_out(HashSet::from([0, 1]), cx);
        });
        cx.run_until_parked();
        assert_eq!(*told.borrow(), [[SongId(2)], [SongId(1)]]);
    }
}
