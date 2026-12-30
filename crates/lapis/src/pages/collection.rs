//! The user's saved albums, followed artists, saved playlists and subscribed
//! podcasts. Anything new since the user last looked is shown first.

use std::collections::{HashMap, HashSet};
use std::iter;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, IntoElement, Pixels, Render,
    SharedString, Task, Window, div, prelude::*, px,
};
use gpui_base::Easing;
use gpui_base::input::InputState;
use lapis_find::Query;
use lapis_model::{
    AlbumSummary, ArtistId, ArtistSummary, Episode, Error, Load, Phase, PlaylistKind,
    PlaylistSummary, PodcastSummary,
};
use lapis_store::Collected as Piece;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    ActiveTheme, Button, Card, CardGrid, CardShape, ComponentMeta, ComponentUse, CoverArt,
    FindField, IconName, ListHeader, Message, PageFrame, PageScroll, Section, Select, SelectOption,
    Shelf, Tabs, component_meta, metrics, motion, page_width,
};

use super::common;
use crate::data::collection;
use crate::playing::playback::Turned;
use crate::search;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::sort_by_name;
use crate::text;
use crate::things::song_marks::names;
use crate::things::{self, Thing};
use crate::things::{cards, episodes};
use crate::words;

static META: ComponentMeta = component_meta!("CollectionPage");

/// Duration of the fade-out of a removed card, of the other cards closing the
/// gap, and of the fade after a change of order.
const FADE: Duration = Duration::from_millis(140);
const SLIDE: Duration = Duration::from_millis(300);
const CHANGE: Duration = Duration::from_millis(200);
/// Maximum number of new albums per artist, and of new episodes in total.
const RELEASES: usize = 3;
const EPISODES: usize = 6;
/// Minimum page widths for two and three columns of new episodes.
const TWO_COLUMNS: f32 = 760.;
const THREE_COLUMNS: f32 = 1180.;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Tab {
    Albums,
    Artists,
    Playlists,
    Podcasts,
}

const TABS: [Tab; 4] = [Tab::Albums, Tab::Artists, Tab::Playlists, Tab::Podcasts];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    /// The order of the service: most recently saved first.
    Lately,
    Released,
    Artist,
    Updated,
    Name,
}

impl Tab {
    fn label(self) -> &'static str {
        match self {
            Self::Albums => text::common::album(),
            Self::Artists => text::common::artist(),
            Self::Playlists => text::common::playlist(),
            Self::Podcasts => text::common::podcast(),
        }
    }

    fn find(self) -> &'static str {
        match self {
            Self::Albums => text::collection::find_albums(),
            Self::Artists => text::collection::find_artists(),
            Self::Playlists => text::collection::find_playlists(),
            Self::Podcasts => text::collection::find_podcasts(),
        }
    }

    fn shape(self) -> CardShape {
        match self {
            Self::Artists => CardShape::Round,
            _ => CardShape::Square,
        }
    }

    /// The available orders, starting with the default.
    fn orders(self) -> &'static [Order] {
        match self {
            Self::Albums => &[Order::Lately, Order::Released, Order::Artist, Order::Name],
            Self::Artists => &[Order::Lately, Order::Name],
            Self::Playlists => &[Order::Lately, Order::Updated, Order::Name],
            Self::Podcasts => &[Order::Updated, Order::Lately, Order::Name],
        }
    }

    fn order_label(self, order: Order) -> &'static str {
        match order {
            Order::Lately => match self {
                Self::Albums | Self::Playlists => text::collection::lately_saved(),
                Self::Artists => text::collection::lately_followed(),
                Self::Podcasts => text::collection::lately_subscribed(),
            },
            Order::Released => text::collection::by_release(),
            Order::Artist => text::common::artist(),
            Order::Updated => text::collection::lately_updated(),
            Order::Name => text::common::name(),
        }
    }

    fn nothing(self) -> Message {
        let to = |label: &'static str, route: Route| {
            Button::new("elsewhere", label).on_click(move |_, _, cx| navigator::go(route, cx))
        };
        let (icon, title, text, way) = match self {
            Self::Albums => (
                IconName::Disc,
                text::collection::no_albums(),
                text::collection::no_albums_hint(),
                to(text::collection::no_albums_action(), Route::Home),
            ),
            Self::Artists => (
                IconName::MicVocal,
                text::collection::no_artists(),
                text::collection::no_artists_hint(),
                to(text::common::to_home(), Route::Home),
            ),
            Self::Playlists => (
                IconName::ListMusic,
                text::collection::no_playlists(),
                text::collection::no_playlists_hint(),
                to(text::common::to_home(), Route::Home),
            ),
            Self::Podcasts => (
                IconName::Podcast,
                text::collection::no_podcasts(),
                text::collection::no_podcasts_hint(),
                to(text::common::to_podcasts(), Route::Podcasts),
            ),
        };
        Message::new(icon, title).text(text).action(way)
    }
}

