//! An artist: the songs one hears most, the latest album, all songs, all
//! albums, and who they are. A photo lies behind the top of the page.

mod photo;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, Global, IntoElement, Pixels,
    Render, SharedString, Task, Window, canvas, div, prelude::*, px, relative,
};
use lapis_model::{
    AlbumSummary, Artist, ArtistId, ArtistSummary, Artwork, Load, Origin, Phase, Scene, Song,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Card, CardGrid, CardShape, Chip, ComponentMeta,
    ComponentUse, DropdownMenu, FindField, IconButton, IconName, InputState, LinkText, Message,
    PageFrame, PageRoom, PageScroll, Section, Select, SelectOption, Shelf, Skeleton, SongRow, Tabs,
    TrackColumn, TrackRow, TrackTable, component_meta, metrics, motion, page_width, tipped,
};

use self::photo::{Photo, Shape};
use super::album::{kind, year_and_kind};
use super::common::{self, Facts};
use super::pieces::{self, Pieces};
use crate::account::{self, Act};
use crate::navigator::{HEADLINE_COVER, Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_list::{Entry, ListSpec, SongList, Sorting};
use crate::song_rows::Group;
use crate::things::{self, Thing};
use crate::{artwork, cards, collection, navigator, network};

static META: ComponentMeta = component_meta!("ArtistPage");

/// Album this new are marked.
const FRESH: Duration = Duration::from_secs(45 * 24 * 60 * 60);
/// Songs one hears most: so many in a column, and at most two of them.
const HOT: usize = 6;
/// Albums on the shelf.
const SHELF: usize = 14;
/// This close to its end more of the list of albums is asked for.
const NEAR_END: f32 = 300.;
/// How wide a page is from which something else is beside the songs, from
/// which that is wider, and from which there are two columns of songs.
const BESIDE: f32 = 640.;
const ROOMY: f32 = 860.;
const TWO_COLUMNS: f32 = 1180.;
/// Rows drawn while nothing is known.
const PENDING: usize = 12;
/// More years than this can be chosen from.
const YEARS: usize = 3;
const FADE: Duration = Duration::from_millis(200);
const TABS: [&str; 4] = ["主页", "歌曲", "专辑", "简介"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Songs,
    Albums,
    About,
}

const ORDER: [Tab; 4] = [Tab::Home, Tab::Songs, Tab::Albums, Tab::About];

/// The tab the next page of an artist opens with.
struct OpenAt(ArtistId, Tab);

impl Global for OpenAt {}

/// Opens the page of an artist at the albums.
pub fn go_to_albums(id: ArtistId, cx: &mut App) {
    cx.set_global(OpenAt(id, Tab::Albums));
    navigator::go(Route::Artist(id), cx);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SongOrder {
    /// The only one the service has.
    Hot,
    New,
    Old,
    Name,
}

const SONG_ORDERS: [(SongOrder, &str); 4] = [
    (SongOrder::Hot, "最热"),
    (SongOrder::New, "最新"),
    (SongOrder::Old, "最早"),
    (SongOrder::Name, "歌名"),
];

impl SongOrder {
    fn sorting(self) -> Option<Sorting> {
        let by = |by, from_end| Some(Sorting { by, from_end });
        match self {
            Self::Hot => None,
            Self::New => by(TrackColumn::Released, false),
            Self::Old => by(TrackColumn::Released, true),
            Self::Name => by(TrackColumn::Title, false),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AlbumOrder {
    New,
    Old,
    Name,
}

const ALBUM_ORDERS: [(AlbumOrder, &str); 3] = [
    (AlbumOrder::New, "最新"),
    (AlbumOrder::Old, "最早"),
    (AlbumOrder::Name, "名字"),
];

/// Which albums are shown, and in what order.
#[derive(Debug, Clone, PartialEq)]
struct Choice {
    /// What it is called: the service has kinds of its own.
    kind: Option<SharedString>,
    year: Option<i16>,
    order: AlbumOrder,
}

impl Choice {
    const ALL: Self = Self {
        kind: None,
        year: None,
        order: AlbumOrder::New,
    };
}

struct Shown {
    albums: Rc<[AlbumSummary]>,
    /// For how many albums and which choice this was worked out.
    of: (usize, Choice),
}

pub struct ArtistPage {
    id: ArtistId,
    artist: Load<Arc<Artist>>,
    hot: Option<Group>,
    songs: Entity<Pieces<Song>>,
    list: Option<Entity<SongList>>,
    /// How many songs the list has been told of.
    listed: usize,
    order: SongOrder,
    find: Entity<InputState>,
    albums: Entity<Pieces<AlbumSummary>>,
    choice: Choice,
    shown: Option<Shown>,
    /// When other albums were chosen.
    changed: Option<Instant>,
    similar: Load<Vec<ArtistSummary>>,
    photo: Option<(Artwork, Entity<Photo>)>,
    tab: Tab,
    turned: Option<Instant>,
    /// Where the tabs are when they have come up to the top bar.
    tabs_at: Rc<Cell<Option<Pixels>>>,
    shows_playing: bool,
    scroll: PageScroll,
    asking: [Task<()>; 2],
}

impl ArtistPage {
    pub fn new(id: ArtistId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, collection) = {
            let services = services(cx);
            (services.playback.clone(), services.collection.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder("找歌或专辑"));
        cx.observe(&find, |this, find, cx| {
            let words = find.read(cx).value();
            if let Some(list) = &this.list {
                list.update(cx, |list, cx| list.look_for(words, cx));
            }
            this.songs_came(cx);
            cx.notify();
        })
        .detach();
        let songs = cx.new(|_| {
            Pieces::new(
                |song: &Song| song.id.0,
                move |from, cx| services(cx).backend().artist_songs(id, from),
            )
        });
        let albums = cx.new(|_| {
            Pieces::new(
                |album: &AlbumSummary| album.id.0,
                move |from, cx| services(cx).backend().artist_albums(id, from),
            )
        });
        cx.observe(&songs, |this, _, cx| this.songs_came(cx))
            .detach();
        cx.observe(&albums, |_, _, cx| cx.notify()).detach();
        let tab = match cx.try_global::<OpenAt>() {
            Some(OpenAt(at, tab)) if *at == id => *tab,
            _ => Tab::Home,
        };
        if cx.has_global::<OpenAt>() {
            cx.remove_global::<OpenAt>();
        }
        let mut this = Self {
            id,
            artist: Load::default(),
            hot: None,
            songs,
            list: None,
            listed: 0,
            order: SongOrder::Hot,
            find,
            albums,
            choice: Choice::ALL,
            shown: None,
            changed: None,
            similar: Load::default(),
            photo: None,
            tab,
            turned: None,
            tabs_at: Rc::default(),
            shows_playing: false,
            scroll: PageScroll::new(),
            asking: [Task::ready(()), Task::ready(())],
        };
        this.load(cx);
        this
    }

    // Getting it.

    fn load(&mut self, cx: &mut Context<Self>) {
        self.artist.begin();
        cx.notify();
        let services = services(cx);
        let profile = services.engine.profile();
        let is_new = self.artist.value().is_none();
        let kept = is_new.then(|| profile.cached(CacheKey::artist(self.id)));
        let answer = services.backend().artist(self.id);
        let id = self.id;
        self.asking[0] = cx.spawn(async move |this, cx| {
            let answer = common::ask(kept, answer, |artist| {
                let _ = this.update(cx, |this, cx| {
                    this.show(artist, cx);
                    this.artist.begin();
                });
            });
            let answer = answer.await;
            if let Ok(artist) = &answer {
                drop(profile.cache(CacheKey::artist(id), artist.clone()));
            }
            let _ = this.update(cx, |this, cx| {
                network::heard(&answer, cx);
                match answer {
                    Ok(artist) => this.show(artist, cx),
                    Err(error) => {
                        if common::is_gone(&error) {
                            this.artist.clear();
                        } else if this.artist.value().is_some() {
                            common::stale(&error, cx);
                        }
                        this.artist.finish(Err(error));
                    }
                }
                cx.notify();
            });
        });
        if self.albums.read(cx).items.is_empty() {
            self.albums.update(cx, |albums, cx| albums.retry(cx));
        }
        if self.similar.value().is_none() {
            self.ask_for_similar(cx);
        }
    }

    fn ask_for_similar(&mut self, cx: &mut Context<Self>) {
        self.similar.begin();
        let answer = services(cx).backend().similar_artists(self.id);
        self.asking[1] = cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.similar.finish(answer);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn show(&mut self, artist: Artist, cx: &mut Context<Self>) {
        let source = self.source(&artist);
        self.hot = Some(Group::new(
            artist.top_songs.iter().cloned().map(Arc::new),
            source,
        ));
        let is_same = (self.photo.as_ref()).is_some_and(|(photo, _)| *photo == artist.photo);
        if !is_same {
            self.photo = (artist.photo != Artwork::None).then(|| {
                let photo = cx.new(|cx| Photo::new(&artist.photo, cx));
                cx.observe(&photo, |_, _, cx| cx.notify()).detach();
                (artist.photo.clone(), photo)
            });
        }
        self.artist = Load::ready(Arc::new(artist));
        if self.tab == Tab::Songs {
            self.want_songs(cx);
        }
        cx.notify();
    }

    fn source(&self, artist: &Artist) -> Source {
        Source {
            origin: Origin::Artist(self.id),
            name: artist.summary.name.clone(),
            scene: Scene::Elsewhere,
        }
    }

    /// Nothing but the whole list can be put in order or looked through, so all
    /// of it is asked for once somebody wants to see it.
    fn want_songs(&mut self, cx: &mut Context<Self>) {
        self.songs.update(cx, |songs, cx| songs.all(cx));
        self.songs_came(cx);
    }

    fn songs_came(&mut self, cx: &mut Context<Self>) {
        let Some(artist) = self.artist.value() else {
            return;
        };
        let songs = self.songs.read(cx);
        if songs.is_pending() || (songs.items.is_empty() && !songs.is_whole()) {
            cx.notify();
            return;
        }
        let (is_whole, all) = (songs.is_whole(), songs.count());
        let is_coming = !is_whole && songs.error().is_none();
        let awaited = is_coming.then(|| all.unwrap_or(artist.song_count as usize));
        // Rows in an order of their own would jump about with every piece, so
        // the list gets the rest of them together.
        let is_ordered = self.order != SongOrder::Hot && self.list.is_some();
        if self.listed != songs.items.len() && (is_whole || !is_ordered) {
            self.listed = songs.items.len();
            let known = songs.items.clone();
            let entries: Arc<[Entry]> = known
                .iter()
                .map(|song| Entry::from(Arc::new(song.clone())))
                .collect();
            let shared = services(cx).songs.clone();
            shared.update(cx, |songs, cx| songs.add(known, cx));
            match &self.list {
                Some(list) => list.update(cx, |list, cx| list.replace(entries, cx)),
                None => {
                    let spec = self.spec(artist);
                    let (words, order) = (self.find.read(cx).value(), self.order);
                    let list = cx.new(|cx| {
                        let mut list = SongList::new(entries, spec, self.scroll.clone(), cx);
                        list.put_in_order(order.sorting(), cx);
                        list.look_for(words, cx);
                        list
                    });
                    cx.observe(&list, |_, _, cx| cx.notify()).detach();
                    self.list = Some(list);
                }
            }
        }
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.await_more(awaited, cx));
            if self.shows_playing && is_whole {
                self.shows_playing = false;
                list.read(cx).show_playing(cx);
            }
        }
        cx.notify();
    }

    fn spec(&self, artist: &Artist) -> ListSpec {
        let mut spec = ListSpec::new(self.source(artist));
        spec.hosts = Some([self.id].into());
        spec.columns = Rc::new(|_, _| {
            use TrackColumn::*;
            vec![Index, Cover, Title, Guests, Album, Like, Released, Duration]
        });
        spec.dense = true;
        spec.sortable = false;
        spec
    }

    // What the header and the tabs offer.

    fn is_playing(&self, cx: &App) -> bool {
        let playback = services(cx).playback.read(cx);
        playback.is_from(Origin::Artist(self.id)) && playback.is_playing()
    }

    fn play(&self, cx: &mut App) {
        if let Some(hot) = &self.hot {
            hot.toggle(cx);
        }
    }

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.set_shown(tab == Tab::Songs, cx));
        }
        if tab == Tab::Songs {
            self.want_songs(cx);
        }
        self.rest_at_tabs();
        cx.notify();
    }

    /// Other content begins at its top: the tabs stay under the top bar if
    /// they were beyond it.
    fn rest_at_tabs(&self) {
        if let Some(at) = self.tabs_at.get() {
            self.scroll.rest_at(at);
        }
    }

    fn put_in_order(&mut self, order: SongOrder, cx: &mut Context<Self>) {
        self.order = order;
        if let Some(list) = &self.list {
            list.update(cx, |list, cx| list.put_in_order(order.sorting(), cx));
        }
        self.songs_came(cx);
        self.rest_at_tabs();
    }

    fn choose(&mut self, change: impl FnOnce(&mut Choice), cx: &mut Context<Self>) {
        let mut choice = self.choice.clone();
        change(&mut choice);
        if choice == self.choice {
            return;
        }
        if choice != Choice::ALL {
            self.albums.update(cx, |albums, cx| albums.all(cx));
        }
        self.choice = choice;
        self.changed = Some(Instant::now());
        self.rest_at_tabs();
        cx.notify();
    }

    // Drawing.

    fn hero(
        &mut self,
        artist: &Artist,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let page = page_width(window, cx);
        let summary = &artist.summary;
        let letters: usize = (summary.name.chars())
            .map(|letter| if letter > '\u{ff}' { 2 } else { 1 })
            .sum();
        let (is_wide, is_long) = (letters > 12, letters > 22);
        let height = hero_height(artist.photo != Artwork::None, page);
        let photo = self.photo.as_ref().map(|(_, photo)| photo.clone());
        let photo = photo.and_then(|photo| {
            let shape = Shape {
                width: photo::width(page),
                height: height + px(metrics::TOP_BAR),
                is_wide,
                is_cut: PageRoom::get(cx).right > px(0.),
                is_dark: cx.theme().is_dark(),
                ground: cx.theme().window,
            };
            photo.update(cx, |photo, cx| photo.draw(shape, window, cx))
        });
        let photo = photo.map(|photo| {
            div()
                .absolute()
                .top(px(-metrics::TOP_BAR))
                .right_0()
                .child(photo)
        });

        let is_empty = is_empty(artist);
        let kept = {
            let shelf = services(cx).collection.read(cx).shelf::<ArtistSummary>();
            account::is_signed_in(cx) && shelf.changed(self.id.0).unwrap_or(artist.followed)
        };
        let (label, icon) = if self.is_playing(cx) {
            ("暂停", IconName::PauseFilled)
        } else {
            ("播放热门", IconName::PlayFilled)
        };
        let play = Button::new("play-hot", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .min_width(px(102.))
            .disabled(is_empty)
            .on_click(cx.listener(|this, _, _, cx| this.play(cx)));
        let (label, icon) = if kept {
            ("已关注", IconName::UserCheck)
        } else {
            ("关注", IconName::UserPlus)
        };
        let follow = {
            let artist = summary.clone();
            Button::new("follow", label)
                .icon(icon)
                .locked(account::locked(Act::Follow, cx))
                .on_click(move |_, _, cx| collection::keep(artist.clone(), !kept, cx))
        };
        let thing = Thing::from(summary);
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip("更多"),
            move |_, cx| things::menu(&thing, cx),
        );

        let theme = cx.theme();
        let aliases: Vec<&str> = artist.aliases.iter().map(|alias| &**alias).collect();
        let alias = (!aliases.is_empty()).then(|| {
            div()
                .mt(px(-2.))
                .truncate()
                .text_size(theme.text_emphasis)
                .text_color(theme.text_secondary)
                .child(aliases.join(" / "))
        });
        let text = theme.text;
        let introduction = artist.introduction.clone().map(|introduction| {
            // Paragraphs would leave the two lines there are half empty.
            let words = introduction.split_whitespace().collect::<Vec<_>>();
            let words = div()
                .id("introduction")
                .max_w(px(460.))
                .line_height(relative(1.55))
                .text_color(theme.text_secondary)
                .text_ellipsis()
                .line_clamp(2)
                .cursor_pointer()
                .hover(move |style| style.text_color(text))
                .on_click(cx.listener(|this, _, _, cx| this.turn_to(Tab::About, cx)))
                .child(SharedString::from(words.join(" ")));
            tipped("introduction-tip", "看完整的简介", words)
        });
        let albums = self.albums.read(cx).count();
        let albums = albums.unwrap_or(summary.album_count as usize);
        let numbers = format!(
            "{} 首歌  ·  {} 张专辑",
            thousands(artist.song_count as usize),
            thousands(albums)
        );
        let title = div()
            .relative()
            .font_weight(FontWeight::BOLD)
            .line_height(relative(1.2))
            .text_ellipsis()
            .line_clamp(2)
            .child(self.scroll.title_marker())
            .map(|title| {
                if is_long {
                    title.max_w(px(620.)).text_size(px(28.))
                } else {
                    title.text_size(px(46.))
                }
            })
            .child(SharedString::from(summary.name.clone()));
        div()
            .relative()
            .min_h(height)
            .px(px(metrics::GUTTER))
            .pt(px(18.))
            .pb(px(24.))
            .flex()
            .items_end()
            .children(photo)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.accent)
                            .child("歌手"),
                    )
                    .child(title)
                    .children(alias)
                    .children(introduction)
                    .child(
                        div()
                            .text_size(theme.text_small)
                            .text_color(theme.text_tertiary)
                            .child(numbers),
                    )
                    .child(
                        div()
                            .pt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(play)
                            .child(follow)
                            .child(more),
                    ),
            )
    }

    fn tab_row(&self, artist: &Artist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = ORDER.iter().position(|tab| *tab == self.tab);
        let songs = self.songs.read(cx).count();
        let songs = songs.unwrap_or(artist.song_count as usize);
        let albums = self.albums.read(cx).count();
        let albums = albums.unwrap_or(artist.summary.album_count as usize);
        let mut row = Tabs::new("tabs", selected.unwrap_or(0))
            .items(TABS)
            .count(1, thousands(songs))
            .count(2, thousands(albums))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |index, _, cx| this.update(cx, |this, cx| this.turn_to(ORDER[index], cx))
            });
        row = match self.tab {
            Tab::Songs => row.tools(self.song_tools(cx)),
            Tab::Albums if albums > 1 => row.tools(self.album_tools(cx)),
            _ => row,
        };
        // Where they stick when one goes to another tab from further down.
        let (at, scroll) = (self.tabs_at.clone(), self.scroll.clone());
        common::section()
            .relative()
            .child(
                canvas(
                    move |bounds, _, _| {
                        at.set(Some(bounds.top() + scroll.offset() - px(metrics::TOP_BAR)));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(row)
    }

    fn song_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = (SONG_ORDERS.iter()).position(|(order, _)| *order == self.order);
        let this = cx.entity();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                Select::new("song-order", selected.unwrap_or(0))
                    .quiet()
                    .options(SONG_ORDERS.map(|(_, name)| SelectOption::new(name)))
                    .on_change(move |index, _, cx| {
                        this.update(cx, |this, cx| this.put_in_order(SONG_ORDERS[index].0, cx));
                    }),
            )
            .child(FindField::new("find", &self.find))
    }

    fn album_tools(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let calendar = Calendar::now();
        let albums = self.albums.read(cx);
        let is_whole = albums.is_whole();
        let mut years: Vec<(i16, usize)> = Vec::new();
        for at in albums.items.iter().filter_map(|album| album.released_at) {
            let year = calendar.day(at).year();
            match years.iter_mut().find(|(other, _)| *other == year) {
                Some((_, count)) => *count += 1,
                None => years.push((year, 1)),
            }
        }
        years.sort_by_key(|(year, _)| std::cmp::Reverse(*year));
        let by_year = (years.len() > YEARS).then(|| {
            let selected = years
                .iter()
                .position(|(year, _)| Some(*year) == self.choice.year);
            let all = SelectOption::new("全部年份");
            let options = years.iter().map(|(year, count)| {
                let option = SelectOption::new(format!("{year} 年"));
                if is_whole {
                    option.detail(count.to_string())
                } else {
                    option
                }
            });
            let this = cx.entity();
            let options: Vec<_> = [all].into_iter().chain(options).collect();
            Select::new("album-year", selected.map_or(0, |at| at + 1))
                .quiet()
                .options(options)
                .on_change(move |index, _, cx| {
                    let year = index.checked_sub(1).map(|at| years[at].0);
                    this.update(cx, |this, cx| this.choose(|choice| choice.year = year, cx));
                })
        });
        let selected = (ALBUM_ORDERS.iter()).position(|(order, _)| *order == self.choice.order);
        let this = cx.entity();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .children(by_year)
            .child(
                Select::new("album-order", selected.unwrap_or(0))
                    .quiet()
                    .options(ALBUM_ORDERS.map(|(_, name)| SelectOption::new(name)))
                    .on_change(move |index, _, cx| {
                        let order = ALBUM_ORDERS[index].0;
                        this.update(cx, |this, cx| {
                            this.choose(|choice| choice.order = order, cx);
                        });
                    }),
            )
    }

    fn body(&mut self, artist: &Artist, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let body = match self.tab {
            Tab::Home => self.home(artist, window, cx),
            Tab::Songs => self.all_songs(cx),
            Tab::Albums => self.all_albums(window, cx),
            Tab::About => self.about(artist, window, cx),
        };
        let body = div().pt(px(6.)).child(body);
        common::come(body, self.turned, window, cx)
    }

    fn home(&mut self, artist: &Artist, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = page_width(window, cx).as_f32();
        let calendar = Calendar::now();
        let to = |tab: Tab, cx: &mut Context<Self>| {
            let this = cx.entity();
            move |_: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.turn_to(tab, cx))
        };
        let hot = self.hot.clone().map(|hot| {
            let columns = if page >= TWO_COLUMNS { 2 } else { 1 };
            let rows: Vec<_> = (0..hot.picks.len().min(HOT * columns))
                .map(|at| {
                    let song = &hot.picks[at].song;
                    let row = hot.row(at, window, cx).rank(at as u32 + 1);
                    // The artist goes without saying, the others do not.
                    if song.artists.len() > 1 {
                        row
                    } else {
                        row.artists(album_link(song))
                    }
                })
                .collect();
            let mut rows = rows.into_iter();
            let columns: Vec<_> = (0..columns)
                .map(|_| {
                    let column: Vec<_> = rows.by_ref().take(HOT).collect();
                    div().flex_1().min_w_0().children(column)
                })
                .collect();
            let songs = div()
                .mx(px(metrics::GUTTER - 6.))
                .flex()
                .gap(px(20.))
                .children(columns);
            let section = Section::new("hot", "热门歌曲").child(songs);
            if artist.song_count as usize > HOT {
                section.more("查看全部", to(Tab::Songs, cx))
            } else {
                section
            }
        });

        let albums = self.albums.read(cx);
        let failed = albums.error().is_some() && albums.items.is_empty();
        let (is_pending, all) = (albums.is_pending(), albums.items.clone());
        let beside = if page >= ROOMY { 308. } else { 256. };
        let latest =
            (page >= BESIDE && (is_pending || !all.is_empty())).then(|| {
                let width = px(beside - metrics::GUTTER);
                let card = match all.first() {
                    Some(album) => {
                        let kind = kind(album.kind.as_ref());
                        let details = match album.released_at {
                            Some(at) => format!("{} · {kind}", calendar.date(at)),
                            None => kind.to_string(),
                        };
                        let card = cards::album(album, CardShape::Square, width, window, cx);
                        let card = card.details(details);
                        let is_new = album.released_at.is_some_and(|at| {
                            calendar.days_since(at) < (FRESH.as_secs() / 86_400) as i32
                        });
                        if is_new { card.badge("新") } else { card }
                    }
                    None => Card::loading(CardShape::Square, width, 0),
                };
                // The section has the margin of a page, of which there is none
                // between two columns.
                div().flex_none().w(px(beside)).child(
                    div().ml(px(-metrics::GUTTER)).child(
                        Section::new("latest", "最新发行")
                            .child(div().px(px(metrics::GUTTER)).child(card)),
                    ),
                )
            });
        let top = div()
            .flex()
            .items_start()
            .child(div().flex_1().min_w_0().children(hot))
            .children(latest);

        let more_albums = if failed {
            let albums = self.albums.clone();
            let retry = move |_: &mut Window, cx: &mut App| {
                albums.update(cx, |albums, cx| albums.retry(cx));
            };
            let failed = common::part_failed("专辑没能加载出来", retry);
            Some(Section::new("albums", "专辑").child(failed))
        } else if is_pending {
            Some(Section::new("albums", "专辑").child(pending_shelf(CardShape::Square)))
        } else if all.len() > 1 {
            let shown: Vec<_> = all.into_iter().take(SHELF).collect();
            let shelf = Shelf::new("albums", shown.len(), move |at, width, window, cx| {
                let album = &shown[at];
                cards::album(album, CardShape::Square, width, window, cx)
                    .details(year_and_kind(album, &Calendar::now()))
                    .into_any_element()
            });
            Some(
                Section::new("albums", "专辑")
                    .more("查看全部", to(Tab::Albums, cx))
                    .child(shelf),
            )
        } else {
            None
        };

        let similar = match (self.similar.value(), self.similar.error()) {
            (_, Some(_)) => {
                let this = cx.entity();
                let retry = move |_: &mut Window, cx: &mut App| {
                    this.update(cx, |this, cx| this.ask_for_similar(cx));
                };
                let failed = common::part_failed("相似歌手没能加载出来", retry);
                Some(Section::new("similar", "相似歌手").child(failed))
            }
            (None, None) => {
                Some(Section::new("similar", "相似歌手").child(pending_shelf(CardShape::Round)))
            }
            (Some(similar), None) if similar.is_empty() => None,
            (Some(similar), None) => {
                let similar = similar.clone();
                let shelf = Shelf::new("similar", similar.len(), move |at, width, window, cx| {
                    cards::artist(&similar[at], width, window, cx).into_any_element()
                });
                let shelf = shelf.shape(CardShape::Round);
                Some(Section::new("similar", "相似歌手").child(shelf))
            }
        };
        div().child(top).children(more_albums).children(similar)
    }

    fn all_songs(&self, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(list) = &self.list {
            let failed = self.songs.read(cx).error().is_some();
            let failed = failed.then(|| pieces::end_row(&self.songs, cx));
            return div().child(list.clone()).children(failed.flatten());
        }
        let songs = self.songs.read(cx);
        if songs.error().is_some() {
            let songs = self.songs.clone();
            let retry = move |_: &mut Window, cx: &mut App| {
                songs.update(cx, |songs, cx| songs.retry(cx));
            };
            return div().child(common::part_failed("歌曲没能加载出来", retry));
        }
        if songs.is_whole() {
            return div().child(Message::new(IconName::Music, "还没有歌"));
        }
        div().child(pending_songs(&self.scroll))
    }

    /// The albums that were chosen, worked out again only when there are more
    /// or others are wanted.
    fn chosen(&mut self, cx: &App) -> Rc<[AlbumSummary]> {
        let all = &self.albums.read(cx).items;
        let of = (all.len(), self.choice.clone());
        if let Some(shown) = self.shown.as_ref().filter(|shown| shown.of == of) {
            return shown.albums.clone();
        }
        let calendar = Calendar::now();
        let choice = &self.choice;
        let is_chosen = |album: &&AlbumSummary| {
            let year = || Some(calendar.day(album.released_at?).year());
            (choice.kind.as_ref()).is_none_or(|it| *it == kind(album.kind.as_ref()))
                && (choice.year).is_none_or(|wanted| year() == Some(wanted))
        };
        let mut albums: Vec<AlbumSummary> = all.iter().filter(is_chosen).cloned().collect();
        match choice.order {
            // That is the order of the service, but not to the day.
            AlbumOrder::New => {
                albums.sort_by_key(|album| std::cmp::Reverse(album.released_at));
            }
            AlbumOrder::Old => {
                albums.sort_by_key(|album| (album.released_at.is_none(), album.released_at));
            }
            AlbumOrder::Name => crate::song_list::sort_by_name(&mut albums, |album| &album.title),
        }
        let albums: Rc<[AlbumSummary]> = albums.into();
        self.shown = Some(Shown {
            albums: albums.clone(),
            of,
        });
        albums
    }

    fn all_albums(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let shown = self.chosen(cx);
        let albums = self.albums.read(cx);
        if albums.items.is_empty() {
            if albums.error().is_some() {
                let albums = self.albums.clone();
                let retry = move |_: &mut Window, cx: &mut App| {
                    albums.update(cx, |albums, cx| albums.retry(cx));
                };
                return div().child(common::part_failed("专辑没能加载出来", retry));
            }
            if albums.is_whole() {
                return div().child(Message::new(IconName::Disc, "还没有专辑"));
            }
            return div().child(CardGrid::new(CardShape::Square, 12, |at, width, _, _| {
                Card::loading(CardShape::Square, width, at).into_any_element()
            }));
        }
        let kinds = self.kinds(cx);
        let body = if shown.is_empty() && self.albums.read(cx).is_whole() {
            let year = self.choice.year.map(|year| format!("{year} 年"));
            let kind = self.choice.kind.clone().unwrap_or("专辑".into());
            let this = cx.entity();
            let reset = Button::new("all-albums", "看全部专辑").on_click(move |_, _, cx| {
                this.update(cx, |this, cx| {
                    this.choose(|choice| (choice.kind, choice.year) = (None, None), cx);
                });
            });
            let none = Message::new(
                IconName::Disc,
                format!("{}没有{kind}", year.unwrap_or_default()),
            );
            div().child(none.action(reset))
        } else {
            let names = shown.clone();
            let grid = CardGrid::new(
                CardShape::Square,
                shown.len(),
                move |at, width, window, cx| {
                    let album = &shown[at];
                    cards::album(album, CardShape::Square, width, window, cx)
                        .details(year_and_kind(album, &Calendar::now()))
                        .into_any_element()
                },
            )
            .titles(move |at| names[at].title.clone().into());
            div()
                .child(grid)
                .children(pieces::at_end(&self.albums, px(NEAR_END), cx))
                .children(pieces::end_row(&self.albums, cx))
        };
        let part = self.changed.map_or(1., |at| {
            motion::since(at, FADE, gpui_base::Easing::EaseOut, window, cx)
        });
        div()
            .children(kinds)
            .child(body.when(part < 1., |body| body.opacity(part)))
    }

    /// The kinds there are, to choose from.
    fn kinds(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        const USUAL: [&str; 3] = ["专辑", "EP", "单曲"];
        let albums = self.albums.read(cx);
        let is_whole = albums.is_whole();
        let mut kinds: Vec<(SharedString, usize)> = Vec::new();
        for album in &albums.items {
            let name = kind(album.kind.as_ref());
            match kinds.iter_mut().find(|(other, _)| *other == name) {
                Some((_, count)) => *count += 1,
                None => kinds.push((name, 1)),
            }
        }
        if kinds.len() < 2 {
            return None;
        }
        let place = |name: &str| USUAL.iter().position(|usual| *usual == name);
        kinds.sort_by_key(|(name, _)| place(name).unwrap_or(USUAL.len()));
        let chosen = self.choice.kind.clone();
        let all = (None, "全部".into(), None);
        let kinds = kinds.into_iter().map(|(name, count)| {
            let count = is_whole.then(|| thousands(count));
            (Some(name.clone()), name, count)
        });
        let chips = [all].into_iter().chain(kinds).map(|(value, name, count)| {
            let this = cx.entity();
            let chip = Chip::new(name.clone(), name).chosen(chosen == value);
            let chip = match count {
                Some(count) => chip.count(count),
                None => chip,
            };
            chip.on_click(move |_, _, cx| {
                let value = value.clone();
                this.update(cx, |this, cx| this.choose(|choice| choice.kind = value, cx));
            })
        });
        Some(
            div()
                .px(px(metrics::GUTTER))
                .pt(px(6.))
                .pb(px(18.))
                .flex()
                .flex_wrap()
                .gap(px(8.))
                .children(chips.collect::<Vec<_>>()),
        )
    }

    fn about(&self, artist: &Artist, window: &Window, cx: &App) -> gpui::Div {
        let introduction = artist.introduction.clone();
        let mut facts = Facts::new(introduction.map_or("还没有简介。".into(), SharedString::from));
        if !artist.aliases.is_empty() {
            let aliases: Vec<&str> = artist.aliases.iter().map(|alias| &**alias).collect();
            facts = facts.fact("别名", aliases.join(" / "));
        }
        let albums = self.albums.read(cx);
        let count = albums.count();
        let count = count.unwrap_or(artist.summary.album_count as usize);
        facts = facts
            .fact(
                "歌曲",
                format!("{} 首", thousands(artist.song_count as usize)),
            )
            .fact("专辑", format!("{} 张", thousands(count)));
        let dated = albums.items.iter().filter(|it| it.released_at.is_some());
        if albums.is_whole()
            && let Some(first) = dated.min_by_key(|album| album.released_at)
        {
            let (id, year) = (first.id, first.released_at);
            let year = year.map(|at| Calendar::now().day(at).year());
            let link = LinkText::new("first-album")
                .link(first.title.clone(), move |_, cx| {
                    navigator::go(Route::Album(id), cx);
                })
                .text(format!("，{}", year.unwrap_or_default()));
            facts = facts.fact("最早的发行", link);
        }
        div().child(facts.draw(window, cx))
    }
}

