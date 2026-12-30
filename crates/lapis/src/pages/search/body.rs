//! The content below the tabs.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, Entity, IntoElement, Pixels, SharedString, Window, div,
    prelude::*, px,
};
use lapis_model::{
    AlbumSummary, ArtistSummary, Error, Excerpt, Person, Phase, PlaylistSummary, PodcastFee,
    PodcastSummary, SearchKind, SearchOverview,
};
use lapis_ui::{
    ActiveTheme, Button, Card, CardGrid, CardShape, Chip, IconName, Message, Section, Shelf,
    TrackColumn, TrackRow, TrackTable, metrics, page_height, page_width,
};

use super::super::common;
use super::super::listing::Listing;
use super::super::pieces::Pieces;
use super::found::Found;
use super::{SONGS, SearchPage, Tab, best, source};
use crate::search;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text;
use crate::things::cards;
use crate::things::episodes as podcast_episodes;
use crate::things::people;

/// From this page width on, the best match is beside the songs.
const BESIDE: f32 = 800.;
/// How close to the end of a list the next results are requested.
const NEAR_END: f32 = 200.;
/// The number of cards in a shelf, and of items in a section with rows.
const SHELF: usize = 10;
const ROWS: usize = 6;
/// The number of popular searches to suggest when nothing was found.
const TRY: usize = 5;
/// The height of the tabs. Messages are centered in the space below them.
pub(super) const TABS_HEIGHT: f32 = 66.;

