//! The home page variant with shelves: today's songs side by side at the top,
//! two shortcuts, and below them rows that the user can reorder and hide.

mod parts;
mod rows;
mod top;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, ElementId, Entity, IntoElement, Pixels, Render,
    SharedString, Window, canvas, div, prelude::*, px,
};
use lapis_model::{ArtistId, HomeKind, Song};
use lapis_store::HomeShelf;
use lapis_ui::{
    ActiveTheme, Button, CardShape, DropdownMenu, IconButton, IconName, Menu, MenuItem, Message,
    PageScroll, Section, Shelf, Slides, Toast, menu_is_open, metrics, toast,
};

use self::rows::column;
use super::arrange::Arrange;
use super::data::HomeData;
use super::spines::Spines;
use crate::dialogs;
use crate::pages::part::Stand;
use crate::playing::playback::Turned;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, home_shelves as text};
use crate::things::cards;
use crate::things::song_marks;
use crate::things::{self, Kind, Thing};

pub fn icon(shelf: HomeShelf) -> IconName {
    match shelf {
        HomeShelf::Resume => IconName::History,
        HomeShelf::Playlists => IconName::ListMusic,
        HomeShelf::SimilarSongs => IconName::Disc,
        HomeShelf::Charts => IconName::Chart,
        HomeShelf::NewReleases => IconName::Sparkles,
        HomeShelf::SimilarArtists => IconName::MicVocal,
        HomeShelf::Categories => IconName::Tag,
        HomeShelf::Podcasts => IconName::Podcast,
    }
}

pub fn name(shelf: HomeShelf) -> &'static str {
    match shelf {
        HomeShelf::Resume => text::resume(),
        HomeShelf::Playlists => text::playlists(),
        HomeShelf::SimilarSongs => text::from_song(),
        HomeShelf::Charts => text::charts(),
        HomeShelf::NewReleases => text::new_releases(),
        HomeShelf::SimilarArtists => text::from_artist(),
        HomeShelf::Categories => text::categories(),
        HomeShelf::Podcasts => common::podcasts(),
    }
}

fn id(shelf: HomeShelf) -> &'static str {
    match shelf {
        HomeShelf::Resume => "shelf-resume",
        HomeShelf::Playlists => "shelf-playlists",
        HomeShelf::SimilarSongs => "shelf-songs",
        HomeShelf::Charts => "shelf-charts",
        HomeShelf::NewReleases => "shelf-new",
        HomeShelf::SimilarArtists => "shelf-artists",
        HomeShelf::Categories => "shelf-categories",
        HomeShelf::Podcasts => "shelf-podcasts",
    }
}

/// Whether the row can show another batch of suggestions.
fn is_renewable(shelf: HomeShelf) -> bool {
    matches!(
        shelf,
        HomeShelf::Playlists
            | HomeShelf::SimilarSongs
            | HomeShelf::SimilarArtists
            | HomeShelf::Podcasts
    )
}

/// The shelves available to this user, from top to bottom, and whether each one
/// is shown.
pub fn offered(cx: &App) -> Vec<(HomeShelf, bool)> {
    let layout = services(cx).arrangement.read(cx).layout();
    let signed_in = account::is_signed_in(cx);
    let of_account = |shelf| {
        matches!(
            shelf,
            HomeShelf::Resume | HomeShelf::SimilarSongs | HomeShelf::SimilarArtists
        )
    };
    let places = layout.shelves.iter();
    let places = places.filter(|place| signed_in || !of_account(place.shelf));
    places.map(|place| (place.shelf, place.shown)).collect()
}

fn shown(cx: &App) -> Vec<HomeShelf> {
    let all = offered(cx).into_iter();
    all.filter_map(|(shelf, shown)| shown.then_some(shelf))
        .collect()
}

type Places = Rc<RefCell<HashMap<HomeShelf, Pixels>>>;

pub struct Shelves {
    data: Entity<HomeData>,
    spines: Entity<Spines>,
    /// How often another batch was requested for each row.
    turns: HashMap<HomeShelf, usize>,
    tag: Option<Arc<str>>,
    slides: Slides,
    /// Vertical position of each row, and the row that has to stay in place on
    /// screen.
    places: Places,
    keep: Rc<Cell<Option<(HomeShelf, Pixels)>>>,
    turned: Option<Instant>,
    scroll: PageScroll,
}

