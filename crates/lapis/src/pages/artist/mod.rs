//! An artist: the songs one hears most, the latest album, all songs, all
//! albums, and who they are. A photo lies behind the top of the page.

mod albums;
mod hero;
mod home;
mod photo;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Pixels, Render, SharedString,
    Window, canvas, div, prelude::*, px,
};
use lapis_model::{
    AlbumSummary, Artist, ArtistId, ArtistSummary, Artwork, Origin, Phase, Scene, Song,
};
use lapis_player::queue::Source;
use lapis_store::CacheKey;
use lapis_ui::format::{Calendar, thousands};
use lapis_ui::{
    Card, CardShape, ComponentMeta, ComponentUse, IconName, LinkText, Message, PageFrame,
    PageScroll, Section, Select, SelectOption, Shelf, Skeleton, SongRow, Tabs, TrackColumn,
    TrackRow, TrackTable, component_meta, metrics, page_width,
};

use self::albums::{Choice, Shown};
use self::hero::hero_height;
use self::photo::Photo;
use super::common::{self, Facts};
use super::listing::Listing;
use super::part::{self};
use super::pieces::{self, AnyPieces, Pieces};
use crate::data::asked::Asked;
use crate::data::{artists, artwork};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator;
use crate::shell::navigator::{HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::song_list::{Entry, ListSpec, Sorting};
use crate::text;
use crate::things::song_rows::Group;

static META: ComponentMeta = component_meta!("ArtistPage");

/// Songs one hears most: so many in a column, and at most two of them.
const HOT: usize = 6;
const TWO_COLUMNS: f32 = 1180.;

/// Rows drawn while nothing is known.
const PENDING: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Home,
    Songs,
    Albums,
    About,
}

