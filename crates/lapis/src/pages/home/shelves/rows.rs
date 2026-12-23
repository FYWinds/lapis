//! What is in each of the rows.

use std::sync::Arc;

use gpui::{AnyElement, App, Context, Div, IntoElement, SharedString, Window, div, prelude::*, px};
use lapis_model::{Chart, HomeContent, HomeKind};
use lapis_store::HomeShelf;
use lapis_ui::{
    ActiveTheme, Card, CardShape, Chip, Cover, Shelf, Skeleton, SongRow, format::Calendar, metrics,
    page_width,
};

use super::super::below::set_source;
use super::super::data::{in_turn, section};
use super::super::going::{self};
use super::Shelves;
use super::parts::{
    chart_column, chart_loading, preview, resume_card, seed_card, talk, talk_loading,
};
use crate::data::artwork;
use crate::data::days;
use crate::pages::part::Stand;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{home, home_shelves as text};
use crate::things::Thing;
use crate::things::cards;
use crate::things::song_rows::Group;

/// The side of the cover a row of songs begins with.
pub(super) const SEED: f32 = 176.;

/// The height of one of three songs beside an album.
const THIRD: f32 = SongRow::HEIGHT + 3.;

type Loading = Box<dyn FnOnce(&mut Window, &mut App) -> AnyElement>;

/// What a row needs to be drawn.
pub(super) struct Row {
    pub title: Option<SharedString>,
    pub before: Option<AnyElement>,
    pub chips: Vec<AnyElement>,
    pub stand: Stand<Option<AnyElement>>,
    pub loading: Loading,
    pub more: Option<Route>,
}

impl Row {
    fn new(
        stand: Stand<Option<AnyElement>>,
        loading: impl FnOnce(&mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            title: None,
            before: None,
            chips: Vec::new(),
            stand,
            loading: Box::new(loading),
            more: None,
        }
    }

    fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    fn before(mut self, before: impl IntoElement) -> Self {
        self.before = Some(before.into_any_element());
        self
    }

    fn more(mut self, route: Route) -> Self {
        self.more = Some(route);
        self
    }
}

/// Three songs one above the other, and three more beside them.
fn in_threes(group: Group) -> Shelf {
    let count = group.picks.len().div_ceil(3);
    Shelf::new("songs", count, move |at, _, window, cx| {
        let last = (at * 3 + 3).min(group.picks.len());
        column((at * 3..last).map(|at| group.row(at, window, cx)), 0.)
    })
}

/// Places for albums and for three songs each in turn.
fn mixed(
    id: &'static str,
    albums: usize,
    songs: usize,
    build: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
) -> Shelf {
    let count = albums.max(songs.div_ceil(3)) * 2;
    let widths = (0..count).map(|at| px(if at % 2 == 0 { 132. } else { 292. }));
    Shelf::new(id, count, move |at, _, window, cx| build(at, window, cx))
        .widths(widths.collect(), px(14.))
        .lift(20.)
}

impl Shelves {
    pub(super) fn resume(&self, cx: &mut Context<Self>) -> Row {
        let loading = |_: &mut Window, _: &mut App| cards_loading(CardShape::Row, 2);
        let stand = match going::all(self.data.read(cx), cx) {
            None => Stand::Coming,
            Some(all) if all.is_empty() => Stand::There(None, None),
            Some(mut all) => {
                all.truncate(12);
                let calendar = Calendar::now();
                let rows = if all.len() > 2 { 2 } else { 1 };
                let count = all.len().div_ceil(rows);
                let shelf = Shelf::new("resume", count, move |at, width, window, cx| {
                    let lefts = all.iter().skip(at * rows).take(rows);
                    let cards: Vec<_> = lefts
                        .map(|left| resume_card(left, &calendar, width, window, cx))
                        .collect();
                    column(cards, 8.)
                });
                let shelf = shelf.shape(CardShape::Row).lift(18.);
                Stand::There(Some(shelf.into_any_element()), None)
            }
        };
        Row::new(stand, loading).more(Route::Recent)
    }

