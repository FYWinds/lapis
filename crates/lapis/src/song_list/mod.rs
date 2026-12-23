//! A list of songs as every page shows it: what a row says about its song,
//! putting the rows in order, finding and picking some of them, playing from
//! it, and getting about in it. A page says with a [`ListSpec`] what is
//! special about its own, puts the list into its frame, and gives the frame
//! the list's [`guide`](SongList::guide) and what floats
//! [`above`](SongList::above) it.

mod batch;
mod drag;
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
pub use self::keys::is_elsewhere;
pub use self::kind::{BatchAct, Drawn, Kind, Start};
use self::order::{Answer, Question};
pub use self::order::{Entry, File, Group, Headed, Sorting, count_found, sort_by_name};
use crate::data::artwork;
use crate::data::own_files::blocked;
use crate::data::stock::Known;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator;
use crate::text::{common, song_list as text};
use crate::things::song_actions::{Noun, Pick};
use crate::words;

/// From so many songs on it matters when one was added, also in a narrow list.
const MANY: usize = 200;
/// A list this wide has room for that anyway.
const WIDE: f32 = 1060.;
/// A list up to this long gets all of its songs at once: it can then say how
/// long it is, and be put in order without a wait.
const SHORT: usize = 1_000;
/// One question for songs that are not on screen, and how many are open.
const LOT: usize = 500;
const LANES: usize = 2;
/// Up to so many rows are put in order while the click is handled, so that it
/// shows with the next frame.
const AT_ONCE: usize = 600;
/// How long a row takes to fade when it is taken out, and the others to close
/// the gap.
const FADE: Duration = Duration::from_millis(160);
const SLIDE: Duration = Duration::from_millis(300);
/// Rows never come from farther than this; one would not see them come.
const FARTHEST: f32 = 12.;
/// How long the line about songs on their way takes to go.
const STATUS_GOES: Duration = Duration::from_millis(200);
/// Pictures are asked for so many rows ahead.
const AHEAD: usize = 6;
/// The height of a heading between rows.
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

/// What makes the list of one page different from those of others.
#[derive(Clone)]
pub struct ListSpec {
    /// Where the player is told its songs come from.
    pub source: Source,
    /// The columns for a width and a number of rows, the first ones first. What
    /// does not fit is left out in any case.
    pub columns: Columns,
    /// Other names for some of them.
    pub labels: Vec<(TrackColumn, SharedString)>,
    /// What can be done to have songs gone from this list.
    pub taking_out: Option<TakingOut>,
    /// Told when rows were dragged to other places. Without it they cannot be.
    pub on_order: Option<Ordered>,
    /// For rows that are not just songs of the catalogue.
    pub kind: Option<Rc<dyn Kind>>,
    /// What the bar for several rows offers, besides taking them out.
    pub batch: Vec<BatchAct>,
    /// What the rows are.
    pub noun: Noun,
    /// One line to a row.
    pub dense: bool,
    /// The names of the columns are left out.
    pub headless: bool,
    /// A click on the name of a column puts the rows in order.
    pub sortable: bool,
    /// The page says already what its songs cost.
    pub free: bool,
    /// Whose songs they are, for a list where that goes without saying. Only
    /// others are named then, in [their column](TrackColumn::Guests).
    pub hosts: Option<Rc<[ArtistId]>>,
    /// What stands before each group of rows.
    pub headings: Option<(Headed, DrawHeading)>,
    /// How the time of an entry is put.
    pub time: Wording,
    /// So many of the first songs stand somewhere else on the page, for as long
    /// as the list is as it is by itself and nobody picks from it.
    pub apart: usize,
    /// What the rows say and offer besides, before what all rows offer.
    pub dress: Option<Dress>,
    /// One more thing in the menu of a row or of several.
    pub also: Option<Also>,
    /// Takes over playing from a row, for a list that is only the beginning of
    /// a longer one.
    pub play_from: Option<PlayFrom>,
    /// How often the most played one was, for the bars of
    /// [that column](TrackColumn::Times).
    pub most_plays: Option<u32>,
    /// Called when the last rows are about to be seen, for a list that comes
    /// in pieces.
    pub near_end: Option<NearEnd>,
}

