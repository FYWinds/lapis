//! The home page of shelves: today's songs standing side by side, two ways in,
//! and below them one row after another, which the user puts into an order and
//! hides.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Effect, ElementId, Entity, FontWeight,
    IntoElement, MouseButton, Pixels, Render, SharedString, Window, canvas, div, prelude::*, px,
    radians, relative, with_effect,
};
use lapis_model::{
    ArtistRef, Artwork, Chart, ChartEntry, Episode, HomeContent, HomeKind, HomeSection, Origin,
    PlaylistSummary, PodcastSummary, Scene, Song, Track,
};
use lapis_player::queue::Source;
use lapis_store::HomeShelf;
use lapis_ui::format::{Calendar, length, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Card, CardShape, Chip, ContextMenu, Cover, CoverArt,
    DropdownMenu, Icon, IconButton, IconName, Menu, MenuItem, Message, Moved, PageScroll,
    PlayButton, ProgressBar, Section, Shelf, Skeleton, Slides, SongRow, Toast, menu_is_open,
    metrics, motion, page_width, tipped, toast,
};

use super::arrange::Arrange;
use super::below::{State, part, set_source};
use super::data::{HomeData, chart_entry, ranked};
use super::going::{self, Left};
use super::item;
use super::spines::Spines;
use crate::account;
use crate::asked::Asked;
use crate::navigator;
use crate::playback::Turned;
use crate::roaming;
use crate::route::Route;
use crate::services::services;
use crate::song_marks;
use crate::song_rows::{Group, moved};
use crate::things::{self, Kind, Thing};
use crate::{artwork, cards, days, dialogs, episodes, login};

/// How many of today's songs stand on top.
const LEAD: usize = 30;
/// Places of a chart in its column.
const PLACES: usize = 5;
/// Once around for the arrows that ask for something else everywhere.
const ROUND: Duration = Duration::from_millis(700);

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
        HomeShelf::Resume => "继续听",
        HomeShelf::Playlists => "推荐歌单",
        HomeShelf::SimilarSongs => "从一首歌开始",
        HomeShelf::Charts => "榜单",
        HomeShelf::NewReleases => "新歌新专辑",
        HomeShelf::SimilarArtists => "从一位歌手开始",
        HomeShelf::Categories => "按分类逛",
        HomeShelf::Podcasts => "播客",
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

/// Whether the service can come up with something else for it.
fn is_renewable(shelf: HomeShelf) -> bool {
    matches!(
        shelf,
        HomeShelf::Playlists
            | HomeShelf::SimilarSongs
            | HomeShelf::SimilarArtists
            | HomeShelf::Podcasts
    )
}

/// The ones that are there for this user, from top to bottom, and whether each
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

type Build = Box<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;
type Places = Rc<RefCell<HashMap<HomeShelf, Pixels>>>;

pub struct Shelves {
    data: Entity<HomeData>,
    spines: Entity<Spines>,
    /// How often each was asked for something else.
    turns: HashMap<HomeShelf, usize>,
    tag: Option<Arc<str>>,
    slides: Slides,
    /// How far down each row is, and one that is to stay where it was.
    places: Places,
    keep: Rc<Cell<Option<(HomeShelf, Pixels)>>>,
    turned: Option<Instant>,
    scroll: PageScroll,
}

