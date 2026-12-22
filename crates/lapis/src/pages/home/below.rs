//! What goes on below the large covers: a grid of playlists, a few songs of
//! several kinds, what is new, the charts, podcasts. Each part is a question
//! of its own and can fail alone.

use std::sync::Arc;
use std::time::Duration;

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

use super::data::HomeData;
use super::item;
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::song_rows::Group;
use crate::{account, cards, login, navigator};

/// How long an answer somebody waited for takes to come up, and from how far
/// below.
const COME: Duration = Duration::from_millis(360);
const BELOW: f32 = 6.;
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

/// What a part of a page shows: what is in it, what stands there while it
/// loads, or that it could not be had. Nothing where the service has none.
#[expect(clippy::too_many_arguments, reason = "each is said once, by name")]
pub fn part(
    id: &'static str,
    name: &'static str,
    title: impl Into<SharedString>,
    state: State<'_>,
    retry: impl Fn(&mut App) + 'static,
    loading: impl FnOnce(&mut Window, &mut App) -> AnyElement,
    window: &mut Window,
    cx: &mut App,
) -> Option<Section> {
    let section = Section::new(id, title);
    Some(match state {
        State::Ready { body, came, tools } => {
            let come = came.map_or(1., |came| {
                motion::since(came, COME, motion::EMPHASIZED_OUT, window, cx)
            });
            let body = div()
                .relative()
                .top(px(BELOW * (1. - come)))
                .opacity(come)
                .child(body);
            tools(section).child(body)
        }
        State::Loading => section.child(loading(window, cx)),
        State::Failed => {
            section.child(div().px(px(metrics::GUTTER)).child(failed(name, id, retry)))
        }
        State::None => return None,
    })
}

/// One line in place of what could not be had.
pub fn failed(name: &str, id: &'static str, retry: impl Fn(&mut App) + 'static) -> Message {
    Message::new(IconName::CircleAlert, format!("{name}没能加载出来"))
        .line()
        .action(
            Button::new((id, 0_usize), "重试")
                .icon(IconName::RotateCw)
                .on_click(move |_, _, cx| retry(cx)),
        )
}

pub enum State<'a> {
    Ready {
        body: AnyElement,
        came: Option<std::time::Instant>,
        tools: Box<dyn FnOnce(Section) -> Section + 'a>,
    },
    Loading,
    Failed,
    None,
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
        name: format!("推荐 · {name}").into(),
        scene: Scene::Elsewhere,
    }
}

/// Plays all of a few songs, or pauses them.
pub fn play_all(id: &'static str, group: &Group, cx: &App) -> Button {
    let (icon, label) = if group.playing(cx) == Some(true) {
        (IconName::PauseFilled, "暂停")
    } else {
        (IconName::PlayFilled, "播放")
    };
    let group = group.clone();
    Button::new((id, 1_usize), label)
        .icon(icon)
        .variant(ButtonVariant::Ghost)
        .small()
        .on_click(move |_, _, cx| group.toggle(cx))
}

impl Below {
    /// How a section of the service is.
    fn section(
        &self,
        kind: HomeKind,
        cx: &mut App,
    ) -> (
        Option<HomeSection>,
        State<'static>,
        Option<std::time::Instant>,
    ) {
        let section = self.data.update(cx, |data, cx| data.section(kind, cx));
        let section = section.read(cx);
        let load = section.load();
        match (load.value(), load.error()) {
            (Some(Some(content)), _) => (Some(content.clone()), State::None, section.came),
            (Some(None), _) => (None, State::None, None),
            (None, Some(_)) => (None, State::Failed, None),
            (None, None) => (None, State::Loading, None),
        }
    }

