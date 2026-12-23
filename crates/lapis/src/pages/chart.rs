//! A chart page: cards for the top three songs, the other songs with their
//! rank changes, and the comments.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, Context, ElementId, Entity, IntoElement, Render, Task, Window, div,
    prelude::*, px,
};
use lapis_model::{
    Artwork, ChartGroup, LastRank, Phase, Playlist, PlaylistId, PlaylistKind, SongId, Thread, Track,
};
use lapis_ui::format::{self, thousands};
use lapis_ui::{
    Button, Cell, Chip, ComponentMeta, ComponentUse, DropdownMenu, IconButton, IconName, Message,
    Moved, PageFrame, PageHeader, PageScroll, PlaceCard, PlaceSize, Tabs, TrackColumn, TrackRow,
    TrackTable, Wording, component_meta, metrics, page_width,
};

use super::common;
use super::listing::{self, Listing};
use crate::comments::Comments;
use crate::data::asked::Asked;
use crate::data::library::LibraryEvent;
use crate::data::own_files::blocked;
use crate::data::scripts;
use crate::data::{ahead, artwork, days};
use crate::playing::playback::{self, Turned};
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::navigator::{HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, ListSpec, SongList};
use crate::things::song_actions;
use crate::things::song_marks;
use crate::things::song_rows::moved;
use crate::things::{self, Thing};
use crate::{dialogs, text, words};

static META: ComponentMeta = component_meta!("ChartPage");

/// Number of top songs shown as cards above the list.
const APART: usize = 3;
const PENDING: usize = 10;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
}

fn tabs() -> [(Tab, &'static str); 2] {
    [
        (Tab::Songs, text::common::song()),
        (Tab::Comments, text::common::comments()),
    ]
}

/// Filter for the songs of the chart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    All,
    New,
    Up,
    Down,
}

impl Which {
    const ALL: [Self; 4] = [Self::All, Self::New, Self::Up, Self::Down];

    fn label(self) -> &'static str {
        match self {
            Self::All => text::common::all(),
            Self::New => text::chart::new_entry(),
            Self::Up => text::chart::up(),
            Self::Down => text::chart::down(),
        }
    }

    fn holds(self, rank: u32, last: LastRank) -> bool {
        match self {
            Self::All => true,
            Self::New => last == LastRank::New,
            Self::Up => matches!(last, LastRank::At(last) if last > rank),
            Self::Down => matches!(last, LastRank::At(last) if last < rank),
        }
    }
}

type Moves = Rc<HashMap<SongId, (u32, LastRank)>>;

pub struct ChartPage {
    id: PlaylistId,
    asked: Entity<Asked<Arc<Playlist>>>,
    chart: Option<Arc<Playlist>>,
    /// Loads songs that are missing or outdated.
    completing: Task<()>,
    /// All charts, for the update schedule of this one.
    charts: Entity<Asked<Vec<ChartGroup>>>,
    listing: Listing,
    moves: Moves,
    /// Whether the chart has the previous ranks of its songs.
    tells: bool,
    which: Which,
    counts: [usize; 4],
    comments: Option<Entity<Comments>>,
    tab: Tab,
    turned: Option<Instant>,
    scroll: PageScroll,
}