/// What stands on top.
enum Lead {
    There {
        title: SharedString,
        note: SharedString,
        route: Route,
        group: Group,
        why: Vec<Option<SharedString>>,
    },
    Coming {
        title: &'static str,
        route: Route,
    },
    Failed(&'static str, Route),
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
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&playback, |_, _, cx| {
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

    /// Changes places with the row above or below. It stays where it is seen,
    /// under the pointer.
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
        let said = format!("已隐藏「{}」", name(shelf));
        toast(
            cx,
            Toast::new(said)
                .icon(IconName::EyeOff)
                .action("撤销", move |_, cx| Self::show(shelf, true, cx)),
        );
    }

    fn arrange(cx: &mut App) {
        let arrange = cx.new(Arrange::new);
        dialogs::mount(arrange, cx);
    }

    // Something else.

    fn renew(&mut self, shelf: HomeShelf, cx: &mut Context<Self>) {
        *self.turns.entry(shelf).or_default() += 1;
        let kind = match shelf {
            HomeShelf::Playlists => Some(HomeKind::Playlists),
            HomeShelf::Podcasts => Some(HomeKind::Podcasts),
            // The other two begin with something else the next time.
            HomeShelf::SimilarSongs if self.seeds(cx).len() > 1 => None,
            HomeShelf::SimilarSongs => Some(HomeKind::SimilarSongs),
            _ if self.artists(cx).len() > 1 => None,
            _ => return toast(cx, Toast::new("没有更多了")),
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

    /// Songs the user often plays, which others can be like.
    fn seeds(&self, cx: &App) -> Vec<Arc<Song>> {
        let store = services(cx).songs.read(cx);
        let data = self.data.read(cx);
        let often = data.past.iter().flat_map(|past| &past.top);
        let often = often.filter_map(|plays| store.song(plays.song).cloned());
        often.take(6).collect()
    }

    fn artists(&self, cx: &App) -> Vec<ArtistRef> {
        let mut artists: Vec<ArtistRef> = Vec::new();
        for song in self.seeds(cx) {
            let Some(artist) = song.artists.first() else {
                continue;
            };
            if artist.id.0 != 0 && artists.iter().all(|other| other.id != artist.id) {
                artists.push(artist.clone());
            }
        }
        artists
    }

    // The top.

    fn lead(&self, cx: &mut App) -> Lead {
        if services(cx).network.read(cx).is_offline() {
            let songs = item::downloaded(cx);
            let note = format!("{} 首", thousands(songs.len()));
            return Lead::There {
                title: "下载好的歌".into(),
                note: note.into(),
                route: Route::Downloads,
                group: Group::new(songs, item::downloads_source()),
                why: Vec::new(),
            };
        }
        if account::is_signed_in(cx) {
            let daily = self.data.update(cx, |data, cx| data.daily(cx));
            let load = daily.read(cx).load();
            match (load.value(), load.error()) {
                (Some(songs), _) if !songs.is_empty() => {
                    let day = days::day();
                    let note = format!(
                        "{} {} · {} 首",
                        days::date(day),
                        days::weekday(day).replacen("星期", "周", 1),
                        songs.len()
                    );
                    let source = Source {
                        origin: Origin::Daily,
                        name: "每日推荐".into(),
                        scene: Scene::Daily,
                    };
                    let why = songs.iter().map(|it| it.reason.clone().map(Into::into));
                    let why = why.collect();
                    let songs = songs.iter().map(|it| Arc::new(it.song.clone()));
                    return Lead::There {
                        title: "每日推荐".into(),
                        note: note.into(),
                        route: Route::Daily,
                        group: Group::new(songs, source),
                        why,
                    };
                }
                (None, Some(_)) => return Lead::Failed("今天的歌没能加载出来", Route::Daily),
                (None, None) => {
                    return Lead::Coming {
                        title: "每日推荐",
                        route: Route::Daily,
                    };
                }
                _ => {}
            }
        }
        // Without an account, or before there is a taste to go by, what
        // everybody listens to.
        let charts = self.data.update(cx, |data, cx| data.charts(cx));
        let coming = Lead::Coming {
            title: "热歌榜",
            route: Route::Charts,
        };
        let failed = Lead::Failed("热歌榜没能加载出来", Route::Charts);
        if charts.read(cx).value().is_none() {
            return match charts.read(cx).load().error() {
                Some(_) => failed,
                None => coming,
            };
        }
        let groups = self.data.read(cx).groups(cx);
        let mut all = groups.iter().flat_map(|group| &group.charts);
        let hot = all.clone().find(|chart| chart.title.contains("热歌"));
        let Some(chart) = hot.or_else(|| all.next()) else {
            return failed;
        };
        let whole = self.data.update(cx, |data, cx| data.playlist(chart.id, cx));
        let load = whole.read(cx).load();
        match (load.value(), load.error()) {
            (Some(whole), _) => {
                let songs: Vec<_> = whole.songs.iter().take(LEAD).cloned().collect();
                let why = (1..=songs.len()).map(|rank| Some(format!("第 {rank} 名").into()));
                let note = format!("{} · {} 首", chart.schedule, whole.entries.len());
                Lead::There {
                    title: chart.title.clone().into(),
                    note: note.into(),
                    route: Route::Chart(chart.id),
                    why: why.collect(),
                    group: Group::new(songs.into_iter().map(Arc::new), Thing::from(chart).source()),
                }
            }
            (None, Some(_)) => failed,
            (None, None) => coming,
        }
    }

    fn top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let offline = services(cx).network.read(cx).is_offline();
        let lead = self.lead(cx);
        let narrow = page_width(window, cx) < px(680.);
        let (title, note, route) = match &lead {
            Lead::There {
                title, note, route, ..
            } => (title.clone(), note.clone(), *route),
            Lead::Coming { title, route } => ((*title).into(), "".into(), *route),
            Lead::Failed(_, route) => ("每日推荐".into(), "".into(), *route),
        };
        let playing = match &lead {
            Lead::There { group, .. } => group.playing(cx),
            _ => None,
        };
        let is_there = matches!(&lead, Lead::There { group, .. } if !group.picks.is_empty());
        let can_renew = shown(cx).into_iter().any(is_renewable);
        let turned = self.turned.map_or(1., |since| {
            motion::since(since, ROUND, gpui_base::Easing::EaseInOut, window, cx)
        });
        let (icon, label) = match playing {
            Some(true) => (IconName::PauseFilled, "暂停"),
            _ => (IconName::PlayFilled, "播放全部"),
        };
        let spines = self.spines.clone();
        let theme = cx.theme();
        let words = div()
            .min_w_0()
            .mr(px(12.))
            .flex()
            .items_baseline()
            .gap(px(12.))
            .whitespace_nowrap()
            .child(
                div()
                    .id("lead-title")
                    .relative()
                    .flex_none()
                    .text_size(theme.text_display)
                    .line_height(relative(1.3))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(route, cx))
                    .child(title),
            )
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.text_tertiary)
                    .child(note),
            );
        let header = div()
            .px(px(metrics::GUTTER))
            .mb(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .child(words)
            .child(
                Button::new("lead-play", label)
                    .icon(icon)
                    .variant(if account::is_signed_in(cx) {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    })
                    .disabled(!is_there)
                    .on_click(move |_, _, cx| {
                        spines.update(cx, |spines, cx| spines.play_all(cx));
                    }),
            )
            .when(!narrow, |header| {
                header.child(
                    Button::new("lead-open", "查看列表")
                        .on_click(move |_, _, cx| navigator::go(route, cx)),
                )
            })
            .child(div().flex_1())
            .when(!offline, |header| {
                let again = IconButton::new("renew-all", IconName::RefreshCw)
                    .tooltip("换一批")
                    .disabled(!can_renew)
                    .on_click(cx.listener(|this, _, _, cx| this.renew_all(cx)));
                let again = with_effect(
                    again,
                    Effect::new()
                        .origin(relative(0.5), relative(0.5))
                        .rotate(radians(turned * std::f32::consts::TAU)),
                );
                header.child(again).child(
                    IconButton::new("arrange", IconName::Sliders)
                        .tooltip("调整货架")
                        .on_click(|_, _, cx| Self::arrange(cx)),
                )
            });
        let high = Spines::high(window, cx);
        let body = match lead {
            Lead::There { group, why, .. } if !group.picks.is_empty() => {
                let picks: Vec<_> = group.picks.iter().take(LEAD).cloned().collect();
                let group = Group {
                    picks: picks.into(),
                    source: group.source,
                };
                self.spines
                    .update(cx, |spines, cx| spines.set(group, why, cx));
                self.spines.clone().into_any_element()
            }
            Lead::Coming { .. } => Spines::loading(window, cx),
            other => {
                let (title, retry) = match other {
                    Lead::Failed(title, _) => (title, true),
                    _ => ("还没有下载好的歌", false),
                };
                let data = self.data.clone();
                let icon = if retry {
                    IconName::CircleAlert
                } else {
                    IconName::Download
                };
                let message = Message::new(icon, title);
                let message = if retry {
                    message.action(
                        Button::new("lead-retry", "重试")
                            .icon(IconName::RotateCw)
                            .on_click(move |_, _, cx| {
                                data.update(cx, |data, cx| data.retry(cx));
                            }),
                    )
                } else {
                    message
                };
                div()
                    .h(px(high))
                    .mx(px(metrics::GUTTER))
                    .my(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(cx.theme().radius_lg)
                    .bg(cx.theme().ink(0.04))
                    .child(message)
                    .into_any_element()
            }
        };
        div().pt(px(16.)).pb(px(16.)).child(header).child(body)
    }

    // The ways in.

    /// What the sidebar does not have. They stay, whatever is hidden.
    fn ways(&self, window: &mut Window, cx: &mut App) -> Option<Div> {
        if services(cx).network.read(cx).is_offline() {
            return None;
        }
        let narrow = page_width(window, cx) < px(680.);
        let scale = if narrow { 0.8 } else { 1. };
        let side = px((56_f32 * scale).round());
        let signed_in = account::is_signed_in(cx);
        let roam = signed_in.then(|| {
            let song = roaming::song(cx);
            let song = song.and_then(|id| services(cx).songs.read(cx).song(id).cloned());
            let playback = services(cx).playback.read(cx);
            let is_on = roaming::is_on(playback);
            let playing = is_on && playback.is_playing();
            let say = match (is_on, roaming::roam(playback).has_begun()) {
                (true, _) => "正在放",
                (_, true) => "接着放",
                _ => "先放",
            };
            let note = song.as_ref().map(|song| format!("{say}《{}》", song.title));
            let art = match &song {
                Some(song) => {
                    let artwork = &song.album.artwork;
                    artwork::cover(artwork, song.album.id.0, side, window, cx)
                }
                None => CoverArt::Loading,
            };
            let art = Cover::new(art, side).radius(side / 2.).into_any_element();
            let play = PlayButton::new("roam-play", 34., |_, _, cx| roaming::toggle(cx))
                .still()
                .plain()
                .playing(playing);
            let play = (!narrow).then(|| play.into_any_element());
            way(
                "way-roam",
                "私人漫游",
                note,
                art,
                play,
                is_on,
                Route::Roam,
                cx,
            )
        });
        self.data.update(cx, |data, cx| data.charts(cx));
        let chart = self.data.read(cx).ordered_charts(cx).into_iter().next();
        let (top, waits) = match &chart {
            Some(chart) => self
                .data
                .update(cx, |data, cx| data.first_places(chart, cx)),
            None => (Vec::new(), true),
        };
        let chart = chart.as_ref();
        let note = chart
            .zip(top.first())
            .map(|(chart, first)| format!("{}第一名《{}》", chart.title, first.title));
        let shown = if narrow { 2 } else { 3 };
        let covers: Vec<_> = (0..shown)
            .map(|at| match top.get(at) {
                Some(entry) => artwork::cover(&entry.artwork, entry.song.0, side, window, cx),
                None if waits => CoverArt::Loading,
                None => match chart {
                    Some(chart) => artwork::cover(&chart.artwork, chart.id.0, side, window, cx),
                    None => CoverArt::Loading,
                },
            })
            .collect();
        // Each a little smaller behind the one before.
        let step = 20. * scale;
        let all = side + px(step * (shown - 1) as f32);
        let covers = covers.into_iter().enumerate().rev().map(|(at, cover)| {
            let part = 1. - 0.14 * at as f32;
            let small = px((side.as_f32() * part).round());
            div()
                .absolute()
                .left(px(step * at as f32) + (side - small) / 2.)
                .top((side - small) / 2.)
                .child(Cover::new(cover, small))
        });
        let covers = div()
            .relative()
            .flex_none()
            .w(all)
            .h(side)
            .children(covers.collect::<Vec<_>>());
        let arrow = (!narrow).then(|| {
            Icon::new(IconName::ChevronRight)
                .size(px(18.))
                .color(cx.theme().text_tertiary)
                .into_any_element()
        });
        let art = covers.into_any_element();
        let charts = way(
            "way-charts",
            "排行榜",
            note,
            art,
            arrow,
            false,
            Route::Charts,
            cx,
        );
        let join = (!signed_in).then(|| {
            let theme = cx.theme();
            div()
                .flex_1()
                .min_w_0()
                .h(px(76.))
                .pl(px(16.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(theme.radius_lg)
                .bg(theme.ink(0.05))
                .child(two("每日推荐、私人漫游", "登录后才有".into(), false, cx))
                .child(Button::new("way-login", "登录").on_click(|_, _, cx| login::open(cx)))
        });
        Some(
            div()
                .px(px(metrics::GUTTER))
                .mb(px(30.))
                .flex()
                .gap(px(12.))
                .children(roam)
                .child(charts)
                .children(join),
        )
    }

    // The rows.

    /// The two small buttons a row shows under the pointer.
    fn tools(
        &self,
        section: Section,
        shelf: HomeShelf,
        is_there: bool,
        cx: &mut Context<Self>,
    ) -> Section {
        let menu_id = ElementId::from((ElementId::from(id(shelf)), "menu"));
        let is_open = menu_is_open(&menu_id, cx);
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
                    .tooltip("换一批")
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
                        MenuItem::new("换一批")
                            .icon(IconName::RefreshCw)
                            .on_select(renew),
                    )
                    .separator();
            }
            menu.item(
                MenuItem::new("上移")
                    .icon(IconName::ArrowUp)
                    .disabled(first)
                    .on_select(act(|this, shelf, cx| this.step(shelf, -1, cx))),
            )
            .item(
                MenuItem::new("下移")
                    .icon(IconName::ArrowDown)
                    .disabled(last)
                    .on_select(act(|this, shelf, cx| this.step(shelf, 1, cx))),
            )
            .separator()
            .item(
                MenuItem::new("隐藏这一排")
                    .icon(IconName::EyeOff)
                    .on_select(move |_, cx| Self::hide(shelf, cx)),
            )
            .item(
                MenuItem::new("调整货架")
                    .icon(IconName::Sliders)
                    .on_select(|_, cx| Self::arrange(cx)),
            )
        };
        section.reached(is_open).quiet_tool(DropdownMenu::new(
            menu_id,
            small("row-more", IconName::Ellipsis).tooltip("这一排"),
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
            HomeShelf::Resume => self.resume(window, cx),
            HomeShelf::Playlists => self.playlists(window, cx),
            HomeShelf::SimilarSongs => self.similar_songs(window, cx),
            HomeShelf::Charts => self.charts(window, cx),
            HomeShelf::NewReleases => self.releases(window, cx),
            HomeShelf::SimilarArtists => self.similar_artists(window, cx),
            HomeShelf::Categories => self.categories(window, cx),
            HomeShelf::Podcasts => self.podcasts(window, cx),
        };
        let Row {
            title,
            before,
            chips,
            state,
            retry,
            loading,
            more,
        } = row;
        let is_there = matches!(state, State::Ready { .. });
        let section = part(
            id(shelf),
            name(shelf),
            title.unwrap_or_else(|| name(shelf).into()),
            state,
            retry,
            |_, _| loading,
            window,
            cx,
        )?;
        let section = match before.filter(|_| is_there) {
            Some(before) => section.before(before),
            None => section,
        };
        let section = chips
            .into_iter()
            .fold(section, |section, chip| section.beside_heading(chip));
        let section = self.tools(section, shelf, is_there, cx);
        Some(match more {
            Some(route) => section.more("查看全部", move |_, cx| navigator::go(route, cx)),
            None => section,
        })
    }

    fn resume(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let row = Row::new(cards_loading(CardShape::Row, 2, window, cx)).more(Route::Recent);
        let Some(mut all) = going::all(self.data.read(cx), cx) else {
            return row;
        };
        if all.is_empty() {
            return row.none();
        }
        all.truncate(12);
        let calendar = Calendar::now();
        let two = all.len() > 2;
        let rows = if two { 2 } else { 1 };
        let count = all.len().div_ceil(rows);
        let shelf = Shelf::new("resume", count, move |at, width, window, cx| {
            let lefts = all.iter().skip(at * rows).take(rows);
            let cards: Vec<_> = lefts
                .map(|left| resume_card(left, &calendar, width, window, cx))
                .collect();
            column(cards, 8.)
        });
        row.ready(shelf.shape(CardShape::Row).lift(18.), None)
    }

    fn playlists(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let row = Row::new(cards_loading(CardShape::Square, 1, window, cx));
        let kind = HomeKind::Playlists;
        let (section, row, came) = self.section(kind, row, cx);
        match section {
            Some(HomeSection {
                content: HomeContent::Playlists(cards),
                ..
            }) if !cards.is_empty() => {
                let shelf = Shelf::new("playlists", cards.len(), move |at, width, window, cx| {
                    let shape = CardShape::Square;
                    cards::suggestion(&cards[at], shape, width, window, cx).into_any_element()
                });
                row.ready(shelf, came)
            }
            Some(_) => row.none(),
            None => row,
        }
    }

    /// One song, and beside it what is like it.
    fn similar_songs(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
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
        let beside = |songs: Shelf| {
            songs
                .each(px(each), px(8.))
                .within(px(room), px(14.), px(18.))
                .lift(18.)
        };
        let loading = {
            let songs = Shelf::new("songs-pending", 3, |at, _, _, _| {
                column((0..3).map(|row| SongRow::loading(at * 3 + row)), 0.)
            });
            let cover = Skeleton::new()
                .flex_none()
                .size(px(SEED))
                .rounded(cx.theme().radius_lg);
            seeded(cover.into_any_element(), beside(songs)).into_any_element()
        };
        let row = Row::new(loading);
        let seeds = self.seeds(cx);
        if seeds.is_empty() {
            if self.data.read(cx).past.is_none() {
                return row;
            }
            // Nothing was played here yet: the service has a song in mind.
            let (section, row, came) = self.section(HomeKind::SimilarSongs, row, cx);
            return match section {
                Some(HomeSection {
                    title,
                    content: HomeContent::Songs(songs),
                }) if !songs.is_empty() => {
                    let group = Group::new(songs.into_iter().map(Arc::new), set_source(&title));
                    let count = group.picks.len().div_ceil(3);
                    let shelf = Shelf::new("songs", count, move |at, _, window, cx| {
                        let last = (at * 3 + 3).min(group.picks.len());
                        column((at * 3..last).map(|at| group.row(at, window, cx)), 0.)
                    });
                    let inner = page - 2. * metrics::GUTTER;
                    let each = (inner - 8. * columns as f32) / (columns + 1) as f32;
                    let shelf = shelf.each(px(each.floor()), px(8.)).lift(18.);
                    row.title(title).ready(shelf, came)
                }
                Some(_) => row.none(),
                None => row,
            };
        }
        let seed = seeds[self.turn(HomeShelf::SimilarSongs) % seeds.len()].clone();
        let row = row.title(format!("因为你常听《{}》", seed.title));
        let asked = (self.data).update(cx, |data, cx| data.similar_songs(seed.id, cx));
        let (songs, row, came) = answered(&asked, row, cx);
        let Some(songs) = songs else { return row };
        if songs.is_empty() {
            return row.none();
        }
        let source = set_source(&format!("和《{}》相似", seed.title));
        let group = Group::new(songs.into_iter().map(Arc::new), source);
        let count = group.picks.len().div_ceil(3);
        let shelf = Shelf::new("songs", count, move |at, _, window, cx| {
            let last = (at * 3 + 3).min(group.picks.len());
            column((at * 3..last).map(|at| group.row(at, window, cx)), 0.)
        });
        let cover = seed_card(&seed, window, cx);
        row.ready(seeded(cover, beside(shelf)), came)
    }

    fn charts(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let pending = Shelf::new("charts-pending", 4, |at, _, _, cx| chart_loading(at, cx));
        let pending = pending.shape(CardShape::Row).lift(18.);
        let _ = window;
        let row = Row::new(pending.into_any_element()).more(Route::Charts);
        let charts = self.data.update(cx, |data, cx| data.charts(cx));
        let (groups, row, came) = answered(&charts, row, cx);
        let Some(groups) = groups else { return row };
        let charts = groups.into_iter().flat_map(|group| group.charts);
        let charts: Vec<Chart> = charts.take(5).collect();
        if charts.is_empty() {
            return row.none();
        }
        let data = self.data.clone();
        let shelf = Shelf::new("charts", charts.len(), move |at, _, window, cx| {
            chart_column(&charts[at], &data, window, cx)
        });
        row.ready(shelf.shape(CardShape::Row).lift(18.), came)
    }

    /// An album, then three songs one above the other, and so on.
    fn releases(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let _ = window;
        let mixed = |id: &'static str, albums: usize, songs: usize| {
            let count = albums.max(songs.div_ceil(3)) * 2;
            let widths = (0..count).map(|at| px(if at % 2 == 0 { 132. } else { 292. }));
            move |build: Build| {
                Shelf::new(id, count, move |at, _, window, cx| build(at, window, cx))
                    .widths(widths.collect(), px(14.))
                    .lift(20.)
            }
        };
        let pending = mixed("new-pending", 4, 12)(Box::new(|at, _, _| {
            if at % 2 == 0 {
                Card::loading(CardShape::Square, px(132.), at).into_any_element()
            } else {
                column((0..3).map(|row| SongRow::loading(at + row)), 3.)
            }
        }));
        let row = Row::new(pending.into_any_element());
        let (section, row, came) = self.section(HomeKind::NewReleases, row, cx);
        let (songs, albums) = match section {
            Some(HomeSection {
                content: HomeContent::Releases { songs, albums },
                ..
            }) if !songs.is_empty() || !albums.is_empty() => (songs, albums),
            Some(_) => return row.none(),
            None => return row,
        };
        let dates: Vec<Option<String>> = (songs.iter())
            .map(|song| song.released_at.map(|at| days::date(days::of(at))))
            .collect();
        let group = Group::new(songs.into_iter().map(Arc::new), set_source("新歌"));
        let albums: Vec<_> = albums.into_iter().take(6).collect();
        let shelf = mixed("new", albums.len(), group.picks.len().min(18))(Box::new(
            move |at, window, cx| {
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
                column(rows, 3.)
            },
        ));
        row.ready(shelf, came)
    }

