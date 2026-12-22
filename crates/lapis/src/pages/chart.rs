//! One chart: its first three places apart, then the rest with how each came
//! to its place, and what people wrote about it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, IntoElement, Render, Window, div,
    prelude::*, px,
};
use lapis_model::{
    Artwork, ChartGroup, ErrorKind, LastRank, Playability, Playlist, PlaylistId, PlaylistKind,
    SongId, Thread, Track,
};
use lapis_store::CacheKey;
use lapis_ui::format::{self, thousands};
use lapis_ui::{
    Button, ButtonVariant, Chip, ComponentMeta, ComponentUse, DropdownMenu, FindField, IconButton,
    IconName, InputState, Message, PageFrame, PageHeader, PageScroll, PlaceCard, PlaceSize, Tabs,
    Toast, ToastTone, TrackColumn, TrackRow, TrackTable, component_meta, metrics, motion,
    page_width, toast,
};

use crate::account::{self, Act};
use crate::asked::Asked;
use crate::comments::Comments;
use crate::library::LibraryEvent;
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::pages;
use crate::playback::{self, Turned};
use crate::route::Route;
use crate::services::services;
use crate::song_actions;
use crate::song_list::{Entry, ListSpec, SongList};
use crate::song_rows::moved;
use crate::things::{self, Thing};
use crate::{artwork, days, dialogs, navigator, song_marks, words};

static META: ComponentMeta = component_meta!("ChartPage");

/// So many stand apart from the list.
const APART: usize = 3;
const PENDING: usize = 10;
const COME: Duration = Duration::from_millis(360);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Songs,
    Comments,
}

/// Which places are shown.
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
            Self::All => "全部",
            Self::New => "新上榜",
            Self::Up => "上升",
            Self::Down => "下降",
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
    chart: Entity<Asked<Playlist>>,
    /// The list of all charts, which knows how often this one changes.
    charts: Entity<Asked<Vec<ChartGroup>>>,
    songs: Option<Entity<SongList>>,
    moves: Moves,
    /// The chart tells where its songs were before.
    tells: bool,
    which: Which,
    counts: [usize; 4],
    comments: Option<Entity<Comments>>,
    find: Entity<InputState>,
    tab: Tab,
    turned: Option<Instant>,
    /// What is on screen is older, and one was told so.
    is_old: bool,
    shows_playing: bool,
    scroll: PageScroll,
}