    fn again(&self, kind: HomeKind) -> impl Fn(&mut App) + 'static {
        let data = self.data.clone();
        move |cx| {
            let section = data.update(cx, |data, cx| data.section(kind, cx));
            section.update(cx, |section, cx| section.again(cx));
        }
    }

    fn playlists(&self, window: &mut Window, cx: &mut App) -> Option<Section> {
        let (content, state, came) = self.section(HomeKind::Playlists, cx);
        let state = match content {
            Some(HomeSection {
                content: HomeContent::Playlists(mut playlists),
                ..
            }) => {
                let data = self.data.read(cx);
                playlists.retain(|playlist| !item::is_in_front(playlist.id, data, cx));
                let columns = CardShape::Square.columns(window, cx).count;
                if playlists.len() < columns {
                    return None;
                }
                let grid = CardGrid::new(
                    CardShape::Square,
                    playlists.len(),
                    move |at, width, window, cx| {
                        cards::suggestion(&playlists[at], CardShape::Square, width, window, cx)
                            .into_any_element()
                    },
                );
                State::Ready {
                    body: grid.whole_rows(ROWS).into_any_element(),
                    came,
                    tools: Box::new(|section| section),
                }
            }
            Some(_) => State::None,
            None => state,
        };
        let loading = |_: &mut Window, _: &mut App| {
            CardGrid::new(CardShape::Square, 14, |at, width, _, _| {
                Card::loading(CardShape::Square, width, at).into_any_element()
            })
            .whole_rows(ROWS)
            .into_any_element()
        };
        let again = self.again(HomeKind::Playlists);
        part(
            "playlists",
            "推荐歌单",
            "再翻翻歌单",
            state,
            again,
            loading,
            window,
            cx,
        )
    }

    /// A few songs that are played together.
    fn songs(
        &self,
        kind: HomeKind,
        (id, name): (&'static str, &'static str),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Section> {
        let (content, state, came) = self.section(kind, cx);
        let columns = song_columns(page_width(window, cx).as_f32());
        let mut title: SharedString = name.into();
        let state = match content {
            Some(HomeSection {
                title: words,
                content: HomeContent::Songs(songs),
            }) if !songs.is_empty() => {
                if kind != HomeKind::MemberSongs && !words.is_empty() {
                    title = words.into();
                }
                let songs = songs.into_iter().take(SONGS).map(Arc::new);
                let group = Group::new(songs, set_source(&title));
                let rows: Vec<_> = (0..group.picks.len())
                    .map(|at| group.row(at, window, cx))
                    .collect();
                let play = play_all(id, &group, cx);
                State::Ready {
                    body: songs_in(columns, rows).into_any_element(),
                    came,
                    tools: Box::new(move |section| section.tool(play)),
                }
            }
            Some(_) => State::None,
            None => state,
        };
        let loading = move |_: &mut Window, _: &mut App| {
            songs_in(columns, (0..SONGS).map(SongRow::loading)).into_any_element()
        };
        part(
            id,
            name,
            title,
            state,
            self.again(kind),
            loading,
            window,
            cx,
        )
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
        let (content, state, came) = self.section(HomeKind::NewReleases, cx);
        if let Some(HomeSection {
            content: HomeContent::Releases { songs, albums },
            ..
        }) = content
        {
            let songs = songs.into_iter().take(6).map(Arc::new);
            let group = Group::new(songs, set_source("新歌"));
            let rows: Vec<_> = (0..group.picks.len())
                .map(|at| group.row(at, window, cx))
                .collect();
            let data = self.data.read(cx);
            // The chart of new songs has more of them.
            let groups = data.groups(cx);
            let chart = groups.iter().flat_map(|group| &group.charts);
            let chart = chart.into_iter().find(|chart| chart.title.contains("新歌"));
            let more = chart.map(|chart| Route::Chart(chart.id));
            let come = came.map_or(1., |came| {
                motion::since(came, COME, motion::EMPHASIZED_OUT, window, cx)
            });
            // The first one is in front already.
            let albums = albums.iter().skip(1).take(most);
            let albums: Vec<_> = albums
                .map(|album| {
                    cards::album(album, CardShape::Row, px(each), window, cx).into_any_element()
                })
                .collect();
            let songs = (!rows.is_empty()).then(|| {
                let section = Section::new("new-songs", "新歌").child(songs_in(1, rows));
                match more {
                    Some(route) => {
                        section.more("查看全部", move |_, cx| navigator::go(route, cx))
                    }
                    None => section,
                }
            });
            let albums = (!albums.is_empty())
                .then(|| Section::new("new-albums", "新专辑").child(albums_in(albums)));
            return Some(
                div()
                    .relative()
                    .top(px(BELOW * (1. - come)))
                    .opacity(come)
                    .child(halves(songs, albums))
                    .into_any_element(),
            );
        }
        Some(match state {
            State::Loading => {
                let songs = songs_in(1, (0..6).map(SongRow::loading));
                let cards = (0..most)
                    .map(|at| Card::loading(CardShape::Row, px(each), at).into_any_element());
                halves(
                    Some(Section::new("new-songs", "新歌").child(songs)),
                    Some(Section::new("new-albums", "新专辑").child(albums_in(cards.collect()))),
                )
            }
            State::Failed => {
                let again = self.again(HomeKind::NewReleases);
                let failed = failed("新歌和新专辑", "new-songs", again);
                Section::new("new-songs", "新歌和新专辑")
                    .child(div().px(px(gutter)).child(failed))
                    .into_any_element()
            }
            _ => return None,
        })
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
        let (load, came) = {
            let charts = charts.read(cx);
            (charts.load().clone(), charts.came)
        };
        let state = match (load.value(), load.error()) {
            (Some(_), _) => {
                let charts = self.data.read(cx).ordered_charts(cx).into_iter().take(4);
                let cards: Vec<_> = charts
                    .map(|chart| {
                        let first = self
                            .data
                            .update(cx, |data, cx| data.first_places(&chart, cx));
                        let (top, waits) = first;
                        cards::chart_with_songs(&chart, &top, window, cx).waiting(waits)
                    })
                    .collect();
                if cards.is_empty() {
                    State::None
                } else {
                    State::Ready {
                        body: grid(cards),
                        came,
                        tools: Box::new(|section| {
                            section.more("查看全部", |_, cx| navigator::go(Route::Charts, cx))
                        }),
                    }
                }
            }
            (None, Some(_)) => State::Failed,
            (None, None) => State::Loading,
        };
        part(
            "charts",
            "排行榜",
            "排行榜",
            state,
            move |cx| charts.update(cx, |charts, cx| charts.again(cx)),
            move |_, _| grid((0..4).map(ChartCard::loading).collect()),
            window,
            cx,
        )
    }

    fn podcasts(&self, window: &mut Window, cx: &mut App) -> Option<Section> {
        let (content, state, came) = self.section(HomeKind::EpisodePicks, cx);
        let state = match content {
            Some(HomeSection {
                content: HomeContent::Episodes(episodes),
                ..
            }) if !episodes.is_empty() => {
                let episodes = episodes.into_iter().take(6).map(Arc::new);
                let group = crate::episodes::Group::new(episodes, crate::episodes::mixed("播客"));
                let count = group.episodes.len();
                let grid = CardGrid::new(CardShape::Row, count, move |at, width, window, cx| {
                    cards::episode(&group, at, CardShape::Row, width, window, cx).into_any_element()
                });
                let data = self.data.clone();
                let again = move |_: &mut Window, cx: &mut App| {
                    data.update(cx, |data, cx| data.another(HomeKind::EpisodePicks, cx));
                };
                // Another batch comes where the last one goes.
                let is_leaving = self.data.read(cx).awaits_another(HomeKind::EpisodePicks);
                let shown = f32::from(!is_leaving);
                let shown = transition("podcasts-batch", shown, motion::fade(), window, cx);
                State::Ready {
                    body: div().opacity(shown).child(grid).into_any_element(),
                    came,
                    tools: Box::new(move |section| {
                        section
                            .act(IconName::RefreshCw, "换一批", again)
                            .more("查看全部", |_, cx| navigator::go(Route::Podcasts, cx))
                    }),
                }
            }
            Some(_) => State::None,
            None => state,
        };
        let loading = |_: &mut Window, _: &mut App| {
            CardGrid::new(CardShape::Row, 6, |at, width, _, _| {
                Card::loading(CardShape::Row, width, at).into_any_element()
            })
            .into_any_element()
        };
        part(
            "podcasts",
            "播客",
            "播客",
            state,
            self.again(HomeKind::EpisodePicks),
            loading,
            window,
            cx,
        )
    }

    /// What is on this machine, while nothing else can be had.
    fn offline(&self, window: &mut Window, cx: &mut App) -> Vec<AnyElement> {
        let data = self.data.clone();
        let message = Message::new(IconName::WifiOff, "没有网络")
            .text("推荐要连上网才有，电脑里的歌照常能听")
            .line()
            .action(
                Button::new("again", "重试")
                    .icon(IconName::RotateCw)
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.retry(cx))),
            );
        let message = div()
            .px(px(metrics::GUTTER))
            .pb(px(metrics::SECTION_GAP))
            .child(message);
        let columns = song_columns(page_width(window, cx).as_f32());
        let songs = item::downloaded(cx).into_iter().take(SONGS);
        let source = Source {
            origin: Origin::Local,
            name: "下载".into(),
            scene: Scene::Elsewhere,
        };
        let group = Group::new(songs, source);
        let rows: Vec<_> = (0..group.picks.len())
            .map(|at| group.row(at, window, cx))
            .collect();
        let latest = (!rows.is_empty()).then(|| {
            Section::new("downloads", "最近下载")
                .more("查看全部", |_, cx| navigator::go(Route::Downloads, cx))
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
            let message = Message::new(IconName::CircleUser, "登录后，前面还有每日推荐和私人漫游")
                .line()
                .action(Button::new("sign-in", "登录").on_click(|_, _, cx| login::open(cx)));
            div()
                .px(px(metrics::GUTTER))
                .pb(px(metrics::SECTION_GAP))
                .child(message)
        });
        let playlists = self.playlists(window, cx);
        let similar = ("similar", "相似的歌");
        let similar = self.songs(HomeKind::SimilarSongs, similar, window, cx);
        let member = ("member", "会员歌曲");
        let member = is_member
            .then(|| self.songs(HomeKind::MemberSongs, member, window, cx))
            .flatten();
        let releases = self.releases(window, cx);
        let charts = self.charts(window, cx);
        let style = ("style", "风格推荐");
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