fn tabs() -> [(Tab, &'static str); 4] {
    [
        (Tab::Home, text::artist::home()),
        (Tab::Songs, text::common::song()),
        (Tab::Albums, text::common::album()),
        (Tab::About, text::artist::about()),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SongOrder {
    /// The only one the service has.
    Hot,
    New,
    Old,
    Name,
}

impl SongOrder {
    const ALL: [Self; 4] = [Self::Hot, Self::New, Self::Old, Self::Name];

    fn label(self) -> &'static str {
        match self {
            Self::Hot => text::artist::hottest_first(),
            Self::New => text::common::latest(),
            Self::Old => text::artist::oldest_first(),
            Self::Name => text::artist::by_title(),
        }
    }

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

pub struct ArtistPage {
    id: ArtistId,
    asked: Entity<Asked<Arc<Artist>>>,
    /// What is shown of it.
    artist: Option<Arc<Artist>>,
    hot: Option<Group>,
    songs: Entity<Pieces<Song>>,
    listing: Listing,
    /// Which songs the list has been told of.
    listed: usize,
    order: SongOrder,
    albums: Entity<Pieces<AlbumSummary>>,
    choice: Choice,
    shown: Option<Shown>,
    /// When other albums were chosen.
    changed: Option<Instant>,
    similar: Entity<Asked<Vec<ArtistSummary>>>,
    photo: Option<(Artwork, Entity<Photo>)>,
    tab: Tab,
    turned: Option<Instant>,
    /// Where the tabs are when they have come up to the top bar.
    tabs_at: Rc<Cell<Option<Pixels>>>,
    /// The row that plays is to be shown once all songs are there.
    shows_playing: bool,
    scroll: PageScroll,
}

impl ArtistPage {
    pub fn new(
        id: ArtistId,
        albums_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (playback, collection) = {
            let services = services(cx);
            (services.playback.clone(), services.collection.clone())
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        let scroll = PageScroll::new();
        let songs = cx.new(|cx| {
            Pieces::new(
                |song: &Song| song.id.0,
                move |from, cx| services(cx).ask(|it| it.artist_songs(id, from)),
            )
            .kept(move || CacheKey::artist_songs(id), cx)
        });
        let albums = cx.new(|cx| {
            Pieces::new(
                |album: &AlbumSummary| album.id.0,
                move |from, cx| services(cx).ask(|it| it.artist_albums(id, from)),
            )
            .kept(move || CacheKey::artist_albums(id), cx)
        });
        cx.observe(&songs, |this, _, cx| this.songs_came(cx))
            .detach();
        cx.observe(&albums, |_, _, cx| cx.notify()).detach();
        let tab = if albums_first { Tab::Albums } else { Tab::Home };
        let mut listing = Listing::new(&scroll).searched(text::artist::find(), window, cx);
        listing.set_shown(tab == Tab::Songs, cx);
        albums.update(cx, |albums, cx| albums.more(cx));
        let similar = cx.new(|cx| artists::similar(id, cx));
        cx.observe(&similar, |_, _, cx| cx.notify()).detach();
        let key = move || CacheKey::artist(id);
        Self {
            id,
            asked: common::ask(
                |cx| Asked::shared(key, move |it| it.artist(id), cx),
                Self::look,
                cx,
            ),
            artist: None,
            hot: None,
            songs,
            listing,
            listed: 0,
            order: SongOrder::Hot,
            albums,
            choice: Choice::ALL,
            shown: None,
            changed: None,
            similar,
            photo: None,
            tab,
            turned: None,
            tabs_at: Rc::default(),
            shows_playing: false,
            scroll,
        }
    }

    // Getting it.

    /// Asks again for all that could not be had.
    fn retry(&mut self, cx: &mut Context<Self>) {
        self.asked.update(cx, |asked, cx| asked.again(cx));
        AnyPieces::retry(&self.albums, cx);
        if self.similar.read(cx).load().error().is_some() {
            self.similar.update(cx, |similar, cx| similar.again(cx));
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let before = self.artist.take();
        self.artist = self.asked.read(cx).value().cloned();
        if let Some(artist) = self.artist.clone()
            && !before.is_some_and(|before| Arc::ptr_eq(&before, &artist))
        {
            self.show(&artist, cx);
        }
        cx.notify();
    }

    fn show(&mut self, artist: &Artist, cx: &mut Context<Self>) {
        let source = self.source(artist);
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
        if self.tab == Tab::Songs {
            self.want_songs(cx);
        }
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
        let Some(artist) = &self.artist else {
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
        let is_ordered = self.order != SongOrder::Hot && self.listing.songs().is_some();
        if self.listed != songs.revision() && (is_whole || !is_ordered) {
            self.listed = songs.revision();
            let known: Vec<_> = songs.items.iter().cloned().map(Arc::new).collect();
            let entries = known.iter().cloned().map(Entry::from).collect();
            let shared = services(cx).songs.clone();
            shared.update(cx, |songs, cx| songs.add(known, cx));
            let spec = self.spec(artist);
            self.listing.show(entries, |_| spec, cx);
        }
        if let Some(list) = self.listing.songs() {
            let sorting = self.order.sorting();
            list.update(cx, |list, cx| {
                list.put_in_order(sorting, cx);
                list.await_more(awaited, cx);
            });
        }
        if is_whole && std::mem::take(&mut self.shows_playing) {
            self.listing.show_playing(cx);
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
        playback.plays_from(Origin::Artist(self.id)) == Some(true)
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
        self.listing.set_shown(tab == Tab::Songs, cx);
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
        self.songs_came(cx);
        self.rest_at_tabs();
    }

    // Drawing.

    fn tab_row(&self, artist: &Artist, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let songs = self.songs.read(cx).count();
        let songs = songs.unwrap_or(artist.song_count as usize);
        let albums = self.albums.read(cx).count();
        let albums = albums.unwrap_or(artist.summary.album_count as usize);
        let mut row = Tabs::new("tabs", self.tab)
            .items(tabs())
            .count(Tab::Songs, thousands(songs))
            .count(Tab::Albums, thousands(albums))
            .divider(true)
            .on_change({
                let this = cx.entity();
                move |tab, _, cx| this.update(cx, |this, cx| this.turn_to(tab, cx))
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
        let selected = (SongOrder::ALL.iter()).position(|order| *order == self.order);
        let this = cx.entity();
        div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                Select::new("song-order", selected.unwrap_or(0))
                    .quiet()
                    .options(SongOrder::ALL.map(|order| SelectOption::new(order.label())))
                    .on_change(move |index, _, cx| {
                        this.update(cx, |this, cx| this.put_in_order(SongOrder::ALL[index], cx));
                    }),
            )
            .children(self.listing.find_field())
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

    fn all_songs(&self, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(list) = self.listing.songs() {
            let failed = self.songs.read(cx).error().is_some();
            let failed = failed.then(|| pieces::end_row(&self.songs, cx));
            return div().child(list.clone()).children(failed.flatten());
        }
        let songs = self.songs.read(cx);
        if songs.error().is_some() {
            return div().child(failed(text::common::song(), "songs", &self.songs));
        }
        if songs.is_whole() {
            return div().child(Message::new(IconName::Music, text::artist::no_songs()));
        }
        div().child(pending_songs(&self.scroll))
    }

    fn about(&self, artist: &Artist, window: &Window, cx: &App) -> gpui::Div {
        let introduction = artist.introduction.clone();
        let mut facts = Facts::new(Some(introduction.map_or_else(
            || text::artist::no_introduction().into(),
            SharedString::from,
        )));
        if !artist.aliases.is_empty() {
            let aliases: Vec<&str> = artist.aliases.iter().map(|alias| &**alias).collect();
            facts = facts.fact(text::artist::aliases(), aliases.join(" / "));
        }
        let albums = self.albums.read(cx);
        let count = albums.count();
        let count = count.unwrap_or(artist.summary.album_count as usize);
        facts = facts
            .fact(
                text::common::song(),
                text::common::songs(thousands(artist.song_count as usize)),
            )
            .fact(
                text::common::album(),
                text::artist::album_count(thousands(count)),
            );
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
                .text(text::artist::first_release_year(year.unwrap_or_default()));
            facts = facts.fact(text::artist::first_release(), link);
        }
        div().child(facts.draw(window, cx))
    }
}

fn is_empty(artist: &Artist) -> bool {
    artist.song_count == 0 && artist.top_songs.is_empty()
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
    let line = |width: f32, height: f32| Skeleton::bar(px(width), px(height));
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
        .child(common::section().child(Tabs::new("tabs", Tab::Home).items(tabs()).divider(true)))
        .child(
            div()
                .pt(px(6.))
                .child(Section::new("hot", text::artist::hot_songs()).child(songs))
                .child(
                    Section::new("albums", text::common::album())
                        .child(pending_shelf(CardShape::Square)),
                ),
        )
}

/// One line in place of a list of which nothing could be had.
fn failed<T: 'static>(name: &str, id: &'static str, list: &Entity<Pieces<T>>) -> gpui::Div {
    let list = list.clone();
    let failed = part::failed(name, id, move |cx| AnyPieces::retry(&list, cx));
    div().px(px(metrics::GUTTER)).child(failed)
}

impl Page for ArtistPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let summary = this.read(cx).artist.as_ref()?.summary.clone();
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
            if this.songs.read(cx).is_whole() {
                this.listing.show_playing(cx);
            } else {
                this.shows_playing = true;
            }
        });
    }

    fn turn_to(this: &Entity<Self>, route: Route, cx: &mut App) -> bool {
        let tab = match route {
            Route::ArtistAlbums(id) if id == this.read(cx).id => Tab::Albums,
            Route::Artist(id) if id == this.read(cx).id => Tab::Home,
            _ => return false,
        };
        this.update(cx, |this, cx| this.turn_to(tab, cx));
        true
    }
}

impl Render for ArtistPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("artist", self.id.0), &self.scroll);
        let page = match self.artist.clone() {
            Some(artist) => {
                let summary = &artist.summary;
                // Its colour is taken from the square picture, which is asked
                // for here because nothing else on the page may show it.
                let size = px(HEADLINE_COVER);
                artwork::cover(&summary.artwork, summary.id.0, size, window, cx);
                let tint = artwork::tint(&summary.artwork, summary.id.0, cx);
                let frame = frame.tint(tint).child(self.hero(&artist, window, cx));
                if is_empty(&artist) {
                    let none = Message::new(IconName::MicVocal, text::artist::no_songs())
                        .text(text::artist::no_songs_hint());
                    frame.child(none)
                } else {
                    let frame = frame
                        .child(self.tab_row(&artist, cx))
                        .child(self.body(&artist, window, cx));
                    self.listing.frame(frame, window, cx)
                }
            }
            None => match self.asked.read(cx).load().phase() {
                Phase::Failed(error) => {
                    let gone = Message::new(IconName::MicVocal, text::artist::not_found())
                        .text(text::artist::not_found_hint());
                    let this = cx.entity().downgrade();
                    let retry = move |_: &mut Window, cx: &mut App| {
                        let _ = this.update(cx, |this, cx| this.retry(cx));
                    };
                    frame.child(common::trouble(error, gone, retry))
                }
                _ => frame.child(pending(window, cx)),
            },
        };
        ComponentUse::new(&META).tag(page)
    }
}