impl ChartPage {
    pub fn new(id: PlaylistId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        things::know_chart(id, cx);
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
        // Whether it is subscribed to, and which songs are liked.
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&library, |this, _, event: &LibraryEvent, cx| {
            if matches!(event, LibraryEvent::Songs(id) if *id == this.id) {
                this.chart.update(cx, |chart, cx| chart.again(cx));
            }
        })
        .detach();
        cx.observe(&known, |_, _, cx| cx.notify()).detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("在榜单里找"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            if let Some(songs) = &this.songs {
                songs.update(cx, |songs, cx| songs.look_for(words, cx));
            }
            cx.notify();
        })
        .detach();
        let chart = cx.new(|cx| Asked::playlist(id, cx));
        cx.observe(&chart, |this, _, cx| this.look(cx)).detach();
        let charts = cx.new(|cx| Asked::new(CacheKey::charts, |service| service.charts(), cx));
        cx.observe(&charts, |_, _, cx| cx.notify()).detach();
        Self {
            id,
            chart,
            charts,
            songs: None,
            moves: Moves::default(),
            tells: false,
            which: Which::All,
            counts: [0; 4],
            comments: None,
            find,
            tab: Tab::Songs,
            turned: None,
            is_old: false,
            shows_playing: false,
            scroll: PageScroll::new(),
        }
    }

    /// What was asked for is there, or is not.
    fn look(&mut self, cx: &mut Context<Self>) {
        let asked = self.chart.read(cx);
        let old = match (asked.value(), asked.load().error()) {
            (Some(_), Some(error)) if error.kind != ErrorKind::Offline => Some(error.clone()),
            _ => None,
        };
        let chart = asked.value().cloned();
        if let Some(error) = old.as_ref().filter(|_| !self.is_old) {
            let old = Toast::new("没能刷新，这里是上次的内容");
            toast(
                cx,
                old.description(words::trouble(error))
                    .tone(ToastTone::Error),
            );
        }
        self.is_old = old.is_some();
        if let Some(chart) = chart {
            self.show(chart, cx);
        }
        cx.notify();
    }

    fn show(&mut self, chart: Playlist, cx: &mut Context<Self>) {
        let ranked = || chart.entries.iter().zip(1..);
        let entry = |(entry, rank): (&lapis_model::TrackEntry, u32)| Entry {
            number: Some(rank),
            // A new one came the farthest.
            climbed: match entry.last_rank {
                LastRank::At(last) => Some(last as i32 - rank as i32),
                LastRank::New => Some(i32::MAX),
                LastRank::Unknown => None,
            },
            at: None,
            ..Entry::from(entry)
        };
        let is_same = self.songs.is_some()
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
        match &self.songs {
            Some(songs) => songs.update(cx, |songs, cx| songs.replace(entries, cx)),
            None => {
                let spec = self.spec(&chart, cx);
                let songs = cx.new(|cx| SongList::new(entries, spec, self.scroll.clone(), cx));
                cx.observe(&songs, |_, _, cx| cx.notify()).detach();
                self.songs = Some(songs);
            }
        }
        if self.which != Which::All {
            self.choose(self.which, cx);
        }
        if std::mem::take(&mut self.shows_playing) {
            self.reveal(cx);
        }
    }

    fn spec(&self, chart: &Playlist, cx: &mut Context<Self>) -> ListSpec {
        let mut spec = ListSpec::new(playback::source(&chart.summary));
        spec.apart = APART;
        let page = cx.entity().downgrade();
        let of = page.clone();
        spec.columns = Rc::new(move |_, _| {
            use TrackColumn::*;
            vec![Index, Move, Cover, Title, Album, Like, Duration]
        });
        spec.dress = Some(Rc::new(move |row: TrackRow, track, cx| {
            let Track::Song(song) = track else {
                return row;
            };
            let place = of.read_with(cx, |page, _| page.moves.get(&song).copied());
            let Some((rank, last)) = place.ok().flatten() else {
                return row;
            };
            row.moved(moved(rank, last)).leads(rank <= APART as u32)
        }));
        if !self.tells {
            spec.columns = Rc::new(|_, _| {
                use TrackColumn::*;
                vec![Index, Cover, Title, Album, Like, Duration]
            });
        }
        spec
    }

    fn choose(&mut self, which: Which, cx: &mut Context<Self>) {
        self.which = which;
        let Some(songs) = &self.songs else { return };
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
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| songs.set_shown(tab == Tab::Songs, cx));
        }
        cx.notify();
    }

    fn with_songs(&self, cx: &mut App, act: impl FnOnce(&SongList, &mut App)) {
        if let Some(songs) = self.songs.clone() {
            songs.update(cx, |songs, cx| act(songs, cx));
        }
    }

    /// Where what plays is.
    fn reveal(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        let Some(songs) = self.songs.clone() else {
            self.shows_playing = true;
            return;
        };
        let playing = match services(cx).playback.read(cx).track() {
            Some(Track::Song(song)) => self.moves.get(&song).map(|(rank, _)| *rank),
            _ => None,
        };
        let is_first = playing.is_some_and(|rank| rank <= APART as u32);
        if is_first && songs.read(cx).is_apart() {
            self.scroll.to_top();
        } else {
            songs.read(cx).show_playing(cx);
        }
    }

    // What the header offers.

    fn thing(&self, cx: &App) -> Thing {
        let summary = self.chart.read(cx).value().map(|chart| &chart.summary);
        Thing {
            kind: things::Kind::Chart(self.id),
            title: summary.map_or_else(|| "".into(), |it| it.title.clone()),
            artwork: summary.map_or(Artwork::None, |it| it.artwork.clone()),
            summary: things::Summary::Unknown,
        }
    }

    fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.is_from(lapis_model::Origin::Playlist(self.id)) && playback.is_playing()
    }

    fn is_subscribed(&self, cx: &App) -> bool {
        let library = services(cx).library.read(cx);
        (library.playlist(self.id)).is_some_and(|it| it.kind == PlaylistKind::Subscribed)
    }

    fn subscribe(&self, cx: &mut Context<Self>) {
        if let Some(chart) = self.chart.read(cx).value() {
            let summary = chart.summary.clone();
            dialogs::subscribe_to("榜单", summary, !self.is_subscribed(cx), cx);
        }
    }

    fn pick(&mut self, cx: &mut Context<Self>) {
        self.turn_to(Tab::Songs, cx);
        if let Some(songs) = &self.songs {
            songs.update(cx, |songs, cx| {
                if songs.is_picking() {
                    songs.drop_picks(cx);
                } else {
                    songs.start_picking(cx);
                }
            });
        }
    }

    /// How often it changes, and when it did last.
    fn updated(&self, chart: &Playlist, cx: &App) -> String {
        let groups = self.charts.read(cx).value().map_or(&[][..], Vec::as_slice);
        let mut all = groups.iter().flat_map(|group| &group.charts);
        let schedule = all.find(|chart| chart.id == self.id);
        let schedule = schedule.map(|chart| &*chart.schedule);
        let day = days::of(chart.updated_at);
        let last = if day == days::now().date() {
            "今天更新过".to_owned()
        } else {
            format!("上次是 {}", days::date(day))
        };
        match schedule.filter(|schedule| !schedule.is_empty()) {
            Some(schedule) => format!("{schedule}，{last}"),
            None => last,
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
        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放全部", IconName::PlayFilled)
        };
        let (keep, kept) = if self.is_subscribed(cx) {
            ("已收藏", IconName::Check)
        } else {
            ("收藏", IconName::Plus)
        };
        let mut header = PageHeader::new("header", &self.scroll, summary.title.clone())
            .cover(cover)
            .kind("排行榜")
            .made(self.updated(chart, cx))
            .fact(format!("{} 首", thousands(count)))
            .fact(format!("播放 {} 次", format::count(summary.play_count)))
            .fact(format!("{} 人收藏", format::count(chart.subscriber_count)))
            .action(
                Button::new("play-all", label)
                    .icon(icon)
                    .variant(ButtonVariant::Primary)
                    .min_width(px(102.))
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_all);
                    })),
            )
            .action(
                Button::new("shuffle-all", "随机播放")
                    .icon(IconName::Shuffle)
                    .disabled(is_empty)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.with_songs(cx, SongList::play_shuffled);
                    })),
            )
            .action(
                Button::new("subscribe", keep)
                    .icon(kept)
                    .locked(account::locked(Act::Keep, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.subscribe(cx))),
            );
        if !is_empty {
            header = header.action(
                IconButton::new("pick", IconName::ListChecks)
                    .tooltip("多选")
                    .on_click(cx.listener(|this, _, _, cx| this.pick(cx))),
            );
        }
        let thing = self.thing(cx);
        header.action(DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| things::menu(&thing, cx),
        ))
    }

    fn tab_row(&self, chart: &Playlist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .unwrap_or(chart.comment_count);
        let this = cx.entity();
        let mut row = Tabs::new("tabs", usize::from(self.tab == Tab::Comments))
            .items(["歌曲", "评论"])
            .count(0, thousands(chart.entries.len()))
            .divider(true)
            .on_change(move |index, _, cx| {
                let tab = [Tab::Songs, Tab::Comments][index];
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        if comments > 0 {
            row = row.count(1, format::count(comments));
        }
        if self.tab == Tab::Songs {
            row = row.tools(FindField::new("find", &self.find));
        }
        div().px(px(metrics::GUTTER)).pb(px(8.)).child(row)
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
        let thing = self.thing(cx);
        let mut ranked: Vec<_> = self
            .moves
            .iter()
            .map(|(song, place)| (*song, *place))
            .collect();
        ranked.retain(|(_, (rank, _))| *rank <= APART as u32);
        ranked.sort_unstable_by_key(|(_, (rank, _))| *rank);
        let cards = ranked
            .into_iter()
            .zip(sizes)
            .map(|((id, (rank, last)), size)| {
                let Some(song) = services(cx).songs.read(cx).song(id).cloned() else {
                    return PlaceCard::loading(rank, size);
                };
                let cover = &song.album.artwork;
                let cover =
                    artwork::cover(cover, artwork::seed(&song.album), size.cover(), window, cx);
                let playback = services(cx).playback.read(cx);
                let track = Track::Song(id);
                let playing = (playback.track() == Some(track)).then(|| playback.is_playing());
                let blocked = match song.access.play {
                    Playability::Blocked(why) => Some(words::blocked(why).into()),
                    Playability::Playable => None,
                };
                let liked = services(cx).library.read(cx).is_liked(id);
                let (list, of_menu) = (songs.clone(), thing.clone());
                let card = PlaceCard::new(
                    ElementId::from(("place", id.0)),
                    rank,
                    size,
                    song.title.clone(),
                )
                .cover(cover)
                .artists(song_marks::artists(&song.artists))
                .moved(moved(rank, last))
                .playing(playing)
                .blocked(blocked)
                .on_like(liked, move |_, _, cx| song_actions::like(id, !liked, cx))
                .menu(move |_, cx| things::song_menu(&of_menu, id, cx))
                .on_play(move |_, _, cx| {
                    list.update(cx, |list, cx| list.play_track(track, cx));
                });
                song_marks::marks_without_quality(&song)
                    .fold(card, |card, (mark, tip)| card.mark(mark, tip))
            });
        places(sizes, cards.collect::<Vec<_>>())
    }

    fn nothing() -> Message {
        Message::new(IconName::Chart, "这张榜还没有歌")
            .text("更新之后就有了")
            .action(
                Button::new("charts", "看看别的榜")
                    .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
            )
    }

    fn body(
        &mut self,
        songs: &Entity<SongList>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let come = self.turned.map_or(1., |at| {
            motion::since(at, COME, motion::EMPHASIZED_OUT, window, cx)
        });
        let body = match self.tab {
            Tab::Songs => {
                let apart = songs.read(cx).is_apart();
                let first = apart.then(|| self.first_places(songs, window, cx));
                let none = self.which != Which::All
                    && songs.read(cx).found() == 0
                    && self.find.read(cx).value().trim().is_empty();
                let body = div().children(self.filters(cx)).children(first);
                if none {
                    body.child(Message::new(IconName::Funnel, "这一期没有").text("换个条件看看"))
                } else {
                    body.child(songs.clone())
                }
            }
            Tab::Comments => {
                let id = self.id;
                let comments = (self.comments)
                    .get_or_insert_with(|| {
                        let comments = cx.new(|cx| Comments::new(Thread::Playlist(id), window, cx));
                        cx.observe(&comments, |_, _, cx| cx.notify()).detach();
                        comments
                    })
                    .clone();
                let width = page_width(window, cx).min(px(760.)) - px(2. * metrics::GUTTER);
                comments.update(cx, |comments, _| comments.set_width(width));
                div()
                    .max_w(px(760.))
                    .pt(px(4.))
                    .px(px(metrics::GUTTER))
                    .child(comments)
            }
        };
        if come >= 1. {
            return body.into_any_element();
        }
        body.relative()
            .top(px(6. * (1. - come)))
            .opacity(come)
            .into_any_element()
    }

    fn failure(&self, error: &lapis_model::Error) -> Message {
        if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Denied) {
            return Message::new(IconName::Chart, "这张榜不在了")
                .text("它可能已经停止更新")
                .page()
                .action(
                    Button::new("charts", "看看别的榜")
                        .on_click(|_, _, cx| navigator::go(Route::Charts, cx)),
                );
        }
        let chart = self.chart.clone();
        pages::failure(error, move |_, cx| {
            chart.update(cx, |chart, cx| chart.again(cx));
        })
    }
}