#[derive(Clone)]
enum Item {
    Album(Arc<AlbumSummary>),
    Artist(Arc<ArtistSummary>),
    Playlist(Arc<PlaylistSummary>),
    Podcast(Arc<PodcastSummary>),
}

impl Item {
    fn id(&self) -> u64 {
        match self {
            Self::Album(it) => it.id.0,
            Self::Artist(it) => it.id.0,
            Self::Playlist(it) => it.id.0,
            Self::Podcast(it) => it.id.0,
        }
    }

    fn title(&self) -> &Arc<str> {
        match self {
            Self::Album(it) => &it.title,
            Self::Artist(it) => &it.name,
            Self::Playlist(it) => &it.title,
            Self::Podcast(it) => &it.title,
        }
    }

    /// Whether the title, the artists or the alternative name match.
    fn says(&self, query: &Query) -> bool {
        let (artists, subtitle) = match self {
            Self::Album(it) => (&*it.artists, None),
            Self::Artist(it) => (&[][..], it.subtitle.as_deref()),
            Self::Playlist(_) | Self::Podcast(_) => (&[][..], None),
        };
        let artists = artists.iter().map(|artist| &*artist.name);
        query.is_in(iter::once(&**self.title()).chain(artists).chain(subtitle))
    }

    fn piece(&self) -> Option<Piece> {
        Some(match self {
            Self::Album(_) => return None,
            Self::Artist(it) => Piece::Artist(it.id),
            Self::Playlist(it) => Piece::Playlist(it.id),
            Self::Podcast(it) => Piece::Podcast(it.id),
        })
    }

    fn thing(&self) -> Thing {
        match self {
            Self::Album(it) => Thing::from(&**it),
            Self::Artist(it) => Thing::from(&**it),
            Self::Playlist(it) => Thing::from(&**it),
            Self::Podcast(it) => Thing::from(&**it),
        }
    }

    fn card(&self, width: Pixels, calendar: &Calendar, window: &mut Window, cx: &mut App) -> Card {
        let square = CardShape::Square;
        let news = self.piece().and_then(|piece| {
            let collection = services(cx).collection.read(cx);
            collection.news(piece).map(|update| update.added)
        });
        let card = match self {
            Self::Album(it) => cards::album(it, square, width, window, cx),
            Self::Artist(it) => cards::artist(it, width, window, cx).fresh(news.is_some()),
            Self::Playlist(it) => {
                let count = it.song_count.map(text::common::songs);
                let owner = it.owner.as_ref().map(|owner| owner.name.to_string());
                let parts: Vec<String> = [count, owner].into_iter().flatten().collect();
                let card = cards::of(Thing::from(&**it), square, width, window, cx);
                let card = card.details(parts.join(" · "));
                match news {
                    Some(0) => card.corner(None, text::collection::changed()),
                    Some(added) => card.corner(None, text::collection::added_songs(added)),
                    None => card,
                }
            }
            Self::Podcast(it) => {
                let updated =
                    (it.updated_at).map(|at| text::collection::updated_ago(calendar.ago(at)));
                let updated = updated.map(SharedString::from);
                let fresh = news.map_or(0, |added| added.max(1));
                cards::podcast(it, updated, fresh, square, width, window, cx)
            }
        };
        let thing = self.thing();
        card.menu(move |_, cx| things::menu_on_shelf(&thing, cx))
    }
}

/// Removed cards that are fading out. `then` closes the gap afterwards.
struct Going {
    items: HashSet<u64>,
    since: Instant,
    then: Task<()>,
}

struct Sliding {
    /// The previous index of each item, by ID.
    from: Rc<HashMap<u64, usize>>,
    since: Instant,
}

/// The current content of the selected tab.
struct Shown {
    tab: Tab,
    items: Rc<[Item]>,
    going: Option<Going>,
    sliding: Option<Sliding>,
}