impl ListSpec {
    /// The columns of a playlist, and nothing that changes it.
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
    /// What it is called in the menu of a row, and on the bar for several.
    pub label: &'static str,
    pub short: &'static str,
    pub run: TakingOutRun,
}

#[derive(Clone)]
pub enum TakingOutRun {
    /// Called once the rows are on their way out; it has to tell whoever keeps
    /// the list, and to [put them back](SongList::put_back) if that fails.
    AtOnce(TakeOut),
    /// Called with what is to go. The rows stay until the list is
    /// [renewed](SongList::renew) without them.
    Asks(Ask),
}

/// Rows that were taken out of a list.
pub struct Gone {
    entries: HashSet<u32>,
    /// All rows, in the order they had.
    before: Arc<[u32]>,
    /// The songs of those that went.
    pub songs: Vec<SongId>,
    /// All songs there were.
    pub all: Vec<SongId>,
    /// What the first one is called, if that is known.
    pub title: Option<SharedString>,
}

/// Rows that were dragged to other places.
pub struct Moved {
    before: Arc<[u32]>,
    /// All songs in their new order, and in the one before.
    pub songs: Vec<SongId>,
    pub back: Vec<SongId>,
}

/// What is known of the songs in a list.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Knowledge {
    /// Neither there nor given up.
    pub missing: usize,
    /// Could not be had.
    pub failed: usize,
    /// How long those that are known take together.
    pub length: Duration,
    /// How many of them do not play.
    pub blocked: usize,
}

/// Rows on their way to other places.
struct Slide {
    since: Instant,
    /// How many rows away from its place each one starts.
    from: Vec<f32>,
}

/// The song of a row while another takes its place.
struct Exchange {
    entry: u32,
    since: Instant,
    /// The old one is gone.
    is_new: bool,
    _then: Task<()>,
}

/// How long the old one takes to go, and the new one to come.
const GIVE_WAY: Duration = Duration::from_millis(120);
const TAKE_PLACE: Duration = Duration::from_millis(360);

struct Leaving {
    entries: HashSet<u32>,
    since: Instant,
    then: Task<()>,
}

pub struct SongList {
    entries: Arc<[Entry]>,
    at: HashMap<Track, u32>,
    /// The list as it is by itself. Entries that are not in it are gone.
    order: Arc<[u32]>,
    /// What is on screen, and in which row each entry is.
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
    /// How many there will be, while the list itself is still coming.
    awaited: Option<usize>,
    /// Asking for the songs that are not on screen.
    filling: Vec<Task<()>>,
    /// Songs came that may belong elsewhere.
    is_stale: bool,
    arranging: Option<Task<()>>,
    status: Option<(Status, Option<Instant>)>,

    picked: HashSet<u32>,
    /// The rows have boxes to tick.
    is_picking: bool,
    /// How many the bar speaks of, also while it goes.
    batched: usize,
    /// The bar for several rows is this one's.
    has_bar: bool,
    /// Where a range starts, and the row the keyboard is at.
    anchor: Option<u32>,
    cursor: Option<u32>,
    leaving: Option<Leaving>,
    /// What is in one row gives way to something else, or just has.
    exchange: Option<Exchange>,
    /// The rows there will be once those that go have faded.
    coming: Option<(Arc<[Entry]>, Task<()>)>,
    /// An entry that is to stay where it is on screen, and the row it was in.
    held: Option<(u32, usize)>,
    slide: Option<Slide>,
    drag: Option<Drag>,
    focus: FocusHandle,
    /// The page shows it now, and not another of its tabs.
    is_shown: bool,
    following: Option<Subscription>,
    _watching: [Subscription; 5],
}

/// What a line over the rows says about songs that are not there yet.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Status {
    Fetching { known: usize, all: usize },
    Failed(usize),
}