    fn similar_artists(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let page = page_width(window, cx).as_f32();
        let columns = match page {
            1200.0.. => 10.,
            860.0.. => 8.,
            720.0.. => 6.,
            _ => 5.,
        };
        let each = (page - 2. * metrics::GUTTER - 22. * (columns - 1.)) / columns;
        let each = px(each.floor());
        let pending = Shelf::new("artists-pending", 10, |at, width, _, _| {
            Card::loading(CardShape::Round, width, at).into_any_element()
        });
        let row = Row::new(pending.each(each, px(22.)).into_any_element());
        let seeds = self.artists(cx);
        if seeds.is_empty() {
            return if self.data.read(cx).past.is_none() {
                row
            } else {
                row.none()
            };
        }
        let seed = &seeds[self.turn(HomeShelf::SimilarArtists) % seeds.len()];
        let id = seed.id;
        let row = row.title(format!("喜欢{}的人也在听", spaced(&seed.name)));
        let asked = (self.data).update(cx, |data, cx| data.similar_artists(id, cx));
        let (artists, row, came) = answered(&asked, row, cx);
        let Some(artists) = artists else { return row };
        if artists.is_empty() {
            return row.none();
        }
        let shelf = Shelf::new("artists", artists.len(), move |at, width, window, cx| {
            cards::of(
                Thing::from(&artists[at]),
                CardShape::Round,
                width,
                window,
                cx,
            )
            .into_any_element()
        });
        // The picture of the one it begins with is not known, its songs' is.
        let songs = self.seeds(cx);
        let song = songs
            .iter()
            .find(|song| song.artists.iter().any(|it| it.id == id));
        let row = match song {
            Some(song) => {
                let artwork = &song.album.artwork;
                let cover = artwork::cover(artwork, id.0, px(28.), window, cx);
                let picture = div()
                    .id("seed-artist")
                    .flex_none()
                    .cursor_pointer()
                    .on_click(move |_, _, cx| navigator::go(Route::Artist(id), cx))
                    .child(Cover::new(cover, px(28.)).radius(px(14.)));
                row.before(picture)
            }
            None => row,
        };
        row.ready(shelf.each(each, px(22.)).lift(30.), came)
    }