    pub(super) fn playlists(&self, cx: &mut Context<Self>) -> Row {
        let stand = section(&self.data, HomeKind::Playlists, cx).map(|section| {
            let HomeContent::Playlists(cards) = section?.content else {
                return None;
            };
            let count = cards.len();
            let shelf = Shelf::new("playlists", count, move |at, width, window, cx| {
                let shape = CardShape::Square;
                cards::suggestion(&cards[at], shape, width, window, cx).into_any_element()
            });
            (count > 0).then(|| shelf.into_any_element())
        });
        Row::new(stand, |_, _| cards_loading(CardShape::Square, 1))
    }

    /// One song, and beside it what is like it.
    pub(super) fn similar_songs(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let page = page_width(window, cx).as_f32();
        let columns = match page {
            1200.0.. => 3,
            860.0.. => 2,
            _ => 1,
        };
        let room = page - metrics::GUTTER - SEED;
        let inner = room - 14. - 18.;
        let each = ((inner - 8. * (columns - 1) as f32) / columns as f32).floor();
        let each = if columns == 1 { each.min(360.) } else { each };
        let beside = move |songs: Shelf| {
            songs
                .each(px(each), px(8.))
                .within(px(room), px(14.), px(18.))
                .lift(18.)
        };
        let loading = move |_: &mut Window, cx: &mut App| {
            let songs = Shelf::new("songs-pending", 3, |at, _, _, _| {
                column((0..3).map(|row| SongRow::loading(at * 3 + row)), 0.)
            });
            let cover = Skeleton::new()
                .flex_none()
                .size(px(SEED))
                .rounded(cx.theme().radius_lg);
            seeded(cover.into_any_element(), beside(songs)).into_any_element()
        };
        let seeds = self.seeds(cx);
        if seeds.is_empty() {
            if self.data.read(cx).past.is_none() {
                return Row::new(Stand::Coming, loading);
            }
            // Nothing was played here yet: the service has a song in mind.
            let mut title = None;
            let stand = section(&self.data, HomeKind::SimilarSongs, cx).map(|section| {
                let section = section?;
                let HomeContent::Songs(songs) = section.content else {
                    return None;
                };
                if songs.is_empty() {
                    return None;
                }
                let source = set_source(&section.title);
                title = Some(section.title.into());
                let inner = page - 2. * metrics::GUTTER;
                let each = (inner - 8. * columns as f32) / (columns + 1) as f32;
                let shelf = in_threes(Group::new(songs.into_iter().map(Arc::new), source));
                let shelf = shelf.each(px(each.floor()), px(8.)).lift(18.);
                Some(shelf.into_any_element())
            });
            return Row {
                title,
                ..Row::new(stand, loading)
            };
        }
        let seed = seeds[self.turn(HomeShelf::SimilarSongs) % seeds.len()].clone();
        let asked = (self.data).update(cx, |data, cx| data.similar_songs(seed.id, cx));
        let stand = Stand::of(&asked, cx).map(|songs| {
            if songs.is_empty() {
                return None;
            }
            let source = set_source(&text::like_song(&seed.title));
            let songs = in_threes(Group::new(songs.into_iter().map(Arc::new), source));
            let cover = seed_card(&seed, window, cx);
            Some(seeded(cover, beside(songs)).into_any_element())
        });
        Row::new(stand, loading).title(text::because_of_song(&seed.title))
    }

    pub(super) fn charts(&self, cx: &mut Context<Self>) -> Row {
        let charts = self.data.update(cx, |data, cx| data.charts(cx));
        let data = self.data.clone();
        let stand = Stand::of(&charts, cx).map(|groups| {
            let charts = groups.into_iter().flat_map(|group| group.charts);
            let charts: Vec<Chart> = charts.take(5).collect();
            let count = charts.len();
            let shelf = Shelf::new("charts", count, move |at, _, window, cx| {
                chart_column(&charts[at], &data, window, cx)
            });
            let shelf = shelf.shape(CardShape::Row).lift(18.);
            (count > 0).then(|| shelf.into_any_element())
        });
        let loading = |_: &mut Window, _: &mut App| {
            let pending = Shelf::new("charts-pending", 4, |at, _, _, cx| chart_loading(at, cx));
            pending.shape(CardShape::Row).lift(18.).into_any_element()
        };
        Row::new(stand, loading).more(Route::Charts)
    }