fn hero_height(has_photo: bool, page: Pixels) -> Pixels {
    px(match (has_photo, page >= px(TWO_COLUMNS)) {
        (false, _) => 220.,
        (true, false) => 316.,
        (true, true) => 372.,
    })
}

fn is_empty(artist: &Artist) -> bool {
    artist.song_count == 0 && artist.top_songs.is_empty()
}

fn album_link(song: &Song) -> LinkText {
    let album = song.album.id;
    LinkText::new("album").link(song.album.name.clone(), move |_, cx| {
        navigator::go(Route::Album(album), cx);
    })
}

fn pending_shelf(shape: CardShape) -> impl IntoElement {
    Shelf::new("pending-shelf", 8, move |at, width, _, _| {
        Card::loading(shape, width, at).into_any_element()
    })
    .shape(shape)
}

fn pending_songs(scroll: &PageScroll) -> impl IntoElement + use<> {
    TrackTable::new("pending", PENDING, scroll, |index, _, _| {
        TrackRow::loading(index, index)
    })
    .columns(|_| {
        use TrackColumn::*;
        vec![Index, Cover, Title, Album, Like, Released, Duration]
    })
    .dense()
}

/// The page while nothing is known: everything where it will be.
fn pending(window: &Window, cx: &App) -> impl IntoElement + use<> {
    let page = page_width(window, cx);
    let line = |width: f32, height: f32| Skeleton::new().w(px(width)).h(px(height)).rounded_full();
    let button = |width: f32| Skeleton::new().w(px(width)).h(px(32.)).rounded(px(8.));
    let hero = div()
        .h(hero_height(true, page))
        .px(px(metrics::GUTTER))
        .pb(px(24.))
        .flex()
        .flex_col()
        .justify_end()
        .gap(px(16.))
        .child(line(32., 9.))
        .child(line(240., 28.))
        .child(line(340., 10.))
        .child(line(140., 9.))
        .child(
            div()
                .pt(px(4.))
                .flex()
                .gap(px(8.))
                .child(button(102.))
                .child(button(84.)),
        );
    let songs = div()
        .mx(px(metrics::GUTTER - 6.))
        .children((0..HOT).map(SongRow::loading));
    div()
        .child(hero)
        .child(common::section().child(Tabs::new("tabs", 0).items(TABS).divider(true)))
        .child(
            div()
                .pt(px(6.))
                .child(Section::new("hot", "热门歌曲").child(songs))
                .child(Section::new("albums", "专辑").child(pending_shelf(CardShape::Square))),
        )
}