impl ChartPage {
    pub fn new(id: PlaylistId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, library, known) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.songs.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        // The library has the saved state of the chart and the liked songs.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&library, |this, _, event: &LibraryEvent, cx| {
            if matches!(event, LibraryEvent::Songs(id) if *id == this.id) {
                this.asked.update(cx, |chart, cx| chart.again(cx));
            }
        })
        .detach();
        cx.observe(&known, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        let known = services(cx).charts.clone();
        let charts = known.update(cx, |known, cx| {
            known.note(id);
            known.ask(cx)
        });
        cx.observe(&charts, |_, _, cx| cx.notify()).detach();
        Self {
            id,
            asked: common::ask(|cx| Asked::playlist(id, cx), Self::look, cx),
            chart: None,
            completing: Task::ready(()),
            charts,
            listing: Listing::new(&scroll).searched(text::chart::find(), window, cx),
            moves: Moves::default(),
            tells: false,
            which: Which::All,
            counts: [0; 4],
            comments: None,
            tab: Tab::Songs,
            turned: None,
            scroll,
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let before = self.chart.take();
        let asked = self.asked.read(cx);
        self.chart = asked.value().cloned();
        let is_ready = *asked.load().phase() == Phase::Ready;
        if let Some(chart) = self.chart.clone() {
            if is_ready && before.is_none_or(|before| !Arc::ptr_eq(&before, &chart)) {
                self.completing = ahead::complete(&chart, cx);
            }
            self.show(&chart, cx);
        }
        cx.notify();
    }

    fn show(&mut self, chart: &Playlist, cx: &mut Context<Self>) {
        let ranked = || chart.entries.iter().zip(1..);
        let entry = |(entry, rank): (&lapis_model::TrackEntry, u32)| Entry {
            number: Some(rank),
            // Sort new entries as the biggest climbers.
            climbed: match entry.last_rank {
                LastRank::At(last) => Some(last as i32 - rank as i32),
                LastRank::New => Some(i32::MAX),
                LastRank::Unknown => None,
            },
            at: None,
            ..Entry::from(entry)
        };
        let is_same = self.listing.songs().is_some()
            && self.moves.len() == chart.entries.len()
            && ranked()
                .all(|(entry, rank)| self.moves.get(&entry.song) == Some(&(rank, entry.last_rank)));
        if is_same {
            return;
        }
        let known = services(cx).songs.clone();
        let first: Vec<SongId> = (chart.entries.iter().take(APART))
            .map(|entry| entry.song)
            .collect();
        known.update(cx, |known, cx| {
            known.add(chart.songs.clone(), cx);
            known.want(first.into_iter(), cx);
        });
        let moves = ranked().map(|(entry, rank)| (entry.song, (rank, entry.last_rank)));
        self.moves = Rc::new(moves.collect());
        self.tells = (chart.entries.iter()).any(|entry| entry.last_rank != LastRank::Unknown);
        self.counts = Which::ALL.map(|which| {
            let holds = |(entry, rank): &(&lapis_model::TrackEntry, u32)| {
                which.holds(*rank, entry.last_rank)
            };
            ranked().filter(holds).count()
        });
        let entries: Arc<[Entry]> = ranked().map(entry).collect();
        let tells = self.tells;
        self.listing
            .show(entries, |cx| Self::spec(chart, tells, cx), cx);
        if self.which != Which::All {
            self.choose(self.which, cx);
        }
    }

    fn spec(chart: &Playlist, tells: bool, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(playback::source(&chart.summary));
        spec.apart = APART;
        spec.columns = Rc::new(move |_, _| {
            use TrackColumn::*;
            let columns = [Index, Move, Cover, Title, Album, Like, Duration];
            let is_told = |column: &TrackColumn| tells || *column != Move;
            columns.into_iter().filter(is_told).collect()
        });
        let page = cx.entity().downgrade();
        spec.dress = Some(Rc::new(move |row: TrackRow, track, cx| {
            let Track::Song(song) = track else {
                return row;
            };
            let place = page.read_with(cx, |page, _| page.moves.get(&song).copied());
            let Some((rank, last)) = place.ok().flatten() else {
                return row;
            };
            let row = row.leads(rank <= APART as u32);
            match moved(rank, last) {
                Some(way) => row.cell(TrackColumn::Move, Cell::Any(Moved(way).into_any_element())),
                None => row,
            }
        }));
        spec
    }

    fn choose(&mut self, which: Which, cx: &mut Context<Self>) {
        self.which = which;
        let Some(songs) = self.listing.songs() else {
            return;
        };
        let within = (which != Which::All).then(|| {
            let held = |(song, (rank, last)): (&SongId, &(u32, LastRank))| {
                which.holds(*rank, *last).then_some(*song)
            };
            Arc::new(self.moves.iter().filter_map(held).collect::<HashSet<_>>())
        });
        let within = within.into_iter().collect();
        songs.update(cx, |songs, cx| songs.keep_within(within, cx));
        cx.notify();
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        (self.tab, self.turned) = (tab, Some(Instant::now()));
        self.listing.set_shown(tab == Tab::Songs, cx);
        cx.notify();
    }

    /// Scrolls to the current track, which may be one of the top cards.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        let playing = match services(cx).playback.read(cx).track() {
            Some(Track::Song(song)) => self.moves.get(&song).map(|(rank, _)| *rank),
            _ => None,
        };
        let is_first = playing.is_some_and(|rank| rank <= APART as u32);
        let is_apart = (self.listing.songs()).is_some_and(|songs| songs.read(cx).is_apart());
        if is_first && is_apart {
            self.scroll.to_top();
        } else {
            self.listing.show_playing(cx);
        }
    }

    // Header actions.

    fn thing(&self) -> Thing {
        let summary = self.chart.as_ref().map(|chart| &chart.summary);
        Thing {
            kind: things::Kind::Chart(self.id),
            title: summary.map_or_else(|| "".into(), |it| it.title.clone()),
            artwork: summary.map_or(Artwork::None, |it| it.artwork.clone()),
            summary: things::Summary::Unknown,
        }
    }

    fn is_subscribed(&self, cx: &App) -> bool {
        let library = services(cx).library.read(cx);
        (library.playlist(self.id)).is_some_and(|it| it.kind == PlaylistKind::Subscribed)
    }

    fn subscribe(&self, cx: &mut Context<Self>) {
        if let Some(chart) = &self.chart {
            let summary = chart.summary.clone();
            dialogs::subscribe_to(
                text::dialogs::subscribed_chart(),
                summary,
                !self.is_subscribed(cx),
                cx,
            );
        }
    }

    /// Describes the update schedule and the date of the last update.
    fn updated(&self, chart: &Playlist, cx: &App) -> String {
        let groups = self.charts.read(cx).value().map_or(&[][..], Vec::as_slice);
        let mut all = groups.iter().flat_map(|group| &group.charts);
        let schedule = all.find(|chart| chart.id == self.id);
        let schedule = schedule.map(|chart| &*chart.schedule);
        let schedule = schedule.filter(|schedule| !schedule.is_empty());
        let day = days::of(chart.updated_at);
        let is_today = day == days::now().date();
        match (schedule, is_today) {
            (Some(schedule), true) => text::chart::scheduled_today(schedule),
            (Some(schedule), false) => text::chart::scheduled_on(schedule, days::date(day)),
            (None, true) => text::chart::updated_today().to_owned(),
            (None, false) => text::chart::updated_on(days::date(day)),
        }
    }

    fn header(
        &self,
        chart: &Playlist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let summary = &chart.summary;
        let count = chart.entries.len();
        let is_empty = count == 0;
        let size = PageHeader::cover_size(window, cx);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let (keep, kept) = if self.is_subscribed(cx) {
            (text::common::saved(), IconName::Check)
        } else {
            (text::common::save(), IconName::Plus)
        };
        let title = Wording::new(summary.title.clone(), scripts::sentence(&summary.title, cx));
        let mut header = PageHeader::new("header", &self.scroll, title)
            .cover(cover)
            .kind(text::common::charts())
            .made(self.updated(chart, cx))
            .fact(text::common::songs(count))
            .fact(text::common::plays(format::count(summary.play_count)))
            .fact(text::chart::saved_by(format::count(chart.subscriber_count)))
            .action(self.listing.play_button(cx))
            .action(self.listing.shuffle_button(cx))
            .action(
                Button::new("subscribe", keep)
                    .icon(kept)
                    .locked(account::locked(Act::Keep, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx))),
            );
        if !is_empty {
            let pick = cx.listener(|this, _, _, cx| {
                this.turn_to(Tab::Songs, cx);
                this.listing.toggle_picking(cx);
            });
            header = header.action(listing::pick_button(pick));
        }
        let thing = self.thing();
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(text::common::more()),
            move |_, cx| things::menu(&thing, cx),
        ))
    }

    fn tab_row(&self, chart: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .unwrap_or(chart.comment_count);
        let this = cx.entity();
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .count(Tab::Songs, thousands(chart.entries.len()))
            .divider(true)
            .on_change(move |tab, _, cx| {
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        if comments > 0 {
            row = row.count(Tab::Comments, format::count(comments));
        }
        if let Some(find) = self.listing.find_field() {
            row = row.tools(find);
        }
        common::section().child(row)
    }

    fn filters(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.tells {
            return None;
        }
        let chips = Which::ALL.into_iter().zip(self.counts);
        let chips = chips.map(|(which, count)| {
            let chip = Chip::new(which.label(), which.label()).chosen(self.which == which);
            let chip = match which {
                Which::All => chip,
                _ => chip.count(count.to_string()),
            };
            chip.on_click(cx.listener(move |this, _, _, cx| this.choose(which, cx)))
        });
        Some(
            div()
                .px(px(metrics::GUTTER))
                .pt(px(4.))
                .pb(px(14.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(chips.collect::<Vec<_>>()),
        )
    }

    fn first_places(
        &self,
        songs: &Entity<SongList>,
        window: &mut Window,
        cx: &mut App,
    ) -> impl IntoElement + use<> {
        let sizes = place_sizes(window, cx);
        let thing = self.thing();
        let entries = self.chart.iter().flat_map(|chart| &*chart.entries);
        let cards = entries.zip(1..).zip(sizes).map(|((entry, rank), size)| {
            let (id, last) = (entry.song, entry.last_rank);
            let Some(song) = services(cx).songs.read(cx).song(id).cloned() else {
                return PlaceCard::loading(rank, size);
            };
            let cover = &song.album.artwork;
            let cover = artwork::cover(cover, artwork::seed(&song.album), size.cover(), window, cx);
            let playback = services(cx).playback.read(cx);
            let track = Track::Song(id);
            let playing = (playback.track() == Some(track)).then(|| playback.is_playing());
            let blocked = blocked(track, &song, cx).map(|why| words::blocked(why).into());
            let liked = services(cx).library.read(cx).is_liked(id);
            let (list, of_menu) = (songs.clone(), thing.clone());
            let card = PlaceCard::new(
                ElementId::from(("place", id.0)),
                rank,
                size,
                song_marks::title(&song, cx),
            )
            .cover(cover)
            .artists(song_marks::artists(&song, cx))
            .moved(moved(rank, last))
            .playing(playing)
            .blocked(blocked)
            .on_like(liked, account::locked(Act::Like, cx), move |_, cx| {
                song_actions::like(id, !liked, cx);
            })
            .menu(move |_, cx| things::song_menu(&of_menu, id, cx))
            .on_play(move |_, _, cx| {
                list.update(cx, |list, cx| list.play_track(track, cx));
            });
            song_marks::marks_without_quality(&song, cx)
                .fold(card, |card, (mark, tip)| card.mark(mark, tip))
        });
        places(sizes, cards.collect::<Vec<_>>())
    }

    fn nothing() -> Message {
        Message::new(IconName::Chart, text::chart::no_songs())
            .text(text::chart::no_songs_hint())
            .action(
                Button::new("charts", text::chart::see_others())
                    .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
            )
    }

    fn body(
        &mut self,
        songs: &Entity<SongList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let body = match self.tab {
            Tab::Songs => {
                let apart = songs.read(cx).is_apart();
                let first = apart.then(|| self.first_places(songs, window, cx));
                let none = self.which != Which::All
                    && songs.read(cx).found() == 0
                    && self.listing.words(cx).trim().is_empty();
                let body = div().children(self.filters(cx)).children(first);
                if none {
                    let none = Message::new(IconName::Funnel, text::chart::none_of_these());
                    body.child(none.text(text::chart::none_of_these_hint()))
                } else {
                    body.child(songs.clone())
                }
            }
            Tab::Comments => {
                let (thread, room) = (Thread::Playlist(self.id), page_width(window, cx));
                common::comments(&mut self.comments, thread, room, window, cx)
            }
        };
        common::come(body, self.turned, window, cx)
    }

    fn failure(&self, error: &lapis_model::Error) -> Message {
        if error.is_gone() {
            return Message::new(IconName::Chart, text::chart::gone())
                .text(text::chart::gone_hint())
                .page()
                .action(
                    Button::new("charts", text::chart::see_others())
                        .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
                );
        }
        let asked = self.asked.clone();
        common::failure(error, move |_, cx| {
            asked.update(cx, |asked, cx| asked.again(cx));
        })
    }
}

/// Sizes of the top three cards for the current page width.
fn place_sizes(window: &Window, cx: &App) -> [PlaceSize; APART] {
    let width = page_width(window, cx).as_f32();
    if width <= 620. {
        let column = (width - 2. * metrics::GUTTER - 2. * 12.) / 3.;
        [PlaceSize::Below(px((column - 20.).floor())); APART]
    } else if width <= 860. {
        [PlaceSize::Small; APART]
    } else {
        [PlaceSize::First, PlaceSize::Other, PlaceSize::Other]
    }
}

fn places(sizes: [PlaceSize; APART], cards: Vec<PlaceCard>) -> gpui::Div {
    let is_wide = sizes[0] == PlaceSize::First;
    let gap = if is_wide { 16. } else { 12. };
    let shares = if is_wide { [1.24, 1., 1.] } else { [1.; 3] };
    let cards = cards.into_iter().zip(shares);
    div()
        .px(px(metrics::GUTTER))
        .pb(px(14.))
        .flex()
        .items_stretch()
        .gap(px(gap))
        .children(cards.map(|(card, share)| {
            // Fixed shares of the width, regardless of the content.
            div()
                .flex_basis(px(0.))
                .flex_grow(share)
                .min_w_0()
                .child(card)
        }))
}

impl Page for ChartPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).chart.as_ref()?.summary.clone();
        let size = px(HEADLINE_COVER);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let songs = this.read(cx).listing.songs().cloned();
        let script = scripts::sentence(&summary.title, cx);
        let title = Wording::new(summary.title, script);
        Some(listing::headline(title, cover, songs, cx))
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.reveal(cx));
    }
}