impl SearchPage {
    pub(super) fn trouble(&self, error: &Error, cx: &Context<Self>) -> AnyElement {
        let this = cx.weak_entity();
        let retry = move |_: &mut Window, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.retry(cx));
        };
        let gone = Message::new(IconName::Search, text::common::not_loaded());
        common::trouble(error, gone, retry)
            .below(px(TABS_HEIGHT))
            .into_any_element()
    }

    pub(super) fn body(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(found) = self.found.get(&self.shown) else {
            return div().into_any_element();
        };
        if self.tab == Tab::Own {
            return self.own(found, window, cx);
        }
        if let Phase::Failed(error) = found.overview.phase() {
            return self.trouble(error, cx);
        }
        let Some(overview) = found.overview.value().cloned() else {
            return self.pending(window, cx).into_any_element();
        };
        if overview.order.is_empty() {
            return self.nothing(window, cx).into_any_element();
        }
        if self.tab == Tab::All {
            return self
                .overview(found, &overview, window, cx)
                .into_any_element();
        }
        if let Some(pieces) = found.pieces(self.tab) {
            if pieces.is_none(cx) {
                return self.none_here(&overview, cx).into_any_element();
            }
            if let Some(error) = pieces.failure(cx) {
                return self.trouble(error, cx);
            }
        }
        self.kind(found, window, cx).into_any_element()
    }

    pub(super) fn overview(
        &self,
        found: &Found,
        all: &SearchOverview,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_beside = page_width(window, cx) >= px(BESIDE);
        let has_songs = all.order.contains(&SearchKind::Songs);
        let songs = |cx: &mut Context<Self>| {
            let list = found.first_songs.songs().cloned()?;
            Some(self.section(Tab::Songs, all, cx).child(list))
        };
        let top = all.best.as_ref().map(|best| {
            let best = best::card(best, is_beside, window, cx);
            let best = Section::new("best", text::search::best()).child(best);
            let songs = has_songs.then(|| songs(cx)).flatten();
            if is_beside {
                div()
                    .flex()
                    .child(
                        div()
                            .flex_none()
                            .w(px(metrics::GUTTER + best::WIDTH))
                            .flex()
                            .flex_col()
                            .child(best),
                    )
                    .child(div().flex_1().min_w_0().children(songs))
            } else {
                div().child(best).children(songs)
            }
        });
        let is_paired = top.is_some();
        let mut body = div().children(top);
        for kind in &all.order {
            let tab = Tab::of(*kind);
            let section = match kind {
                SearchKind::Songs if is_paired => None,
                SearchKind::Songs => songs(cx),
                SearchKind::Playlists => self.shelf(tab, all, &all.playlists, playlist_card, cx),
                SearchKind::Albums => self.shelf(tab, all, &all.albums, album_card, cx),
                SearchKind::Artists => self.shelf(tab, all, &all.artists, artist_card, cx),
                SearchKind::Podcasts => self.shelf(tab, all, &all.podcasts, podcast_card, cx),
                SearchKind::Episodes => {
                    let items: Vec<_> = (all.episodes.items.iter().take(ROWS))
                        .map(|it| Arc::new(it.clone()))
                        .collect();
                    let count = items.len();
                    let group = podcast_episodes::Group::new(items, source(self.shown));
                    let grid =
                        CardGrid::new(CardShape::Row, count, move |at, width, window, cx| {
                            let shape = CardShape::Row;
                            cards::episode(&group, at, shape, width, window, cx).into_any_element()
                        });
                    Some(self.section(tab, all, cx).child(grid))
                }
                SearchKind::Users => {
                    let users: Vec<_> = all.users.items.iter().take(ROWS).cloned().collect();
                    let grid =
                        CardGrid::new(people::SHAPE, users.len(), move |at, width, window, cx| {
                            people::row(&users[at], people::Among::Found, width, window, cx)
                                .into_any_element()
                        });
                    Some(self.section(tab, all, cx).child(grid))
                }
            };
            body = body.children(section);
        }
        body
    }

    pub(super) fn section(
        &self,
        tab: Tab,
        all: &SearchOverview,
        cx: &mut Context<Self>,
    ) -> Section {
        let label = tab.name();
        let more = match tab.total(all) {
            Some(total) => text::search::all_of_kind(tab.counted(total)),
            None => text::common::see_all().into(),
        };
        let this = cx.entity();
        Section::new(label, label).more(more, move |_, cx| {
            this.update(cx, |this, cx| this.turn_to(tab, cx));
        })
    }

    pub(super) fn shelf<T: Clone + 'static>(
        &self,
        tab: Tab,
        all: &SearchOverview,
        items: &Excerpt<T>,
        card: CardOf<T>,
        cx: &mut Context<Self>,
    ) -> Option<Section> {
        let items: Vec<T> = items.items.iter().take(SHELF).cloned().collect();
        if items.is_empty() {
            return None;
        }
        let shape = shape(tab);
        let shelf = Shelf::new(tab.name(), items.len(), move |at, width, window, cx| {
            card(&items[at], width, window, cx)
        });
        Some(self.section(tab, all, cx).child(shelf.shape(shape)))
    }

    /// All results of one kind that have been loaded so far.
    pub(super) fn kind(&self, found: &Found, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let tab = self.tab;
        let content = match tab {
            Tab::All | Tab::Own => None,
            Tab::Songs | Tab::Lyrics | Tab::Episodes => {
                let songs = found.listing(tab).and_then(Listing::songs);
                songs.map(|songs| songs.clone().into_any_element())
            }
            Tab::Playlists => grid(&found.playlists, tab, playlist_card, cx),
            Tab::Albums => grid(&found.albums, tab, album_card, cx),
            Tab::Artists => grid(&found.artists, tab, artist_card, cx),
            Tab::Podcasts => grid(&found.podcasts, tab, podcast_card, cx),
            Tab::Users => grid(&found.users, tab, user_card, cx),
        };
        let Some(content) = content else {
            return div().child(self.pending(window, cx));
        };
        let end = found.pieces(tab).map(|it| it.end(px(NEAR_END), cx));
        div().child(content).children(end)
    }

    pub(super) fn none_here(
        &self,
        all: &SearchOverview,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let words = match &all.corrected {
            Some(correction) => correction.words.clone(),
            None => self.shown.words(),
        };
        let title = text::search::none_of_kind(words, self.tab.name());
        let this = cx.entity();
        Message::new(IconName::Search, title)
            .text(text::search::none_of_kind_hint())
            .action(
                Button::new("to-all", text::search::none_of_kind_see_mixed()).on_click(
                    move |_, _, cx| {
                        this.update(cx, |this, cx| this.turn_to(Tab::All, cx));
                    },
                ),
            )
            .below(px(TABS_HEIGHT))
    }

    pub(super) fn nothing(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let hot = self.hot.value().filter(|hot| !hot.is_empty()).map(|hot| {
            let chips = hot.iter().take(TRY).map(|hot| {
                let words = hot.words.clone();
                Chip::new(SharedString::from(words.clone()), words.clone())
                    .on_click(move |_, _, cx| search::go(&words, cx))
            });
            div()
                .px(px(metrics::GUTTER))
                .py(px(20.))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.))
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(text::search::nothing_popular())
                .child(
                    div()
                        .max_w(px(520.))
                        .flex()
                        .flex_wrap()
                        .justify_center()
                        .gap(px(8.))
                        .children(chips),
                )
        });
        // Center the message and the popular searches together.
        let bars = metrics::TOP_BAR + metrics::BAR_ROOM + 24.;
        let height = page_height(window, cx) - px(bars + TABS_HEIGHT);
        let title = text::search::nothing(self.shown.words());
        let message = Message::new(IconName::Search, title)
            .text(text::search::nothing_hint())
            .action(
                Button::new("to-local", text::search::in_local())
                    .icon(IconName::HardDrive)
                    .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
            );
        div()
            .min_h(height)
            .flex()
            .flex_col()
            .justify_center()
            .child(message)
            .children(hot)
    }

    /// Placeholders in the same layout, shown while loading.
    pub(super) fn pending(&self, window: &Window, cx: &App) -> Div {
        let shelf = |shape: CardShape| {
            let shelf = Shelf::new("pending-shelf", 8, move |at, width, _, _| {
                Card::loading(shape, width, at).into_any_element()
            });
            shelf.shape(shape)
        };
        let table = |count: usize, columns: Vec<TrackColumn>| {
            TrackTable::new("pending", count, &self.scroll, |index, _, _| {
                TrackRow::loading(index, index)
            })
            .columns(move |_| columns.clone())
        };
        use TrackColumn::*;
        match self.tab {
            Tab::All => {
                let is_beside = page_width(window, cx) >= px(BESIDE);
                let best =
                    Section::new("best", text::search::best()).child(best::pending(is_beside, cx));
                let songs = table(SONGS, vec![Cover, Title, Album, Duration]).headless();
                let songs = Section::new("songs", text::common::song()).child(songs);
                let top = if is_beside {
                    div()
                        .flex()
                        .child(
                            div()
                                .flex_none()
                                .w(px(metrics::GUTTER + best::WIDTH))
                                .flex()
                                .flex_col()
                                .child(best),
                        )
                        .child(div().flex_1().min_w_0().child(songs))
                } else {
                    div().child(best).child(songs)
                };
                let playlists = Section::new("playlists", text::common::playlist())
                    .child(shelf(CardShape::Square));
                div().child(top).child(playlists)
            }
            Tab::Songs | Tab::Own => {
                let columns = vec![Index, Cover, Title, Album, Like, Duration];
                div().child(table(12, columns))
            }
            Tab::Lyrics => div().child(table(12, vec![Cover, Title, Artists, Duration])),
            Tab::Episodes => {
                let table = table(12, vec![Cover, Title, Plays, Published, Duration]);
                div().child(table.labels([(Title, text::common::episode().into())]))
            }
            Tab::Users => div().child(CardGrid::new(people::SHAPE, 12, |at, width, _, _| {
                people::pending(people::Among::Found, width, at).into_any_element()
            })),
            tab => {
                let shape = shape(tab);
                div().child(CardGrid::new(shape, 12, move |at, width, _, _| {
                    Card::loading(shape, width, at).into_any_element()
                }))
            }
        }
    }
}

