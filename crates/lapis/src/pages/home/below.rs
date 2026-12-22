//! What goes on below the large covers: a grid of playlists, a few songs of
//! several kinds, what is new, the charts, podcasts. Each part is a question
//! of its own and can fail alone.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, IntoElement, Render, SharedString, Window, div, prelude::*,
    px,
};
use gpui_base::transition;
use lapis_model::{HomeContent, HomeKind, HomeSection, Membership, Origin, Scene};
use lapis_player::queue::Source;
use lapis_ui::{
    Button, ButtonVariant, Card, CardGrid, CardShape, ChartCard, IconName, Message, Section,
    SongRow, metrics, motion, page_width,
};

use super::data::{HomeData, section};
use super::item;
use crate::login;
use crate::pages::part::{Stand, failed, rise};
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::route::Route;
use crate::shell::{account, navigator};
use crate::text::{common, home as text};
use crate::things::cards;
use crate::things::song_rows::Group;

/// Rows of cards on a page that has more to say.
const ROWS: usize = 2;
const SONGS: usize = 12;

pub struct Below {
    data: Entity<HomeData>,
}

impl Below {
    pub fn new(data: Entity<HomeData>, cx: &mut Context<Self>) -> Self {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        let (playback, network) = (services(cx).playback.clone(), services(cx).network.clone());
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&network, |_, _, cx| cx.notify()).detach();
        Self { data }
    }
}

/// How many songs stand side by side.
fn song_columns(width: f32) -> usize {
    match width {
        ..860. => 2,
        860. ..1300. => 3,
        _ => 4,
    }
}

fn songs_in(columns: usize, rows: impl IntoIterator<Item = SongRow>) -> gpui::Div {
    div()
        .px(px(metrics::GUTTER - 6.))
        .grid()
        .grid_cols(columns as u16)
        .gap_x(px(20.))
        .children(rows)
}

pub fn set_source(name: &str) -> Source {
    Source {
        origin: Origin::Other,
        name: format!("{} · {name}", text::suggested()).into(),
        scene: Scene::Elsewhere,
    }
}

/// Plays all of a few songs, or pauses them.
pub fn play_all(id: &'static str, group: &Group, cx: &App) -> Button {
    let (icon, label) = if group.playing(cx) == Some(true) {
        (IconName::PauseFilled, common::pause())
    } else {
        (IconName::PlayFilled, common::play())
    };
    let group = group.clone();
    Button::new((id, 1_usize), label)
        .icon(icon)
        .variant(ButtonVariant::Ghost)
        .small()
        .on_click(move |_, _, cx| group.toggle(cx))
}

impl Below {
    fn playlists(&self, window: &mut Window, cx: &mut App) -> Option<Section> {
        let columns = CardShape::Square.columns(window, cx).count;
        let stand = section(&self.data, HomeKind::Playlists, cx);
        let data = self.data.read(cx);
        let stand = stand.map(|section| {
            let HomeContent::Playlists(mut playlists) = section?.content else {
                return None;
            };
            playlists.retain(|playlist| !item::is_in_front(playlist.id, data, cx));
            if playlists.len() < columns {
                return None;
            }
            let count = playlists.len();
            let grid = CardGrid::new(CardShape::Square, count, move |at, width, window, cx| {
                cards::suggestion(&playlists[at], CardShape::Square, width, window, cx)
                    .into_any_element()
            });
            Some(grid.whole_rows(ROWS).into_any_element())
        });
        let loading = |_: &mut Window, _: &mut App| {
            CardGrid::new(CardShape::Square, 14, |at, width, _, _| {
                Card::loading(CardShape::Square, width, at).into_any_element()
            })
            .whole_rows(ROWS)
            .into_any_element()
        };
        let (title, name) = (text::more_playlists(), text::suggested_playlists());
        stand.draw("playlists", title, name, loading, window, cx)
    }