pub struct CollectionPage {
    tab: Tab,
    turned: Option<Instant>,
    orders: HashMap<Tab, Order>,
    /// When the order was last changed.
    changed: Option<Instant>,
    finds: [Entity<InputState>; 4],
    /// What each tab is searched for.
    queries: [Query; 4],
    shown: Option<Shown>,
    /// Which tabs contain something new.
    fresh: [bool; 4],
    /// The latest albums of artists with new releases.
    releases: HashMap<ArtistId, Load<Vec<AlbumSummary>>>,
    episodes: Load<Vec<Arc<Episode>>>,
    scroll: PageScroll,
    asking: Vec<Task<()>>,
}

impl CollectionPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (collection, library, playback) = {
            let services = services(cx);
            (
                services.collection.clone(),
                services.library.clone(),
                services.playback.clone(),
            )
        };
        cx.observe(&collection, |this, _, cx| this.renew(cx))
            .detach();
        cx.observe(&library, |this, _, cx| this.renew(cx)).detach();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let finds = TABS.map(|tab| {
            let find = cx.new(|cx| InputState::new(window, cx).placeholder(tab.find()));
            cx.observe(&find, move |this: &mut Self, find, cx| {
                if let Some(words) = search::typed(find.read(cx)) {
                    this.queries[tab as usize] = Query::new(&words);
                    this.arrange(false, cx);
                }
            })
            .detach();
            find
        });
        let mut this = Self {
            tab: Tab::Albums,
            turned: None,
            orders: HashMap::new(),
            changed: None,
            finds,
            queries: TABS.map(|_| Query::new("")),
            shown: None,
            fresh: [false; 4],
            releases: HashMap::new(),
            episodes: Load::default(),
            scroll: PageScroll::new(),
            asking: Vec::new(),
        };
        // The collection may have changed on another device.
        collection.update(cx, |it, cx| {
            it.reload::<AlbumSummary>(cx);
            it.reload::<ArtistSummary>(cx);
            it.reload::<PodcastSummary>(cx);
        });
        library.update(cx, |library, cx| library.reload(cx));
        this.look_again(false, cx);
        this
    }

    // Data.

    /// Returns all items of a tab in the order of the service, and the error if
    /// loading failed.
    fn load(tab: Tab, cx: &App) -> (Option<Vec<Item>>, Option<Error>) {
        fn of<T: Clone>(
            load: &Load<Vec<T>>,
            item: fn(Arc<T>) -> Item,
        ) -> (Option<Vec<Item>>, Option<Error>) {
            let items = load.value().map(|items| {
                let items = items.iter();
                items.map(|it| item(Arc::new(it.clone()))).collect()
            });
            (items, load.error().cloned())
        }
        let services = services(cx);
        let collection = services.collection.read(cx);
        match tab {
            Tab::Albums => of(collection.shelf().items(), Item::Album),
            Tab::Artists => of(collection.shelf().items(), Item::Artist),
            Tab::Podcasts => of(collection.shelf().items(), Item::Podcast),
            Tab::Playlists => {
                let (items, error) = of(services.library.read(cx).playlists(), Item::Playlist);
                let is_kept = |item: &Item| matches!(item, Item::Playlist(it) if it.kind == PlaylistKind::Subscribed);
                (
                    items.map(|it| it.into_iter().filter(is_kept).collect()),
                    error,
                )
            }
        }
    }

    /// The number of items, or `None` until all of them are loaded.
    fn count(tab: Tab, cx: &App) -> Option<usize> {
        let services = services(cx);
        let collection = services.collection.read(cx);
        let whole = |is_whole: bool, count: Option<usize>| count.filter(|_| is_whole);
        match tab {
            Tab::Albums => {
                let shelf = collection.shelf::<AlbumSummary>();
                whole(shelf.is_whole(), shelf.items().value().map(Vec::len))
            }
            Tab::Artists => {
                let shelf = collection.shelf::<ArtistSummary>();
                whole(shelf.is_whole(), shelf.items().value().map(Vec::len))
            }
            Tab::Podcasts => {
                let shelf = collection.shelf::<PodcastSummary>();
                whole(shelf.is_whole(), shelf.items().value().map(Vec::len))
            }
            Tab::Playlists => {
                let all = services.library.read(cx).playlists().value()?;
                let kept = all.iter().filter(|it| it.kind == PlaylistKind::Subscribed);
                Some(kept.count())
            }
        }
    }

    fn has_news(tab: Tab, cx: &App) -> bool {
        fn any<T>(items: &Load<Vec<T>>, is_new: impl Fn(&T) -> bool) -> bool {
            items.value().is_some_and(|items| items.iter().any(is_new))
        }
        let services = services(cx);
        let collection = services.collection.read(cx);
        let is_new = |piece: Piece| collection.news(piece).is_some();
        match tab {
            Tab::Albums => false,
            Tab::Artists => any(collection.shelf().items(), |it: &ArtistSummary| {
                is_new(Piece::Artist(it.id))
            }),
            Tab::Playlists => any(services.library.read(cx).playlists(), |it| {
                it.kind == PlaylistKind::Subscribed && is_new(Piece::Playlist(it.id))
            }),
            Tab::Podcasts => any(collection.shelf().items(), |it: &PodcastSummary| {
                is_new(Piece::Podcast(it.id))
            }),
        }
    }

    fn order(&self, tab: Tab) -> Order {
        let first = tab.orders()[0];
        self.orders.get(&tab).copied().unwrap_or(first)
    }

    fn query(&self) -> &Query {
        &self.queries[self.tab as usize]
    }

    /// The items of the selected tab, filtered and sorted.
    fn arranged(&self, cx: &App) -> Option<Vec<Item>> {
        let mut items = Self::load(self.tab, cx).0?;
        let query = self.query();
        if !query.is_empty() {
            items.retain(|item| item.says(query));
        }
        match self.order(self.tab) {
            Order::Lately => {}
            Order::Released => items.sort_by_key(|item| match item {
                Item::Album(it) => std::cmp::Reverse(it.released_at),
                _ => std::cmp::Reverse(None),
            }),
            Order::Updated => items.sort_by_key(|item| {
                std::cmp::Reverse(match item {
                    Item::Playlist(it) => it.songs_changed_at,
                    Item::Podcast(it) => it.updated_at,
                    _ => None,
                })
            }),
            Order::Artist => sort_by_name(&mut items, |item| match item {
                Item::Album(it) => it.artists.first().map_or("", |artist| &artist.name),
                _ => "",
            }),
            Order::Name => sort_by_name(&mut items, |item| item.title()),
        }
        Some(items)
    }

    /// Called when the collection or the library changed.
    fn renew(&mut self, cx: &mut Context<Self>) {
        let current = navigator::installed(cx).map(|it| it.read(cx).current().route);
        self.look_again(current == Some(Route::Collection), cx);
    }

    fn look_again(&mut self, is_seen: bool, cx: &mut Context<Self>) {
        self.arrange(is_seen, cx);
        self.fresh = TABS.map(|tab| Self::has_news(tab, cx));
        self.ask_for_news(cx);
    }

    /// Updates the visible items. If the user is looking at the page, a few
    /// removed cards fade out instead of disappearing.
    fn arrange(&mut self, is_seen: bool, cx: &mut Context<Self>) {
        cx.notify();
        let Some(items) = self.arranged(cx) else {
            self.shown = None;
            return;
        };
        let items: Rc<[Item]> = items.into();
        let before = self.shown.take().filter(|shown| shown.tab == self.tab);
        let Some(before) = before.filter(|_| is_seen) else {
            self.shown = Some(Shown {
                tab: self.tab,
                items,
                going: None,
                sliding: None,
            });
            return;
        };
        let now: HashSet<u64> = items.iter().map(Item::id).collect();
        let had: HashSet<u64> = before.items.iter().map(Item::id).collect();
        let gone: HashSet<u64> = had.difference(&now).copied().collect();
        let came = now.difference(&had).count();
        // The same cards are already fading out.
        if let Some(going) = &before.going
            && going.items == gone
        {
            self.shown = Some(before);
            return;
        }
        if !gone.is_empty() && gone.len() < 4 {
            let then = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::paced(FADE)).await;
                let _ = this.update(cx, |this, cx| this.close_gap(cx));
            });
            self.shown = Some(Shown {
                going: Some(Going {
                    items: gone,
                    since: Instant::now(),
                    then,
                }),
                ..before
            });
            return;
        }
        let is_slight = came > 0 && came < 4 && !had.is_empty();
        self.slide(before, items, is_slight);
    }

    fn slide(&mut self, before: Shown, items: Rc<[Item]>, moves: bool) {
        let order = |items: &[Item]| items.iter().map(Item::id).collect::<Vec<_>>();
        let sliding = if moves {
            let places = order(&before.items);
            Some(Sliding {
                from: Rc::new(
                    places
                        .into_iter()
                        .enumerate()
                        .map(|(at, id)| (id, at))
                        .collect(),
                ),
                since: Instant::now(),
            })
        } else {
            // Continue a running animation if the items are unchanged. Larger
            // changes are not animated.
            before
                .sliding
                .filter(|_| order(&before.items) == order(&items))
        };
        self.shown = Some(Shown {
            tab: self.tab,
            items,
            going: None,
            sliding,
        });
    }

    fn close_gap(&mut self, cx: &mut Context<Self>) {
        let Some((mut before, items)) = self.shown.take().zip(self.arranged(cx)) else {
            return cx.notify();
        };
        if let Some(going) = before.going.take() {
            // This is the running task. Dropping it would cancel it.
            going.then.detach();
        }
        self.slide(before, items.into(), true);
        cx.notify();
    }

    // New releases and episodes.

    fn ask_for_news(&mut self, cx: &mut Context<Self>) {
        let news = |tab: Tab, cx: &App| -> Vec<Item> {
            let collection = services(cx).collection.read(cx);
            let items = Self::load(tab, cx).0.unwrap_or_default();
            let is_new = |item: &Item| {
                let piece = item.piece();
                piece.is_some_and(|piece| collection.news(piece).is_some())
            };
            items.into_iter().filter(is_new).collect()
        };
        for item in news(Tab::Artists, cx) {
            let Item::Artist(artist) = item else { continue };
            let id = artist.id;
            if self.releases.contains_key(&id) {
                continue;
            }
            let mut load = Load::default();
            load.begin();
            self.releases.insert(id, load);
            let answer = services(cx).ask(|it| it.artist_albums(id, None));
            self.asking.push(cx.spawn(async move |this, cx| {
                let answer = answer.await.map(|page| page.items);
                let _ = this.update(cx, |this, cx| {
                    if let Some(load) = this.releases.get_mut(&id) {
                        load.finish(answer);
                    }
                    cx.notify();
                });
            }));
        }
        if !news(Tab::Podcasts, cx).is_empty() && matches!(self.episodes.phase(), Phase::Idle) {
            self.episodes.begin();
            let answer = services(cx).ask(|it| it.podcast_updates(None));
            self.asking.push(cx.spawn(async move |this, cx| {
                let answer = answer.await;
                let _ = this.update(cx, |this, cx| {
                    let episodes = answer.map(|page| page.items.into_iter().map(Arc::new));
                    this.episodes.finish(episodes.map(Iterator::collect));
                    cx.notify();
                });
            }));
        }
    }

    /// New albums by followed artists that the user has not seen yet.
    fn new_albums(&self, cx: &App) -> Vec<(ArtistId, AlbumSummary)> {
        let collection = services(cx).collection.read(cx);
        let mut albums: Vec<(ArtistId, AlbumSummary)> = Vec::new();
        for (&id, load) in &self.releases {
            let Some(update) = collection.news(Piece::Artist(id)) else {
                continue;
            };
            let count = (update.added as usize).clamp(1, RELEASES);
            for album in load.value().into_iter().flatten().take(count) {
                // An album can belong to several followed artists.
                if albums.iter().all(|(_, other)| other.id != album.id) {
                    albums.push((id, album.clone()));
                }
            }
        }
        albums.sort_by_key(|(_, album)| std::cmp::Reverse(album.released_at));
        albums
    }

    fn new_episodes(&self, cx: &App) -> Vec<Arc<Episode>> {
        let collection = services(cx).collection.read(cx);
        let mut seen: HashMap<Piece, usize> = HashMap::new();
        let mut is_new = |episode: &&Arc<Episode>| {
            let piece = Piece::Podcast(episode.podcast.id);
            let added = collection.news(piece).map_or(0, |it| it.added.max(1));
            // The service returns the latest episodes first.
            let place = seen.entry(piece).or_default();
            *place += 1;
            *place <= added as usize
        };
        let all = self.episodes.value().into_iter().flatten();
        all.filter(|it| is_new(it))
            .take(EPISODES)
            .cloned()
            .collect()
    }

    // Tab, order and reloading.

    fn turn_to(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.turned = Some(Instant::now());
        self.changed = None;
        self.scroll.jump(px(0.));
        self.arrange(false, cx);
    }

    fn put_in_order(&mut self, order: Order, cx: &mut Context<Self>) {
        self.orders.insert(self.tab, order);
        self.changed = Some(Instant::now());
        self.arrange(false, cx);
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        let services = services(cx);
        let (collection, library) = (services.collection.clone(), services.library.clone());
        collection.update(cx, |it, cx| match self.tab {
            Tab::Albums => it.reload::<AlbumSummary>(cx),
            Tab::Artists => it.reload::<ArtistSummary>(cx),
            Tab::Podcasts => it.reload::<PodcastSummary>(cx),
            Tab::Playlists => {}
        });
        if self.tab == Tab::Playlists {
            library.update(cx, |library, cx| library.reload(cx));
        }
    }

    // Rendering.

    fn tabs(&self, has_tools: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let mut row = Tabs::new("tabs", self.tab)
            .items(TABS.map(|tab| (tab, tab.label())))
            .divider(true)
            .on_change(move |tab, _, cx| {
                this.update(cx, |this, cx| this.turn_to(tab, cx));
            });
        for (tab, is_fresh) in TABS.into_iter().zip(self.fresh) {
            if let Some(count) = Self::count(tab, cx).filter(|count| *count > 0) {
                row = row.count(tab, thousands(count));
            }
            if is_fresh {
                row = row.fresh(tab);
            }
        }
        if has_tools {
            let (tab, orders) = (self.tab, self.tab.orders());
            let order = self.order(tab);
            let selected = orders.iter().position(|it| *it == order);
            let names = orders.iter().map(|it| tab.order_label(*it));
            let this = cx.entity();
            let tools = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(
                    Select::new(("order", self.tab as usize), selected.unwrap_or(0))
                        .quiet()
                        .options(names.map(SelectOption::new))
                        .on_change(move |index, _, cx| {
                            this.update(cx, |this, cx| this.put_in_order(orders[index], cx));
                        }),
                )
                .child(FindField::new(
                    ("find", self.tab as usize),
                    &self.finds[self.tab as usize],
                ));
            row = row.tools(tools);
        }
        common::section().child(row)
    }

    /// The section with new content, shown above all items of the tab.
    fn news(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.query().is_empty() {
            return None;
        }
        match self.tab {
            Tab::Artists => {
                let albums = self.new_albums(cx);
                if albums.is_empty() {
                    return None;
                }
                let calendar = Calendar::now();
                let count = albums.len();
                let shelf = Shelf::new("releases", count, move |at, width, window, cx| {
                    let (artist, album) = &albums[at];
                    let mut details = names(&album.artists).to_string();
                    if let Some(at) = album.released_at {
                        details = format!("{details} · {}", calendar.ago(at));
                    }
                    let (piece, id) = (Piece::Artist(*artist), album.id);
                    let thing = Thing::from(album);
                    cards::album(album, CardShape::Square, width, window, cx)
                        .details(details)
                        .corner(None, words::album_kind(album.kind.as_ref()).to_owned())
                        .on_open(move |_, _, cx| {
                            collection::seen(piece, cx);
                            navigator::go(Route::Album(id), cx);
                        })
                        .on_play(move |_, _, cx| {
                            collection::seen(piece, cx);
                            things::play(&thing, cx);
                        })
                        .into_any_element()
                });
                let section =
                    Section::new("releases", text::collection::new_releases()).child(shelf);
                Some(section.into_any_element())
            }
            Tab::Podcasts => {
                let news = self.new_episodes(cx);
                if news.is_empty() {
                    return None;
                }
                let page = page_width(window, cx).as_f32();
                let columns = match page {
                    THREE_COLUMNS.. => 3,
                    TWO_COLUMNS.. => 2,
                    _ => 1,
                };
                let calendar = Calendar::now();
                let title = text::collection::new_episodes();
                let group = episodes::Group::new(news, episodes::mixed(title));
                let rows: Vec<_> = (0..group.episodes.len())
                    .map(|at| {
                        let episode = &group.episodes[at];
                        let ago = episode.published_at.map(|at| calendar.ago(at));
                        let line = episodes::podcast_link(episode);
                        let row = group.row(at, &calendar, window, cx).line(line);
                        let theme = cx.theme();
                        row.end(
                            div()
                                .flex_none()
                                .text_size(theme.text_small)
                                .text_color(theme.text_tertiary)
                                .children(ago),
                        )
                    })
                    .collect();
                let rows = div()
                    .mx(px(metrics::GUTTER - 6.))
                    .grid()
                    .grid_cols(columns)
                    .gap_x(px(20.))
                    .children(rows);
                let section = Section::new("new-episodes", title).child(rows);
                Some(section.into_any_element())
            }
            Tab::Albums | Tab::Playlists => None,
        }
    }

    fn grid(&self, shown: &Shown, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let items = shown.items.clone();
        let names = items.clone();
        let faded = shown.going.as_ref().map(|going| {
            let part = motion::since(going.since, FADE, Easing::Linear, window, cx);
            (going.items.clone(), 1. - part)
        });
        let sliding = shown.sliding.as_ref().map(|sliding| {
            let ease = motion::EMPHASIZED_OUT;
            let part = motion::since(sliding.since, SLIDE, ease, window, cx);
            (sliding.from.clone(), 1. - part)
        });
        let (count, calendar) = (items.len(), Calendar::now());
        let places = items.clone();
        let new = sliding.clone();
        let mut grid = CardGrid::new(self.tab.shape(), count, move |at, width, window, cx| {
            let item = &items[at];
            let id = item.id();
            let card = item.card(width, &calendar, window, cx);
            if let Some((going, left)) = &faded
                && going.contains(&id)
            {
                return div().opacity(*left).child(card).into_any_element();
            }
            // A card that was not in the grid before has no position to move
            // from, so it fades in.
            if let Some((from, left)) = &new
                && *left > 0.
                && !from.contains_key(&id)
            {
                return div().opacity(1. - left).child(card).into_any_element();
            }
            card.into_any_element()
        })
        .titles(move |at| names[at].title().clone().into());
        if let Some((from, left)) = sliding {
            let from = move |at: usize| from.get(&places[at].id()).copied().unwrap_or(at);
            grid = grid.drifting(from, left);
        }
        grid.into_any_element()
    }

    fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let shape = self.tab.shape();
        let Some(shown) = &self.shown else {
            if let Some(error) = Self::load(self.tab, cx).1 {
                let this = cx.entity().downgrade();
                let retry = move |_: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| this.again(cx));
                };
                let gone = Message::new(IconName::Star, text::common::not_loaded());
                let trouble = common::trouble(&error, gone, retry);
                return div().child(trouble.below(px(HEADER)));
            }
            let pending = CardGrid::new(shape, 14, move |at, width, _, _| {
                Card::loading(shape, width, at).into_any_element()
            });
            return div().pt(px(10.)).child(pending);
        };
        if shown.items.is_empty() && self.query().is_empty() {
            return div().child(self.tab.nothing());
        }
        let part = self.changed.map_or(1., |at| {
            motion::since(at, CHANGE, Easing::EaseOut, window, cx)
        });
        let news = self.news(window, cx);
        let content = if shown.items.is_empty() {
            let none = Message::new(IconName::Search, text::common::nothing_found())
                .text(text::common::try_other_words());
            none.into_any_element()
        } else {
            let grid = self.grid(shown, window, cx);
            let grid = div().when(part < 1., |grid| grid.opacity(part)).child(grid);
            grid.into_any_element()
        };
        if news.is_some() {
            let all = Section::new("all", text::common::all()).child(content);
            div().pt(px(6.)).children(news).child(all)
        } else {
            div().pt(px(10.)).pb(px(24.)).child(content)
        }
    }
}

/// Height of the title and the tabs, for centering messages in the space
/// below them.
const HEADER: f32 = 130.;

impl Page for CollectionPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: text::collection::title().into(),
            cover: CoverArt::Sign(IconName::Star),
            playing: false,
            play: None,
        })
    }
}

impl Render for CollectionPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new("collection", &self.scroll);
        let page = if account::is_signed_in(cx) {
            let is_empty = |it: &Shown| it.items.is_empty() && self.query().is_empty();
            let has_tools = self.shown.as_ref().is_some_and(|it| !is_empty(it));
            let body = self.body(window, cx);
            let body = common::come(body, self.turned, window, cx);
            frame
                .child(ListHeader::new(
                    "header",
                    &self.scroll,
                    text::collection::title(),
                ))
                .child(self.tabs(has_tools, cx))
                .child(body)
        } else {
            frame.child(common::signed_out(common::synced()))
        };
        ComponentUse::new(&META).tag(page)
    }
}