impl Shelves {
    pub fn new(data: Entity<HomeData>, scroll: PageScroll, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let (playback, network, songs, library, arrangement) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.network.clone(),
                services.songs.clone(),
                services.library.clone(),
                services.arrangement.clone(),
            )
        };
        cx.subscribe(&playback, |_, _, _: &Turned, cx| {
            roaming::know(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&network, |_, _, cx| cx.notify()).detach();
        cx.observe(&songs, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        cx.observe(&arrangement, |this, _, cx| {
            this.slides.begin();
            cx.notify();
        })
        .detach();
        let spines = cx.new(Spines::new);
        roaming::prepare(cx);
        roaming::know(cx);
        Self {
            data,
            spines,
            turns: HashMap::new(),
            tag: None,
            slides: Slides::default(),
            places: Places::default(),
            keep: Rc::default(),
            turned: None,
            scroll,
        }
    }

    // The order of the rows.

    fn change(change: impl FnOnce(&mut Vec<lapis_store::ShelfPlace>), cx: &mut App) {
        let arrangement = services(cx).arrangement.clone();
        arrangement.update(cx, |arrangement, cx| {
            arrangement.change(|layout| change(&mut layout.shelves), cx);
        });
    }

    /// Swaps the row with the one above or below. The page scrolls along, so
    /// that the row stays under the pointer.
    fn step(&mut self, shelf: HomeShelf, by: isize, cx: &mut Context<Self>) {
        let shown = shown(cx);
        let Some(at) = shown.iter().position(|it| *it == shelf) else {
            return;
        };
        let Some(&other) = at.checked_add_signed(by).and_then(|at| shown.get(at)) else {
            return;
        };
        if let Some(&place) = self.places.borrow().get(&shelf) {
            self.keep.set(Some((shelf, place)));
        }
        Self::change(
            |places| {
                let at = |shelf| places.iter().position(|place| place.shelf == shelf);
                if let Some((one, other)) = at(shelf).zip(at(other)) {
                    places.swap(one, other);
                }
            },
            cx,
        );
    }

    fn show(shelf: HomeShelf, shows: bool, cx: &mut App) {
        Self::change(
            |places| {
                if let Some(place) = places.iter_mut().find(|place| place.shelf == shelf) {
                    place.shown = shows;
                }
            },
            cx,
        );
    }

    fn hide(shelf: HomeShelf, cx: &mut App) {
        Self::show(shelf, false, cx);
        let said = text::hidden(name(shelf));
        toast(
            cx,
            Toast::new(said)
                .icon(IconName::EyeOff)
                .action(common::undo(), move |_, cx| Self::show(shelf, true, cx)),
        );
    }

    fn arrange(cx: &mut App) {
        let arrange = cx.new(Arrange::new);
        dialogs::mount(arrange, cx);
    }

    // Another batch.

    fn renew(&mut self, shelf: HomeShelf, cx: &mut Context<Self>) {
        *self.turns.entry(shelf).or_default() += 1;
        let kind = match shelf {
            HomeShelf::Playlists => Some(HomeKind::Playlists),
            HomeShelf::Podcasts => Some(HomeKind::EpisodePicks),
            // With several seeds, these rows move on to the next one.
            HomeShelf::SimilarSongs if self.seeds(cx).len() > 1 => None,
            HomeShelf::SimilarSongs => Some(HomeKind::SimilarSongs),
            _ if self.artists(cx).len() > 1 => None,
            _ => return toast(cx, Toast::new(common::no_more())),
        };
        if let Some(kind) = kind {
            self.data.update(cx, |data, cx| data.renew(kind, cx));
        }
        cx.notify();
    }

    fn renew_all(&mut self, cx: &mut Context<Self>) {
        self.turned = Some(Instant::now());
        for shelf in shown(cx) {
            if is_renewable(shelf) {
                self.renew(shelf, cx);
            }
        }
        cx.notify();
    }

    fn turn(&self, shelf: HomeShelf) -> usize {
        self.turns.get(&shelf).copied().unwrap_or(0)
    }

    /// Songs the user often plays, used as seeds for similar ones.
    fn seeds(&self, cx: &App) -> Vec<Arc<Song>> {
        let store = services(cx).songs.read(cx);
        let data = self.data.read(cx);
        let often = data.past.iter().flat_map(|past| &past.top);
        let often = often.filter_map(|plays| store.song(plays.song).cloned());
        often.take(6).collect()
    }

    /// The main artists of the seed songs, if they have an artist page.
    fn artists(&self, cx: &App) -> Vec<(ArtistId, Arc<str>)> {
        let mut artists: Vec<(ArtistId, Arc<str>)> = Vec::new();
        for song in self.seeds(cx) {
            if let Some(artist) = song.artists.first()
                && let Some(id) = artist.id
                && artists.iter().all(|(other, _)| *other != id)
            {
                artists.push((id, artist.name.clone()));
            }
        }
        artists
    }

    // The rows.

    /// Adds the two small buttons that a row shows on hover.
    fn tools(
        &self,
        section: Section,
        shelf: HomeShelf,
        is_there: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Section {
        let menu_id = ElementId::from((ElementId::from(id(shelf)), "menu"));
        let is_open = menu_is_open(&menu_id, window, cx);
        let shown = shown(cx);
        let at = shown.iter().position(|it| *it == shelf);
        let (first, last) = (at == Some(0), at.is_none_or(|at| at + 1 == shown.len()));
        let small =
            |id: &'static str, icon| IconButton::new(id, icon).size(px(28.)).icon_size(px(15.));
        let renewable = is_renewable(shelf);
        let section = if renewable && is_there {
            section.quiet_tool(
                small("row-renew", IconName::RefreshCw)
                    .icon_size(px(14.))
                    .tooltip(common::another_batch())
                    .on_click(cx.listener(move |this, _, _, cx| this.renew(shelf, cx))),
            )
        } else {
            section
        };
        let this = cx.entity().downgrade();
        let menu = move |_: &mut Window, _: &mut App| {
            let act = |act: fn(&mut Self, HomeShelf, &mut Context<Self>)| {
                let this = this.clone();
                move |_: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |this, cx| act(this, shelf, cx));
                }
            };
            let mut menu = Menu::new();
            if renewable {
                let renew = act(|this, shelf, cx| this.renew(shelf, cx));
                menu = menu
                    .item(
                        MenuItem::new(common::another_batch())
                            .icon(IconName::RefreshCw)
                            .on_select(renew),
                    )
                    .separator();
            }
            menu.item(
                MenuItem::new(common::move_up())
                    .icon(IconName::ArrowUp)
                    .disabled(first)
                    .on_select(act(|this, shelf, cx| this.step(shelf, -1, cx))),
            )
            .item(
                MenuItem::new(common::move_down())
                    .icon(IconName::ArrowDown)
                    .disabled(last)
                    .on_select(act(|this, shelf, cx| this.step(shelf, 1, cx))),
            )
            .separator()
            .item(
                MenuItem::new(text::hide())
                    .icon(IconName::EyeOff)
                    .on_select(move |_, cx| Self::hide(shelf, cx)),
            )
            .item(
                MenuItem::new(text::arrange())
                    .icon(IconName::Sliders)
                    .on_select(|_, cx| Self::arrange(cx)),
            )
        };
        section.reached(is_open).quiet_tool(DropdownMenu::new(
            menu_id,
            small("row-more", IconName::Ellipsis).tooltip(text::this_row()),
            menu,
        ))
    }

    fn row(
        &mut self,
        shelf: HomeShelf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Section> {
        let row = match shelf {
            HomeShelf::Resume => self.resume(cx),
            HomeShelf::Playlists => self.playlists(cx),
            HomeShelf::SimilarSongs => self.similar_songs(window, cx),
            HomeShelf::Charts => self.charts(cx),
            HomeShelf::NewReleases => self.releases(cx),
            HomeShelf::SimilarArtists => self.similar_artists(window, cx),
            HomeShelf::Categories => self.categories(window, cx),
            HomeShelf::Podcasts => self.podcasts(cx),
        };
        let is_there = matches!(row.stand, Stand::There(..));
        let (id, name) = (id(shelf), name(shelf));
        let title = row.title.unwrap_or_else(|| name.into());
        let section = row.stand.draw(id, title, name, row.loading, window, cx)?;
        let section = match row.before.filter(|_| is_there) {
            Some(before) => section.before(before),
            None => section,
        };
        let section = row.chips.into_iter().fold(section, Section::beside_heading);
        let section = self.tools(section, shelf, is_there, window, cx);
        Some(match row.more {
            Some(route) => section.more(common::see_all(), move |_, cx| navigator::go(route, cx)),
            None => section,
        })
    }

    // End of the page.

    fn end(&self, cx: &mut Context<Self>) -> Div {
        let offered = offered(cx);
        let hidden = offered.iter().filter(|(_, shown)| !shown).count();
        let shown: Vec<_> = offered.iter().filter(|(_, shown)| *shown).collect();
        let can_renew = shown.iter().any(|(shelf, _)| is_renewable(*shelf));
        let theme = cx.theme();
        let label = match hidden {
            0 => text::arrange().to_owned(),
            count => format!("{} · {}", text::arrange(), text::hidden_count(count)),
        };
        div()
            .pt(px(6.))
            .pb(px(26.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .text_color(theme.text_secondary)
            .when(shown.is_empty(), |end| {
                end.child(div().mr(px(8.)).child(text::all_hidden()))
            })
            .when(can_renew, |end| {
                end.child(
                    Button::new("end-renew", common::another_batch())
                        .icon(IconName::RefreshCw)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.scroll.to_top();
                            this.renew_all(cx);
                        })),
                )
            })
            .child(
                Button::new("end-arrange", label)
                    .icon(IconName::Sliders)
                    .on_click(|_, _, cx| Self::arrange(cx)),
            )
    }

    fn offline(&self, cx: &mut App) -> (AnyElement, Option<Section>) {
        let data = self.data.clone();
        let message = Message::new(IconName::WifiOff, common::no_network())
            .text(text::offline_hint())
            .line()
            .action(
                Button::new("again", common::retry())
                    .icon(IconName::RotateCw)
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.retry(cx))),
            )
            .action(
                Button::new("local", common::local_music())
                    .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
            );
        let message = div()
            .px(px(metrics::GUTTER))
            .pt(px(12.))
            .child(message)
            .into_any_element();
        let mut albums: Vec<(Thing, SharedString)> = Vec::new();
        for pick in &*self.data.read(cx).downloads().picks {
            let song = &pick.song;
            let Some(kind) = song.album.id.map(Kind::Album) else {
                continue;
            };
            if albums.iter().all(|(album, _)| album.kind != kind) {
                let album = Thing {
                    kind,
                    title: song.album.name.clone(),
                    artwork: song.album.artwork.clone(),
                    summary: things::Summary::Unknown,
                };
                albums.push((album, song_marks::names(&song.artists)));
            }
        }
        albums.truncate(12);
        let kept = (!albums.is_empty()).then(|| {
            let rows = if albums.len() > 2 { 2 } else { 1 };
            let count = albums.len().div_ceil(rows);
            let shelf = Shelf::new("kept", count, move |at, width, window, cx| {
                let albums = albums.iter().skip(at * rows).take(rows);
                let cards: Vec<_> = albums
                    .map(|(album, by)| {
                        let shape = CardShape::Row;
                        cards::of(album.clone(), shape, width, window, cx).details(by.clone())
                    })
                    .collect();
                column(cards, 8.)
            });
            Section::new("shelf-kept", text::downloaded_albums())
                .child(shelf.shape(CardShape::Row).lift(18.))
        });
        (message, kept)
    }
}