/// How rows come to their new places.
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
            leaving: None,
            exchange: None,
            coming: None,
            held: None,
            slide: None,
            drag: None,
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

    /// Other rows, for a list that was loaded again. How it is sorted, what is
    /// looked for and what is picked stays.
    pub fn replace(&mut self, entries: Arc<[Entry]>, cx: &mut Context<Self>) {
        let at = index(&entries);
        let moved = |old: &u32| at.get(&self.entries[*old as usize].track).copied();
        self.picked = self.picked.iter().filter_map(moved).collect();
        self.anchor = self.anchor.as_ref().and_then(moved);
        self.cursor = self.cursor.as_ref().and_then(moved);
        (self.leaving, self.slide, self.drag) = (None, None, None);
        self.order = (0..entries.len() as u32).collect();
        self.entries = entries;
        self.at = at;
        self.picks_changed(cx);
        self.count(cx);
        self.arrange(Moves::Jump, cx);
        if self.order.len() <= SHORT || self.needs_songs() {
            self.fill(cx);
        }
    }

    /// Other rows, for a list that others add to and take from. If they slide,
    /// those that go fade first. While the top of the list is out of sight, what
    /// one looks at stays where it is.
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
                    // This one, which must not be dropped while it runs.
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
        // What the boxes were for was done.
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
        // Until the new rows are in order the old ones show.
        self.view = self.view.iter().filter_map(moved).collect();
        (self.picked, self.anchor, self.cursor) = (picked, anchor, cursor);
        (self.leaving, self.slide, self.drag) = (None, None, None);
        self.rows = rows;
        self.held = held;
        self.order = (0..entries.len() as u32).collect();
        self.entries = entries;
        self.at = at;
        self.picks_changed(cx);
        self.count(cx);
        self.arrange_soon(moves, cx);
    }

    /// More of the list itself is to come, up to so many. `None` once it is all
    /// there.
    pub fn await_more(&mut self, awaited: Option<usize>, cx: &mut Context<Self>) {
        self.awaited = awaited;
        self.refresh_status();
        cx.notify();
    }

    // What is in it.

    /// Whether its rows are in another order than its own, or only some of
    /// them show.
    pub fn is_arranged(&self) -> bool {
        self.sorting.is_some() || !self.words.trim().is_empty()
    }

    /// How many songs there are, found or not.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Whether these are what it was given, in that order.
    pub fn is_of(&self, tracks: impl IntoIterator<Item = Track>) -> bool {
        self.entries.iter().map(|entry| entry.track).eq(tracks)
    }

    /// Whether nothing is left to show, also no row on its way out.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty() && self.leaving.is_none()
    }

    /// How many are on screen or would be when one scrolls.
    pub fn found(&self) -> usize {
        self.view.len()
    }

    pub fn known(&self) -> Knowledge {
        self.known
    }

    /// The songs that are known, in the list's own order.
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

    // Getting all of its songs.

    /// Asks for every song that is not known yet, a few hundred at a time.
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

    /// Asks again for the songs that could not be had.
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
        // While one looks for something, more of it turns up as songs arrive.
        // Rows that are in order would jump about, so those wait for the last.
        if !self.words.is_empty() || (self.needs_songs() && self.known.missing == 0) {
            self.is_stale = true;
        }
        self.refresh_status();
    }

    /// Whether what is on screen depends on songs that may not be known.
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

    // Which rows, in what order.

    /// A click on the name of a column.
    pub fn sort_by(&mut self, column: TrackColumn, cx: &mut Context<Self>) {
        self.sorting = Sorting::next(self.sorting, column);
        self.look_again(cx);
    }

    /// The rows in another order, for a page that has its own choice of them.
    pub fn put_in_order(&mut self, sorting: Option<Sorting>, cx: &mut Context<Self>) {
        if self.sorting != sorting {
            self.sorting = sorting;
            self.look_again(cx);
        }
    }

    /// Only songs with this in their title, their album or an artist's name.
    pub fn look_for(&mut self, words: SharedString, cx: &mut Context<Self>) {
        if words != self.words {
            self.words = words;
            self.look_again(cx);
        }
    }

    /// The same for what stands in a field, now and whenever that changes.
    pub fn follow(&mut self, find: &Entity<InputState>, cx: &mut Context<Self>) {
        cx.observe(find, |this, find, cx| {
            this.look_for(find.read(cx).value(), cx);
        })
        .detach();
        self.look_for(find.read(cx).value(), cx);
    }

    /// Only songs that are in every one of these.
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

    /// Whether the rows are as the list is by itself, so that they can be put
    /// into another order by hand.
    fn is_plain(&self) -> bool {
        self.sorting.is_none() && self.words.trim().is_empty() && self.within.is_empty()
    }

    /// Whether the first ones [stand somewhere else](ListSpec::apart).
    pub fn is_apart(&self) -> bool {
        self.is_apart
    }

    /// What plays when the list does: what is on screen, and what belongs to
    /// it but stands somewhere else.
    fn playable(&self) -> &[u32] {
        if self.is_apart {
            &self.order
        } else {
            &self.view
        }
    }

    /// Works out what is on screen, even if that holds up the interface.
    fn arrange(&mut self, moves: Moves, cx: &mut Context<Self>) {
        let is_quick = !self.needs_songs();
        self.work_out(moves, is_quick, cx);
    }

    /// The same, but a long list takes its time in the background.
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
        // What came in above the row that is held moves the page along.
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
        cx.notify();
    }

    fn row_of(&self, entry: u32) -> Option<usize> {
        let row = *self.rows.get(entry as usize)?;
        (row != NOWHERE).then_some(row as usize)
    }

    // Taking rows out, putting them back, and moving them.

    /// Has some of the rows leave. The page is told what went.
    fn take_out(&mut self, entries: HashSet<u32>, cx: &mut Context<Self>) {
        // Those that are gone stay on screen for a moment, and the cursor may
        // still be at one.
        let stay: HashSet<u32> = self.order.iter().copied().collect();
        let out: Vec<u32> = (self.view.iter().copied())
            .filter(|entry| entries.contains(entry) && stay.contains(entry))
            .collect();
        let Some(taking_out) = self.spec.taking_out.clone().filter(|_| !out.is_empty()) else {
            return;
        };
        let entries: HashSet<u32> = out.iter().copied().collect();
        let run = match taking_out.run {
            TakingOutRun::AtOnce(run) => run,
            TakingOutRun::Asks(ask) => {
                let picks = self.picks_of(&entries, cx).collect();
                return cx.defer(move |cx| ask(picks, cx));
            }
        };
        let before = self.order.clone();
        let title = out.first().and_then(|&entry| self.song(entry, cx));
        let gone = Rc::new(Gone {
            title: title.map(|song| song.title.clone().into()),
            songs: self.ids_of(&out),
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
        let this = cx.entity().downgrade();
        // The page looks into the list, which is being changed here.
        cx.defer(move |cx| run(this, gone, cx));
    }

    /// Puts something else into the row of a track. The row stays where it is.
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

    /// Rows that were taken out come back to where they were.
    pub fn put_back(&mut self, gone: &Gone, cx: &mut Context<Self>) {
        self.leaving = None;
        self.order = order::restored(&self.order, &gone.before, &gone.entries).into();
        self.count(cx);
        self.arrange(Moves::Slide, cx);
        cx.notify();
    }

    /// They go again, because they could not be put back.
    pub fn leave_out(&mut self, gone: &Gone, cx: &mut Context<Self>) {
        let stays = |entry: &u32| !gone.entries.contains(entry);
        self.order = self.order.iter().copied().filter(stays).collect();
        self.count(cx);
        self.arrange(Moves::Slide, cx);
    }

    /// Undoes what a drag did.
    pub fn move_back(&mut self, moved: &Moved, cx: &mut Context<Self>) {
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
            songs: self.ids(),
            back: self.ids_of(&before),
            before,
        };
        self.arrange(Moves::Slide, cx);
        let this = cx.entity().downgrade();
        cx.defer(move |cx| on_order(this, moved, cx));
    }

    // Playing.

    fn playing_row(&self, cx: &App) -> Option<usize> {
        let track = services(cx).playback.read(cx).track()?;
        self.row_of(*self.at.get(&track)?)
    }

    /// For the frame the list is in.
    pub fn guide(&self, cx: &App) -> ListGuide {
        ListGuide {
            places: self.places.clone(),
            playing: self.playing_row(cx),
        }
    }

    /// Goes to the row that plays, if it is there.
    pub fn show_playing(&self, cx: &App) {
        if let Some(row) = self.playing_row(cx) {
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

    /// Has the player play these rows, which says why if it cannot.
    fn start(&self, entries: &[u32], at: Option<usize>, cx: &mut App) {
        let list: Vec<_> = (entries.iter())
            .map(|&entry| self.candidate(entry, cx))
            .collect();
        let playback = services(cx).playback.clone();
        let source = self.spec.source.clone();
        playback.update(cx, |playback, cx| playback.play_list(list, at, source, cx));
    }

    /// Plays what is on screen from a row on. The row that plays pauses and
    /// goes on.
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

    /// Plays what is on screen from a row on.
    pub fn play_from(&self, row: usize, cx: &mut App) {
        match &self.spec.play_from {
            Some(play_from) => play_from(row, cx),
            None => {
                let before = if self.is_apart { self.spec.apart } else { 0 };
                self.start(self.playable(), Some(row + before), cx);
            }
        }
    }

    /// Whether what plays is from it, and is not paused.
    pub fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.plays_list(&self.spec.source) == Some(true)
    }

    /// Plays the list as a whole, or goes on with it.
    pub fn play_all(&self, cx: &mut App) {
        let playback = services(cx).playback.read(cx);
        if playback.plays_list(&self.spec.source).is_some() && playback.track().is_some() {
            playback.toggle(cx);
        } else {
            self.start(self.playable(), None, cx);
        }
    }

    /// Plays all of it from the start, whatever plays now.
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

    /// The same as a click on its row, for one that [has none
    /// now](ListSpec::apart).
    pub fn play_track(&self, track: Track, cx: &mut App) {
        if let Some(&entry) = self.at.get(&track) {
            self.play(entry, cx);
        }
    }

    // Picking.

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
        // Others change their picks while they are not on screen.
        if self.has_bar != batch {
            self.has_bar = batch;
            cx.defer(move |cx| PageRoom::update(cx, |room| room.batch = batch));
        }
        cx.notify();
    }

    pub fn is_picking(&self) -> bool {
        self.is_picking
    }

    /// Gives every row a box to tick.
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

    /// Whether the page has it on screen, or another of its tabs.
    pub fn set_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.is_shown != shown {
            self.is_shown = shown;
            self.drop_picks(cx);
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

    /// Picks everything from where the last range began to this row.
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

    /// What is picked, from the top down, as far as it is known.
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

    /// Plays only what is picked, from the first that can be.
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

    // Drawing.

    /// What the page puts over itself for the list: the bar for several rows,
    /// and what is being dragged.
    pub fn above(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let bar = batch::bar(this, window, cx);
        let dragged = drag::layer(this, window, cx);
        bar.into_iter().chain(dragged).collect()
    }

    /// Leaves the page's picks behind when the user goes elsewhere.
    fn follow_pages(&mut self, cx: &mut Context<Self>) {
        if self.following.is_none()
            && let Some(navigator) = navigator::installed(cx)
        {
            self.following = Some(cx.observe(&navigator, |this, navigator, cx| {
                let is_here = navigator.read(cx).current().scroll == this.scroll;
                if !is_here && (this.is_picking || !this.picked.is_empty()) {
                    this.drop_picks(cx);
                }
            }));
        }
    }

    /// Asks for what is on screen, and a little beyond.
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
        // Rows that go elsewhere under a hand that drags along would be lost.
        if self.is_stale && !self.scroll.is_dragged() {
            self.arrange_soon(Moves::Jump, cx);
        }
        let status = self.status_line(window, cx);
        let list = div().id("song-list").children(status);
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
            // The boxes are where the numbers are.
            if is_picking && !columns.contains(&TrackColumn::Index) {
                columns.insert(0, TrackColumn::Index);
            }
            columns
        })
        .labels(self.spec.labels.iter().cloned())
        .sorted(self.sorting.map(|sorting| (sorting.by, sorting.from_end)))
        .on_range(move |range, window, cx| {
            let list = wanted.clone();
            // Rows may be drawn while there are fewer already.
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

    use gpui::TestAppContext;
    use lapis_model::{Origin, Scene};

    use super::*;
    use crate::made_up;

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
        // The row has not faded yet, and a held key says it again.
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