    /// An album, then three songs one above the other, and so on.
    pub(super) fn releases(&self, cx: &mut Context<Self>) -> Row {
        let stand = section(&self.data, HomeKind::NewReleases, cx).map(|section| {
            let HomeContent::Releases { songs, albums } = section?.content else {
                return None;
            };
            if songs.is_empty() && albums.is_empty() {
                return None;
            }
            let dates: Vec<Option<String>> = (songs.iter())
                .map(|song| song.released_at.map(|at| days::date(days::of(at))))
                .collect();
            let songs = songs.into_iter().map(Arc::new);
            let group = Group::new(songs, set_source(home::new_songs()));
            let albums: Vec<_> = albums.into_iter().take(6).collect();
            let (count, songs) = (albums.len(), group.picks.len().min(18));
            let shelf = mixed("new", count, songs, move |at, window, cx| {
                let pair = at / 2;
                if at % 2 == 0 {
                    let Some(album) = albums.get(pair) else {
                        return div().into_any_element();
                    };
                    let shape = CardShape::Square;
                    return cards::album(album, shape, px(132.), window, cx).into_any_element();
                }
                let last = (pair * 3 + 3).min(group.picks.len());
                let rows = (pair * 3..last).map(|at| {
                    let row = group.row(at, window, cx);
                    match &dates[at] {
                        Some(date) => row.end(date.clone()),
                        None => row,
                    }
                });
                column(rows.map(|row| row.height(px(THIRD))), 0.)
            });
            Some(shelf.into_any_element())
        });
        let loading = |_: &mut Window, _: &mut App| {
            let pending = mixed("new-pending", 4, 12, |at, _, _| {
                if at % 2 == 0 {
                    Card::loading(CardShape::Square, px(132.), at).into_any_element()
                } else {
                    let rows = (0..3).map(|row| SongRow::loading(at + row));
                    column(rows.map(|row| row.height(px(THIRD))), 0.)
                }
            });
            pending.into_any_element()
        };
        Row::new(stand, loading)
    }

    pub(super) fn similar_artists(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let page = page_width(window, cx).as_f32();
        let columns = match page {
            1200.0.. => 10.,
            860.0.. => 8.,
            720.0.. => 6.,
            _ => 5.,
        };
        let each = (page - 2. * metrics::GUTTER - 22. * (columns - 1.)) / columns;
        let each = px(each.floor());
        let loading = move |_: &mut Window, _: &mut App| {
            let pending = Shelf::new("artists-pending", 10, |at, width, _, _| {
                Card::loading(CardShape::Round, width, at).into_any_element()
            });
            pending.each(each, px(22.)).into_any_element()
        };
        let seeds = self.artists(cx);
        if seeds.is_empty() {
            let stand = match &self.data.read(cx).past {
                None => Stand::Coming,
                Some(_) => Stand::There(None, None),
            };
            return Row::new(stand, loading);
        }
        let (id, name) = &seeds[self.turn(HomeShelf::SimilarArtists) % seeds.len()];
        let id = *id;
        let asked = (self.data).update(cx, |data, cx| data.similar_artists(id, cx));
        let stand = Stand::of(&asked, cx).map(|artists| {
            let count = artists.len();
            let shelf = Shelf::new("artists", count, move |at, width, window, cx| {
                let artist = Thing::from(&artists[at]);
                cards::of(artist, CardShape::Round, width, window, cx).into_any_element()
            });
            let shelf = shelf.each(each, px(22.)).lift(30.);
            (count > 0).then(|| shelf.into_any_element())
        });
        let row = Row::new(stand, loading).title(text::fans_hear(spaced(name)));
        // The picture of the one it begins with is not known, its songs' is.
        let songs = self.seeds(cx);
        let song = songs
            .iter()
            .find(|song| song.artists.iter().any(|it| it.id == Some(id)));
        let Some(song) = song else { return row };
        let cover = artwork::cover(&song.album.artwork, id.0, px(28.), window, cx);
        let picture = div()
            .id("seed-artist")
            .flex_none()
            .cursor_pointer()
            .on_click(move |_, _, cx| navigator::go(Route::Artist(id), cx))
            .child(Cover::new(cover, px(28.)).radius(px(14.)));
        row.before(picture)
    }