    /// A few songs that are played together.
    fn songs(
        &self,
        kind: HomeKind,
        (id, name): (&'static str, &'static str),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Section> {
        let columns = song_columns(page_width(window, cx).as_f32());
        let mut title: SharedString = name.into();
        let mut play = None;
        let stand = section(&self.data, kind, cx).map(|section| {
            let HomeSection {
                title: words,
                content: HomeContent::Songs(songs),
            } = section?
            else {
                return None;
            };
            if songs.is_empty() {
                return None;
            }
            if kind != HomeKind::MemberSongs && !words.is_empty() {
                title = words.into();
            }
            let songs = songs.into_iter().take(SONGS).map(Arc::new);
            let group = Group::new(songs, set_source(&title));
            play = Some(play_all(id, &group, cx));
            Some(songs_in(columns, group.rows(window, cx)).into_any_element())
        });
        let loading = move |_: &mut Window, _: &mut App| {
            songs_in(columns, (0..SONGS).map(SongRow::loading)).into_any_element()
        };
        let section = stand.draw(id, title, name, loading, window, cx)?;
        Some(match play {
            Some(play) => section.tool(play),
            None => section,
        })
    }

    /// New songs and new albums, side by side where there is room.
    fn releases(&self, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
        let width = page_width(window, cx).as_f32();
        let (stacked, wide) = (width < 660., width >= 1300.);
        let (columns, most) = match width {
            ..660. => (2, 6),
            660. ..860. => (1, 5),
            860. ..1300. => (2, 10),
            _ => (3, 12),
        };
        let height = px(if wide { 84. } else { 67. });
        let gutter = metrics::GUTTER;
        let inside = if stacked {
            width
        } else {
            width * if wide { 2. / 3. } else { 1.25 / 2.25 }
        };
        let left = if stacked { gutter } else { 0. };
        let each = (inside - left - gutter + 6. - 12. * (columns - 1) as f32) / columns as f32;
        let albums_in = move |cards: Vec<AnyElement>| {
            div()
                .pl(px(left))
                .pr(px(gutter))
                .ml(px(-6.))
                .grid()
                .grid_cols(columns as u16)
                .gap_x(px(12.))
                .children(
                    (cards.into_iter())
                        .map(move |card| div().h(height).flex().items_center().child(card)),
                )
                .into_any_element()
        };
        let halves = |songs: Option<Section>, albums: Option<Section>| {
            let songs = songs.map(|songs| div().min_w_0().flex_1().child(songs));
            let albums = albums.map(|albums| {
                let albums = if stacked { albums } else { albums.beside() };
                div().flex_none().w(px(inside)).child(albums)
            });
            div()
                .w_full()
                .flex()
                .when(stacked, |halves| halves.flex_col())
                .children(songs)
                .children(albums)
                .into_any_element()
        };
        let (releases, came) = match section(&self.data, HomeKind::NewReleases, cx) {
            Stand::There(section, came) => (section?.content, came),
            Stand::Coming => {
                let songs = songs_in(1, (0..6).map(SongRow::loading));
                let cards = (0..most)
                    .map(|at| Card::loading(CardShape::Row, px(each), at).into_any_element());
                return Some(halves(
                    Some(Section::new("new-songs", text::new_songs()).child(songs)),
                    Some(
                        Section::new("new-albums", text::new_albums())
                            .child(albums_in(cards.collect())),
                    ),
                ));
            }
            Stand::Failed(retry) => {
                let failed = failed(text::new_releases(), "new-songs", move |cx| retry(cx));
                let section = Section::new("new-songs", text::new_releases())
                    .child(div().px(px(gutter)).child(failed));
                return Some(section.into_any_element());
            }
        };
        let HomeContent::Releases { songs, albums } = releases else {
            return None;
        };
        let songs = songs.into_iter().take(6).map(Arc::new);
        let rows = Group::new(songs, set_source(text::new_songs())).rows(window, cx);
        // The first one is in front already.
        let albums = albums.iter().skip(1).take(most);
        let albums: Vec<_> = albums
            .map(|album| {
                cards::album(album, CardShape::Row, px(each), window, cx).into_any_element()
            })
            .collect();
        let songs = (!rows.is_empty()).then(|| {
            let section = Section::new("new-songs", text::new_songs()).child(songs_in(1, rows));
            // The chart of new songs has more of them.
            let mut charts = self.data.read(cx).all_charts(cx);
            match charts.find(|chart| chart.title.contains("新歌")) {
                Some(chart) => {
                    let route = Route::Chart(chart.id);
                    section.more(common::see_all(), move |_, cx| navigator::go(route, cx))
                }
                None => section,
            }
        });
        let albums = (!albums.is_empty())
            .then(|| Section::new("new-albums", text::new_albums()).child(albums_in(albums)));
        let halves = div().child(halves(songs, albums));
        Some(rise(halves, came, window, cx).into_any_element())
    }

    fn charts(&self, window: &mut Window, cx: &mut App) -> Option<Section> {
        let columns = CardShape::Wide.columns(window, cx).count as u16;
        let grid = move |cards: Vec<ChartCard>| {
            div()
                .px(px(metrics::GUTTER))
                .grid()
                .grid_cols(columns)
                .gap_x(px(20.))
                .gap_y(px(16.))
                .children(cards)
                .into_any_element()
        };
        let charts = self.data.update(cx, |data, cx| data.charts(cx));
        let stand = Stand::of(&charts, cx).map(|_| {
            let charts = self.data.read(cx).ordered_charts(cx).into_iter().take(4);
            let charts: Vec<_> = charts.cloned().collect();
            let cards: Vec<_> = (charts.iter())
                .map(|chart| {
                    let first = (self.data).update(cx, |data, cx| data.first_places(chart, cx));
                    let (top, waits) = first;
                    cards::chart_with_songs(chart, &top, window, cx).waiting(waits)
                })
                .collect();
            (!cards.is_empty()).then(|| grid(cards))
        });
        let has_more = matches!(stand, Stand::There(..));
        let loading = |_: &mut Window, _: &mut App| grid((0..4).map(ChartCard::loading).collect());
        let name = common::charts();
        let section = stand.draw("charts", name, name, loading, window, cx)?;
        Some(if has_more {
            section.more(common::see_all(), |_, cx| navigator::go(Route::Charts, cx))
        } else {
            section
        })
    }

    fn podcasts(&self, window: &mut Window, cx: &mut App) -> Option<Section> {
        let kind = HomeKind::EpisodePicks;
        // Another batch comes where the last one goes.
        let is_leaving = self.data.read(cx).awaits_another(kind);
        let stand = section(&self.data, kind, cx).map(|section| {
            let HomeContent::Episodes(episodes) = section?.content else {
                return None;
            };
            if episodes.is_empty() {
                return None;
            }
            let episodes = episodes.into_iter().take(6).map(Arc::new);
            let group = crate::things::episodes::Group::new(
                episodes,
                crate::things::episodes::mixed(common::podcasts()),
            );
            let count = group.episodes.len();
            let grid = CardGrid::new(CardShape::Row, count, move |at, width, window, cx| {
                cards::episode(&group, at, CardShape::Row, width, window, cx).into_any_element()
            });
            let shown = f32::from(!is_leaving);
            let shown = transition("podcasts-batch", shown, motion::fade(), window, cx);
            Some(div().opacity(shown).child(grid).into_any_element())
        });
        let has_more = matches!(stand, Stand::There(..));
        let loading = |_: &mut Window, _: &mut App| {
            CardGrid::new(CardShape::Row, 6, |at, width, _, _| {
                Card::loading(CardShape::Row, width, at).into_any_element()
            })
            .into_any_element()
        };
        let name = common::podcasts();
        let section = stand.draw("podcasts", name, name, loading, window, cx)?;
        if !has_more {
            return Some(section);
        }
        let data = self.data.clone();
        let again = move |_: &mut Window, cx: &mut App| {
            data.update(cx, |data, cx| data.another(kind, cx));
        };
        Some(
            section
                .act(IconName::RefreshCw, common::another_batch(), again)
                .more(common::see_all(), |_, cx| {
                    navigator::go(Route::Podcasts, cx)
                }),
        )
    }

    /// What is on this machine, while nothing else can be had.
    fn offline(&self, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let data = self.data.clone();
        let message = Message::new(IconName::WifiOff, common::no_network())
            .text(text::offline_hint())
            .line()
            .action(
                Button::new("again", common::retry())
                    .icon(IconName::RotateCw)
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.retry(cx))),
            );
        let message = div()
            .px(px(metrics::GUTTER))
            .pb(px(metrics::SECTION_GAP))
            .child(message);
        let columns = song_columns(page_width(window, cx).as_f32());
        let group = self.data.read(cx).downloads();
        let rows: Vec<_> = (0..group.picks.len().min(SONGS))
            .map(|at| group.row(at, window, cx))
            .collect();
        let latest = (!rows.is_empty()).then(|| {
            Section::new("downloads", text::latest_downloads())
                .more(common::see_all(), |_, cx| {
                    navigator::go(Route::Downloads, cx)
                })
                .child(songs_in(columns, rows))
                .into_any_element()
        });
        std::iter::once(message.into_any_element())
            .chain(latest)
            .collect()
    }
}