    fn categories(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let _ = window;
        let pending = Shelf::new("category-pending", 4, |at, _, _, _| {
            column(
                (0..2).map(|row| lapis_ui::ChartCard::loading(at * 2 + row)),
                12.,
            )
        });
        let pending = pending.shape(CardShape::Row).lift(18.);
        let row = Row::new(pending.into_any_element());
        let tags = self.data.update(cx, |data, cx| data.tags(cx));
        let (tags, mut row, _) = answered(&tags, row, cx);
        let Some(tags) = tags else { return row };
        if tags.is_empty() {
            return row.none();
        }
        let page = page_width(window, cx).as_f32();
        let shown = ((page - 260.) / 62.).clamp(3., 8.) as usize;
        let chosen = self.tag.clone().unwrap_or_else(|| tags[0].clone());
        for tag in tags.iter().take(shown) {
            let (name, tag) = (SharedString::from(tag.clone()), tag.clone());
            let chip = Chip::new(name.clone(), name)
                .chosen(tag == chosen)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tag = Some(tag.clone());
                    cx.notify();
                }));
            row.chips.push(chip.into_any_element());
        }
        let asked = (self.data).update(cx, |data, cx| data.tagged(chosen, cx));
        let (lists, row, came) = answered(&asked, row, cx);
        let Some(mut lists) = lists else { return row };
        if lists.is_empty() {
            return row.none();
        }
        lists.truncate(8);
        let data = self.data.clone();
        let count = lists.len().div_ceil(2);
        let shelf = Shelf::new("category", count, move |at, _, window, cx| {
            let lists = lists.iter().skip(at * 2).take(2);
            let cards: Vec<_> = lists.map(|it| preview(it, &data, window, cx)).collect();
            column(cards, 12.)
        });
        row.ready(shelf.shape(CardShape::Row).lift(18.), came)
    }

    fn podcasts(&self, window: &mut Window, cx: &mut Context<Self>) -> Row {
        let _ = window;
        let pending = Shelf::new("podcasts-pending", 4, |_, _, _, cx| talk_loading(cx));
        let pending = pending.shape(CardShape::Row).lift(18.);
        let row = Row::new(pending.into_any_element()).more(Route::Podcasts);
        let (section, row, came) = self.section(HomeKind::Podcasts, row, cx);
        let podcasts = match section {
            Some(HomeSection {
                content: HomeContent::Podcasts(podcasts),
                ..
            }) if !podcasts.is_empty() => podcasts,
            Some(_) => return row.none(),
            None => return row,
        };
        let data = self.data.clone();
        let calendar = Calendar::now();
        let shelf = Shelf::new("podcasts", podcasts.len(), move |at, _, window, cx| {
            let podcast = &podcasts[at];
            // Only of those in view.
            let episodes = data.update(cx, |data, cx| data.episodes(podcast.id, cx));
            let episodes = episodes.read(cx).load();
            let latest = episodes.value().and_then(|page| page.items.first());
            match latest.cloned() {
                Some(episode) => talk(podcast, Arc::new(episode), &calendar, window, cx),
                None if episodes.error().is_none() && episodes.value().is_none() => {
                    talk_loading(cx)
                }
                None => {
                    let about = podcast.description.clone().map(Into::into);
                    cards::podcast(podcast, about, 0, CardShape::Row, px(300.), window, cx)
                        .into_any_element()
                }
            }
        });
        row.ready(shelf.shape(CardShape::Row).lift(18.), came)
    }

    /// A section of the service, as far as it is there.
    fn section(
        &self,
        kind: HomeKind,
        row: Row,
        cx: &mut Context<Self>,
    ) -> (Option<HomeSection>, Row, Option<Instant>) {
        let asked = self.data.update(cx, |data, cx| data.section(kind, cx));
        let (section, row, came) = answered(&asked, row, cx);
        match section {
            Some(Some(section)) => (Some(section), row, came),
            Some(None) => (None, row.none(), None),
            None => (None, row, None),
        }
    }

    // The end.

    fn end(&self, cx: &mut Context<Self>) -> Div {
        let offered = offered(cx);
        let hidden = offered.iter().filter(|(_, shown)| !shown).count();
        let shown: Vec<_> = offered.iter().filter(|(_, shown)| *shown).collect();
        let can_renew = shown.iter().any(|(shelf, _)| is_renewable(*shelf));
        let theme = cx.theme();
        let label = match hidden {
            0 => "调整货架".to_owned(),
            count => format!("调整货架 · 隐藏了 {count} 排"),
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
                end.child(div().mr(px(8.)).child("货架都隐藏了"))
            })
            .when(can_renew, |end| {
                end.child(
                    Button::new("end-renew", "换一批")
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

    fn offline(&self, window: &mut Window, cx: &mut App) -> (AnyElement, Option<Section>) {
        let data = self.data.clone();
        let _ = window;
        let message = Message::new(IconName::WifiOff, "没有网络")
            .text("先听下载好的和本地的，连上以后货架会回来")
            .line()
            .action(
                Button::new("again", "重试")
                    .icon(IconName::RotateCw)
                    .on_click(move |_, _, cx| data.update(cx, |data, cx| data.retry(cx))),
            )
            .action(
                Button::new("local", "本地音乐")
                    .on_click(|_, _, cx| navigator::go(Route::Local, cx)),
            );
        let message = div()
            .px(px(metrics::GUTTER))
            .pt(px(12.))
            .child(message)
            .into_any_element();
        let mut albums: Vec<(Thing, String)> = Vec::new();
        for song in item::downloaded(cx) {
            let id = song.album.id;
            let kind = Kind::Album(id);
            if id.0 != 0 && albums.iter().all(|(album, _)| album.kind != kind) {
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
            Section::new("shelf-kept", "下载好的专辑").child(shelf.shape(CardShape::Row).lift(18.))
        });
        (message, kept)
    }
}

/// The side of the cover a row of songs begins with.
const SEED: f32 = 176.;

/// What a row needs to be drawn.
struct Row {
    title: Option<SharedString>,
    before: Option<AnyElement>,
    chips: Vec<AnyElement>,
    state: State<'static>,
    retry: Box<dyn Fn(&mut App)>,
    loading: AnyElement,
    more: Option<Route>,
}

impl Row {
    fn new(loading: AnyElement) -> Self {
        Self {
            title: None,
            before: None,
            chips: Vec::new(),
            state: State::Loading,
            retry: Box::new(|_| {}),
            loading,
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

    fn none(mut self) -> Self {
        self.state = State::None;
        self
    }

    fn failed(mut self, retry: impl Fn(&mut App) + 'static) -> Self {
        self.state = State::Failed;
        self.retry = Box::new(retry);
        self
    }

    fn ready(mut self, body: impl IntoElement, came: Option<Instant>) -> Self {
        self.state = State::Ready {
            body: body.into_any_element(),
            came,
            tools: Box::new(|section| section),
        };
        self
    }
}

/// What was asked for, or the row that says how that went.
fn answered<T: Clone + Send + 'static>(
    asked: &Entity<Asked<T>>,
    row: Row,
    cx: &App,
) -> (Option<T>, Row, Option<Instant>) {
    let now = asked.read(cx);
    let (load, came) = (now.load(), now.came);
    match (load.value(), load.error()) {
        (Some(value), _) => (Some(value.clone()), row, came),
        (None, Some(_)) => {
            let asked = asked.clone();
            let again = move |cx: &mut App| asked.update(cx, |asked, cx| asked.again(cx));
            (None, row.failed(again), None)
        }
        (None, None) => (None, row, None),
    }
}

fn column(items: impl IntoIterator<Item = impl IntoElement>, gap: f32) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(gap))
        .children(items)
        .into_any_element()
}

fn cards_loading(shape: CardShape, rows: usize, _: &Window, _: &App) -> AnyElement {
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

fn seed_card(song: &Arc<Song>, window: &mut Window, cx: &mut App) -> AnyElement {
    let artwork = &song.album.artwork;
    let side = px(SEED);
    let cover = artwork::cover(artwork, song.album.id.0, side, window, cx);
    let playback = services(cx).playback.read(cx);
    let track = Track::Song(song.id);
    let is_current = playback.track() == Some(track);
    let playing = is_current && playback.is_playing();
    let group = Group::new([song.clone()], set_source(&song.title));
    let (played, menu) = (group.clone(), group);
    let album = song.album.id;
    let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
    let play = div()
        .absolute()
        .right(px(10.))
        .bottom(px(10.))
        .when(!is_current, |play| {
            play.invisible()
                .group_hover("seed", |style| style.visible())
        })
        .child(
            PlayButton::new("seed-play", 40., move |_, _, cx| played.press(0, cx))
                .still()
                .playing(playing),
        );
    let card = div()
        .id("seed")
        .group("seed")
        .relative()
        .cursor_pointer()
        .on_click(move |_, _, cx| navigator::go(Route::Album(album), cx))
        .child(Cover::new(cover, side).radius(cx.theme().radius_lg))
        .child(play);
    let card = tipped("seed-tip", names.join(" / "), card);
    ContextMenu::new("seed-menu", card, move |_, cx| menu.menu(0, cx)).into_any_element()
}

fn resume_card(
    left: &Left,
    calendar: &Calendar,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let shape = CardShape::Row;
    let played = left.clone();
    let play = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| played.toggle(cx);
    if let Some(thing) = left.thing() {
        let what = match thing.kind {
            Kind::Album(_) => "专辑",
            Kind::Chart(_) => "榜单",
            _ => "歌单",
        };
        return cards::of(thing.clone(), shape, width, window, cx)
            .details(format!("{what} · {}", calendar.ago(left.at)))
            .playing(left.playing(cx))
            .on_play(play)
            .into_any_element();
    }
    let Some(episode) = left.episode().cloned() else {
        return div().into_any_element();
    };
    let side = Card::cover_size(shape, width);
    let cover = episodes::art(&episode.artwork, side, window, cx);
    let id = episode.id;
    let source = episodes::source(episode.podcast.id, &episode.podcast.title);
    let card = Card::new(("left-episode", id.0), shape, width, episode.title.clone())
        .cover(cover)
        .details(format!("播客 · {}", left.short()))
        .playing(left.playing(cx))
        .on_open(move |_, _, cx| navigator::go(Route::Episode(id), cx))
        .on_play(play)
        .menu(move |_, cx| {
            let start: crate::song_list::Start = Rc::new(|_: &mut App| {});
            episodes::menu(vec![episode.clone()], source.clone(), start, cx)
        });
    let bar = div()
        .absolute()
        .left(side + px(18.))
        .right(px(16.))
        .bottom(px(4.))
        .child(ProgressBar::new(("left-part", id.0), left.part).quiet(true));
    div().relative().child(card).child(bar).into_any_element()
}

fn two(title: impl Into<SharedString>, note: SharedString, lit: bool, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_1()
        .min_w_0()
        .child(
            div()
                .truncate()
                .text_size(theme.text_emphasis)
                .line_height(relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .when(lit, |title| title.text_color(theme.accent))
                .child(title.into()),
        )
        .child(
            div()
                .text_size(theme.text_small)
                .line_height(relative(1.35))
                .text_color(theme.text_tertiary)
                .line_clamp(2)
                .text_ellipsis()
                .child(note),
        )
}

#[expect(clippy::too_many_arguments, reason = "each is said once, by name")]
fn way(
    id: &'static str,
    title: &'static str,
    note: Option<String>,
    art: AnyElement,
    end: Option<AnyElement>,
    lit: bool,
    route: Route,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let (ground, over) = (theme.ink(0.05), theme.ink(0.08));
    let words = match note {
        Some(note) => two(title, note.into(), lit, cx),
        None => two(title, "".into(), lit, cx).child(
            Skeleton::new()
                .mt(px(4.))
                .w(relative(0.6))
                .h(px(8.))
                .rounded_full(),
        ),
    };
    let pin = match route {
        Route::Roam => lapis_store::Pin::Roam,
        _ => lapis_store::Pin::Charts,
    };
    let way = div()
        .id(id)
        .w_full()
        .h(px(76.))
        .pl(px(10.))
        .pr(px(12.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(theme.radius_lg)
        .bg(ground)
        .cursor_pointer()
        .hover(move |style| style.bg(over))
        .on_click(move |_, _, cx| navigator::go(route, cx))
        .child(art)
        .child(words)
        .children(end);
    let menu = ContextMenu::new((ElementId::from(id), "menu"), way, move |_, cx| {
        Menu::new()
            .item(
                MenuItem::new("打开")
                    .icon(IconName::ArrowRight)
                    .on_select(move |_, cx| navigator::go(route, cx)),
            )
            .item(crate::arrangement::pin_item(pin, title.into(), cx))
    });
    div().flex_1().min_w_0().child(menu).into_any_element()
}

fn chart_frame(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .pt(px(12.))
        .px(px(6.))
        .pb(px(8.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
}

fn chart_loading(at: usize, cx: &App) -> AnyElement {
    let bar = |part: f32, high: f32| Skeleton::new().w(relative(part)).h(px(high)).rounded_full();
    let cover = Skeleton::new().flex_none().size(px(44.)).rounded(px(6.));
    let words = div()
        .flex_1()
        .flex()
        .flex_col()
        .gap(px(9.))
        .child(bar(0.5, 11.))
        .child(bar(0.34, 8.));
    let head = div()
        .px(px(6.))
        .pb(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .child(cover)
        .child(words);
    let lines = (0..PLACES).map(|line| {
        let part = 0.42 + 0.11 * ((at + line * 2) % 4) as f32;
        div()
            .h(px(34.))
            .px(px(6.))
            .flex()
            .items_center()
            .child(bar(part, 9.))
    });
    chart_frame(cx)
        .child(head)
        .children(lines)
        .into_any_element()
}

/// The name of a song that is still to come.
fn line_bar(at: usize) -> Skeleton {
    let part = 0.42 + 0.11 * (at * 2 % 4) as f32;
    Skeleton::new().w(relative(part)).h(px(9.)).rounded_full()
}

/// A chart with its first places, each of which plays.
fn chart_column(
    chart: &Chart,
    data: &Entity<HomeData>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    things::know_chart(chart.id, cx);
    let thing = Thing::from(chart);
    let kind = thing.kind;
    let cover = artwork::cover(&chart.artwork, chart.id.0, px(44.), window, cx);
    let playing = kind.playing(cx);
    // The list of charts has the first three at most.
    let whole = data.update(cx, |data, cx| data.playlist(chart.id, cx));
    let (whole, waits) = {
        let load = whole.read(cx).load();
        let waits = load.value().is_none() && load.error().is_none();
        (load.value().cloned(), waits)
    };
    let lines: Vec<ChartEntry> = match &whole {
        Some(whole) => (ranked(whole).take(PLACES))
            .map(|(rank, last, song)| chart_entry(rank, last, song))
            .collect(),
        None => chart.top.clone(),
    };
    let current = services(cx).playback.read(cx).track();
    let theme = cx.theme();
    let hover = theme.hover;
    let (played, menu) = (thing.clone(), thing.clone());
    let words = two(
        chart.title.clone(),
        chart.schedule.clone().into(),
        playing.is_some(),
        cx,
    );
    let head = div()
        .id("chart-head")
        .px(px(6.))
        .pb(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(theme.radius_md)
        .cursor_pointer()
        .on_click(move |_, _, cx| navigator::go(kind.route(), cx))
        .child(Cover::new(cover, px(44.)))
        .child(words)
        .child(
            PlayButton::new("chart-play", 34., move |_, _, cx| things::play(&played, cx))
                .still()
                .plain()
                .playing(playing == Some(true)),
        );
    let head = ContextMenu::new(("chart-menu", chart.id.0), head, move |_, cx| {
        things::menu(&menu, cx)
    });
    let count = lines.len();
    let rows: Vec<_> = lines
        .into_iter()
        .map(|entry| {
            let (id, rank) = (entry.song, entry.rank);
            let lit = current == Some(Track::Song(id));
            let (from, of) = (thing.clone(), thing.clone());
            let row = div()
                .id(("chart-line", id.0))
                .h(px(34.))
                .pl(px(6.))
                .pr(px(2.))
                .flex()
                .items_center()
                .gap(px(10.))
                .rounded(theme.radius_md)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(move |_, _, cx| {
                    let playback = services(cx).playback.read(cx);
                    if playback.track() == Some(Track::Song(id)) {
                        playback.toggle(cx);
                    } else {
                        things::play_from(&from, id, cx);
                    }
                })
                .child(
                    div()
                        .flex_none()
                        .w(px(14.))
                        .text_size(theme.text_emphasis)
                        .font_weight(FontWeight::SEMIBOLD)
                        .when(rank > 3, |it| it.text_color(theme.text_tertiary))
                        .child(rank.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .when(lit, |it| it.text_color(theme.accent))
                                .child(SharedString::from(entry.title)),
                        )
                        .child(
                            div()
                                .min_w(px(40.))
                                .flex_1()
                                .flex_shrink(100.)
                                .truncate()
                                .text_size(theme.text_small)
                                .text_color(theme.text_tertiary)
                                .child(SharedString::from(entry.artists)),
                        ),
                )
                .children(moved(rank, entry.last_rank).map(Moved));
            ContextMenu::new(("chart-song", id.0), row, move |_, cx| {
                things::song_menu(&of, id, cx)
            })
        })
        .collect();
    // It is as high before all of them are there.
    let missing = (count..PLACES).map(|at| {
        div()
            .h(px(34.))
            .pl(px(6.))
            .flex()
            .items_center()
            .when(waits, |row| row.child(line_bar(at)))
    });
    chart_frame(cx)
        .child(head)
        .children(rows)
        .children(missing)
        .into_any_element()
}

/// A playlist with its first songs, once they are known.
fn preview(
    playlist: &PlaylistSummary,
    data: &Entity<HomeData>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let whole = data.update(cx, |data, cx| data.playlist(playlist.id, cx));
    let waits = {
        let load = whole.read(cx).load();
        load.value().is_none() && load.error().is_none()
    };
    let whole = whole.read(cx).value().cloned();
    let songs = whole.iter().flat_map(|whole| whole.songs.iter().take(3));
    let songs: Vec<(Arc<str>, Arc<str>)> = songs
        .map(|song| {
            let names: Vec<&str> = song.artists.iter().map(|it| &*it.name).collect();
            (song.title.clone(), names.join("/").into())
        })
        .collect();
    let count = match (&whole, playlist.song_count) {
        (Some(whole), _) => Some(whole.entries.len()),
        (None, count) => count.map(|count| count as usize),
    };
    let note = count.map_or_else(String::new, |count| format!("{} 首", thousands(count)));
    cards::with_songs(Thing::from(playlist), note, songs, window, cx)
        .waiting(waits)
        .into_any_element()
}

fn talk_frame(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .h(px(160.))
        .pt(px(16.))
        .pr(px(14.))
        .pb(px(12.))
        .pl(px(16.))
        .flex()
        .flex_col()
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
}

fn talk_loading(cx: &App) -> AnyElement {
    let bar = |part: f32, high: f32| Skeleton::new().w(relative(part)).h(px(high)).rounded_full();
    talk_frame(cx)
        .gap(px(12.))
        .child(bar(0.86, 13.))
        .child(bar(0.96, 9.))
        .child(bar(0.7, 9.))
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(Skeleton::new().flex_none().size(px(32.)).rounded(px(6.)))
                .child(div().flex_1().child(bar(0.5, 9.))),
        )
        .into_any_element()
}

/// Talk is chosen by what it is about: words first, the picture small.
fn talk(
    podcast: &PodcastSummary,
    episode: Arc<Episode>,
    calendar: &Calendar,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let artwork = match &podcast.artwork {
        Artwork::None => &episode.artwork,
        artwork => artwork,
    };
    let cover = episodes::art(artwork, px(32.), window, cx);
    let playing = crate::listened::is_playing(episode.id, cx);
    let (id, of) = (episode.id, podcast.id);
    let source = episodes::source(podcast.id, &podcast.title);
    let group = episodes::Group::new([episode.clone()], source.clone());
    let about = podcast.description.clone().unwrap_or_default();
    let note = format!(
        "{} · {}",
        length(episode.duration),
        calendar.ago(episode.published_at)
    );
    let theme = cx.theme();
    let over = theme.ink(0.07);
    let foot = div()
        .mt_auto()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(Cover::new(cover, px(32.)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(theme.text_small)
                .line_height(relative(1.4))
                .child(
                    div()
                        .id("talk-podcast")
                        .truncate()
                        .font_weight(FontWeight::MEDIUM)
                        .hover(|style| style.underline())
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            navigator::go(Route::Podcast(of), cx);
                        })
                        .child(SharedString::from(podcast.title.clone())),
                )
                .child(div().truncate().text_color(theme.text_tertiary).child(note)),
        )
        .child(
            PlayButton::new("talk-play", 34., move |_, _, cx| {
                if crate::listened::is_playing(id, cx).is_some() {
                    services(cx).playback.read(cx).toggle(cx);
                } else {
                    group.play(0, cx);
                }
            })
            .still()
            .plain()
            .playing(playing == Some(true)),
        );
    let card = talk_frame(cx)
        .id(("talk", id.0))
        .cursor_pointer()
        .hover(move |style| style.bg(over))
        .on_click(move |_, _, cx| navigator::go(Route::Episode(id), cx))
        .child(
            div()
                .text_size(theme.text_section)
                .line_height(relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .when(playing.is_some(), |it| it.text_color(theme.accent))
                .line_clamp(2)
                .text_ellipsis()
                .child(SharedString::from(episode.title.clone())),
        )
        .child(
            div()
                .mt(px(6.))
                .text_size(theme.text_small)
                .line_height(relative(1.5))
                .text_color(theme.text_secondary)
                .line_clamp(2)
                .text_ellipsis()
                .child(SharedString::from(about)),
        )
        .child(foot);
    ContextMenu::new(("talk-menu", id.0), card, move |_, cx| {
        let group = episodes::Group::new([episode.clone()], source.clone());
        let start: crate::song_list::Start = Rc::new(move |cx: &mut App| group.play(0, cx));
        episodes::menu(vec![episode.clone()], source.clone(), start, cx)
    })
    .into_any_element()
}

impl Render for Shelves {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div().w_full();
        if services(cx).network.read(cx).is_offline() {
            let (message, albums) = self.offline(window, cx);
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
            // Where it is, to keep it there when it changes places.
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