    pub(super) fn categories(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let loading = |_: &mut Window, _: &mut App| {
            let pending = Shelf::new("category-pending", 4, |at, _, _, _| {
                let cards = (0..2).map(|row| lapis_ui::ChartCard::loading(at * 2 + row));
                column(cards, 12.)
            });
            pending.shape(CardShape::Row).lift(18.).into_any_element()
        };
        let tags = self.data.update(cx, |data, cx| data.tags(cx));
        let tags = match Stand::of(&tags, cx).map(|groups| in_turn(&groups)) {
            Stand::There(tags, _) if !tags.is_empty() => tags,
            stand => return Row::new(stand.map(|_| None), loading),
        };
        let page = page_width(window, cx).as_f32();
        let shown = ((page - 260.) / 62.).clamp(3., 8.) as usize;
        let chosen = self.tag.clone().unwrap_or_else(|| tags[0].clone());
        let chips = tags.iter().take(shown).map(|tag| {
            let (name, tag) = (SharedString::from(tag.clone()), tag.clone());
            let chip = Chip::new(name.clone(), name).chosen(tag == chosen);
            let chip = chip.on_click(cx.listener(move |this, _, _, cx| {
                this.tag = Some(tag.clone());
                cx.notify();
            }));
            chip.into_any_element()
        });
        let chips = chips.collect();
        let asked = (self.data).update(cx, |data, cx| data.tagged(chosen, cx));
        let data = self.data.clone();
        let stand = Stand::of(&asked, cx).map(|mut lists| {
            lists.truncate(8);
            let count = lists.len().div_ceil(2);
            let shelf = Shelf::new("category", count, move |at, _, window, cx| {
                let lists = lists.iter().skip(at * 2).take(2);
                let cards: Vec<_> = lists.map(|it| preview(it, &data, window, cx)).collect();
                column(cards, 12.)
            });
            let shelf = shelf.shape(CardShape::Row).lift(18.);
            (count > 0).then(|| shelf.into_any_element())
        });
        Row {
            chips,
            ..Row::new(stand, loading)
        }
    }

    pub(super) fn podcasts(&self, cx: &mut Context<Self>) -> Row {
        let stand = section(&self.data, HomeKind::EpisodePicks, cx).map(|section| {
            let HomeContent::Episodes(episodes) = section?.content else {
                return None;
            };
            let episodes: Vec<_> = episodes.into_iter().map(Arc::new).collect();
            let (count, calendar) = (episodes.len(), Calendar::now());
            let shelf = Shelf::new("podcasts", count, move |at, _, window, cx| {
                talk(&episodes[at], &calendar, window, cx)
            });
            let shelf = shelf.shape(CardShape::Row).lift(18.);
            (count > 0).then(|| shelf.into_any_element())
        });
        let loading = |_: &mut Window, _: &mut App| {
            let pending = Shelf::new("podcasts-pending", 4, |_, _, _, cx| talk_loading(cx));
            pending.shape(CardShape::Row).lift(18.).into_any_element()
        };
        Row::new(stand, loading).more(Route::Podcasts)
    }
}

pub(super) fn column(items: impl IntoIterator<Item = impl IntoElement>, gap: f32) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .children(items)
        .into_any_element()
}

fn cards_loading(shape: CardShape, rows: usize) -> AnyElement {
    Shelf::new(("pending", rows), 7, move |at, width, _, _| {
        let cards = (0..rows).map(|row| Card::loading(shape, width, at * rows + row));
        column(cards, 8.)
    })
    .shape(shape)
    .into_any_element()
}

/// Latin letters stand off from the Chinese around them.
fn spaced(name: &str) -> String {
    let latin = |letter: Option<char>| letter.is_some_and(|it| it.is_ascii_graphic());
    let before = if latin(name.chars().next()) { " " } else { "" };
    let after = if latin(name.chars().last()) { " " } else { "" };
    format!("{before}{name}{after}")
}

fn seeded(cover: AnyElement, songs: Shelf) -> Div {
    div()
        .pl(px(metrics::GUTTER))
        .flex()
        .items_start()
        .child(div().flex_none().pt(px(2.)).child(cover))
        .child(songs)
}