impl Render for Below {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().w_full();
        if services(cx).network.read(cx).is_offline() {
            return page.children(self.offline(window, cx));
        }
        let library = services(cx).library.read(cx);
        let is_member = (library.user()).is_some_and(|me| me.membership != Membership::None);
        let sign_in = (!account::is_signed_in(cx)).then(|| {
            let message = Message::new(IconName::CircleUser, text::sign_in_for_more())
                .line()
                .action(
                    Button::new("sign-in", common::sign_in()).on_click(|_, _, cx| login::open(cx)),
                );
            div()
                .px(px(metrics::GUTTER))
                .pb(px(metrics::SECTION_GAP))
                .child(message)
        });
        let playlists = self.playlists(window, cx);
        let similar = ("similar", text::similar_songs());
        let similar = self.songs(HomeKind::SimilarSongs, similar, window, cx);
        let member = ("member", text::member_songs());
        let member = is_member
            .then(|| self.songs(HomeKind::MemberSongs, member, window, cx))
            .flatten();
        let releases = self.releases(window, cx);
        let charts = self.charts(window, cx);
        let style = ("style", text::style_songs());
        let style = self.songs(HomeKind::StyleSongs, style, window, cx);
        let podcasts = self.podcasts(window, cx);
        page.children(sign_in)
            .children(playlists)
            .children(similar)
            .children(member)
            .children(releases)
            .children(charts)
            .children(style)
            .children(podcasts)
    }
}