/// How large the three are in the room there is.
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
            // Each takes its share, whatever is in it.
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
        let summary = this.read(cx).chart.read(cx).value()?.summary.clone();
        let (artwork, seed) = (&summary.artwork, summary.id.0);
        let cover = artwork::cover(artwork, seed, px(HEADLINE_COVER), window, cx);
        let page = this.clone();
        Some(Headline {
            title: summary.title.into(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                page.update(cx, |page, cx| page.with_songs(cx, SongList::play_all));
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| this.reveal(cx));
    }
}

impl Render for ChartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new(("chart", self.id.0), &self.scroll);
        let load = self.chart.read(cx).load().clone();
        let page = match (load.value(), self.songs.clone()) {
            (Some(chart), Some(songs)) => {
                let summary = &chart.summary;
                let tint = artwork::palette(&summary.artwork, summary.id.0, cx)
                    .map(|palette| palette.vibrant);
                let frame = frame.tint(tint).child(self.header(chart, window, cx));
                if songs.read(cx).is_empty() {
                    frame.child(Self::nothing())
                } else {
                    let body = self.body(&songs, window, cx);
                    let mut frame = frame.child(self.tab_row(chart, cx)).child(body);
                    if self.tab == Tab::Songs {
                        frame = frame.guide(songs.read(cx).guide(cx));
                    }
                    for floating in SongList::above(&songs, window, cx) {
                        frame = frame.above(floating);
                    }
                    frame
                }
            }
            _ => match load.error() {
                Some(error) => frame.child(self.failure(error)),
                None => {
                    let sizes = place_sizes(window, cx);
                    let cards = (1..).zip(sizes);
                    let cards = cards.map(|(rank, size)| PlaceCard::loading(rank, size));
                    let tabs = Tabs::new("tabs", 0).items(["歌曲", "评论"]).divider(true);
                    frame
                        .child(PageHeader::loading(window, cx))
                        .child(div().px(px(metrics::GUTTER)).pb(px(8.)).child(tabs))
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