impl Render for ChartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new(("chart", self.id.0), &self.scroll);
        let page = match (self.chart.clone(), self.listing.songs().cloned()) {
            (Some(chart), Some(songs)) => {
                let summary = &chart.summary;
                let tint = artwork::tint(&summary.artwork, summary.id.0, cx);
                let frame = frame.tint(tint).child(self.header(&chart, window, cx));
                if songs.read(cx).is_empty() {
                    frame.child(Self::nothing())
                } else {
                    let body = self.body(&songs, window, cx);
                    let frame = frame.child(self.tab_row(&chart, cx)).child(body);
                    self.listing.frame(frame, window, cx)
                }
            }
            _ => match self.asked.read(cx).load().error() {
                Some(error) => frame.child(self.failure(error)),
                None => {
                    let sizes = place_sizes(window, cx);
                    let cards = (1..).zip(sizes);
                    let cards = cards.map(|(rank, size)| PlaceCard::loading(rank, size));
                    let tabs = Tabs::new("tabs", Tab::Songs).items(tabs()).divider(true);
                    frame
                        .child(PageHeader::loading(window, cx))
                        .child(common::section().child(tabs))
                        .child(places(sizes, cards.collect()))
                        .child(TrackTable::new(
                            "pending",
                            PENDING,
                            &self.scroll,
                            |index, _, _| TrackRow::loading(index, index),
                        ))
                }
            },
        };
        usage.tag(page)
    }
}