type CardOf<T> = fn(&T, Pixels, &mut Window, &mut App) -> AnyElement;

fn shape(tab: Tab) -> CardShape {
    match tab {
        Tab::Artists => CardShape::Round,
        Tab::Users => people::SHAPE,
        _ => CardShape::Square,
    }
}

fn grid<T: Clone + 'static>(
    pieces: &Entity<Pieces<T>>,
    tab: Tab,
    card: CardOf<T>,
    cx: &App,
) -> Option<AnyElement> {
    let state = pieces.read(cx);
    if state.items.is_empty() {
        return None;
    }
    let (count, pieces) = (state.items.len(), pieces.clone());
    let grid = CardGrid::new(shape(tab), count, move |at, width, window, cx| {
        let item = pieces.read(cx).items.get(at).cloned();
        match item {
            Some(item) => card(&item, width, window, cx),
            None => div().into_any_element(),
        }
    });
    Some(grid.into_any_element())
}

fn playlist_card(
    playlist: &PlaylistSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::playlist(playlist, CardShape::Square, width, window, cx).into_any_element()
}

fn album_card(
    album: &AlbumSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::album(album, CardShape::Square, width, window, cx).into_any_element()
}

fn artist_card(
    artist: &ArtistSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    cards::artist(artist, width, window, cx).into_any_element()
}

fn podcast_card(
    podcast: &PodcastSummary,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let card = cards::podcast(podcast, None, 0, CardShape::Square, width, window, cx);
    if podcast.fee == PodcastFee::Free {
        card.into_any_element()
    } else {
        card.badge(text::common::paid()).into_any_element()
    }
}

fn user_card(person: &Person, width: Pixels, window: &mut Window, cx: &mut App) -> AnyElement {
    people::row(person, people::Among::Found, width, window, cx).into_any_element()
}