impl Render for Shelves {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().w_full();
        if services(cx).network.read(cx).is_offline() {
            let (message, albums) = self.offline(cx);
            return page
                .child(message)
                .child(self.top(window, cx))
                .children(albums);
        }
        let top = self.top(window, cx);
        let ways = self.ways(window, cx);
        let mut rows = Vec::new();
        for shelf in shown(cx) {
            let Some(row) = self.row(shelf, window, cx) else {
                continue;
            };
            let (places, keep, scroll) =
                (self.places.clone(), self.keep.clone(), self.scroll.clone());
            // Records the position of the row, and scrolls to keep it in place
            // after a move.
            let mark = canvas(
                move |bounds, window, _| {
                    let now = bounds.top();
                    places.borrow_mut().insert(shelf, now);
                    if let Some((_, before)) = keep.get().filter(|(kept, _)| *kept == shelf) {
                        keep.set(None);
                        scroll.scroll_by(now - before);
                        window.request_animation_frame();
                    }
                },
                |_, (), _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size(px(1.));
            let row = div().relative().child(mark).child(row).into_any_element();
            let row_id = ElementId::from(id(shelf));
            rows.push(self.slides.row(row_id, px(0.), row, window, cx));
        }
        page.child(top)
            .children(ways)
            .child(self.slides.top())
            .children(rows)
            .child(self.end(cx))
    }
}