impl Page for ArtistPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).artist.value()?.summary.clone();
        let size = px(HEADLINE_COVER);
        let cover = artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
        let page = this.clone();
        Some(Headline {
            title: summary.name.into(),
            cover,
            playing: this.read(cx).is_playing(cx),
            play: Some(Rc::new(move |_, cx| {
                let hot = page.read(cx).hot.clone();
                if let Some(hot) = hot {
                    hot.toggle(cx);
                }
            })),
        })
    }

    fn show_playing(this: &Entity<Self>, cx: &mut App) {
        this.update(cx, |this, cx| {
            this.turn_to(Tab::Songs, cx);
            match &this.list {
                Some(list) if this.songs.read(cx).is_whole() => list.read(cx).show_playing(cx),
                _ => this.shows_playing = true,
            }
        });
    }
}

impl Render for ArtistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("artist", self.id.0), &self.scroll);
        let page = match self.artist.value().cloned() {
            Some(artist) => {
                let summary = &artist.summary;
                // Its colour is taken from the square picture, which is asked
                // for here because nothing else on the page may show it.
                let size = px(HEADLINE_COVER);
                artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
                let tint = artwork::palette(&summary.artwork, summary.id.0, cx)
                    .map(|palette| palette.vibrant);
                let frame = frame.tint(tint).child(self.hero(&artist, window, cx));
                if is_empty(&artist) {
                    let none = Message::new(IconName::MicVocal, "还没有歌")
                        .text("关注之后，发了新歌会出现在收藏里");
                    frame.child(none)
                } else {
                    let mut frame = frame
                        .child(self.tab_row(&artist, cx))
                        .child(self.body(&artist, window, cx));
                    if let Some(list) = self.list.clone() {
                        if self.tab == Tab::Songs {
                            frame = frame.guide(list.read(cx).guide(cx));
                        }
                        for floating in SongList::above(&list, window, cx) {
                            frame = frame.above(floating);
                        }
                    }
                    frame
                }
            }
            None => match self.artist.phase() {
                Phase::Failed(error) => {
                    let gone = Message::new(IconName::MicVocal, "找不到这位歌手")
                        .text("这个页面可能已经不在了");
                    let this = cx.entity().downgrade();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| this.load(cx));
                    };
                    frame.child(common::trouble(error, gone, retry))
                }
                _ => frame.child(pending(window, cx)),
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
