//! The songs at the top of the shelves, and the shortcuts below them.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, Context, Div, Effect, ElementId, FontWeight, SharedString, Window, div,
    prelude::*, px, radians, relative, with_effect,
};
use lapis_store::Pin;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Cover, CoverArt, DropdownMenu, Icon,
    IconButton, IconName, Menu, MenuItem, Message, PlayButton, Skeleton, metrics, motion,
    page_width,
};

use super::super::spines::Spines;
use super::parts::two;
use super::{Shelves, is_renewable, shown};
use crate::data::arrangement;
use crate::data::artwork;
use crate::data::days;
use crate::login;
use crate::pages::part::Stand;
use crate::playing::roaming;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator;
use crate::shell::route::Route;
use crate::text::{common, home_shelves as text};
use crate::things::Thing;
use crate::things::song_rows::Group;

/// Maximum number of songs at the top.
const LEAD: usize = 30;
/// Duration of one rotation of the refresh icon.
const ROUND: Duration = Duration::from_millis(700);

/// State of the songs at the top.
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

/// Links to the other pages with daily songs, in a menu if there is little room.
fn others(is_narrow: bool) -> Vec<AnyElement> {
    if is_narrow {
        let more = IconButton::new("lead-more-button", IconName::Ellipsis);
        let menu = DropdownMenu::new("lead-more", more.tooltip(common::more()), |_, _| {
            let items = Route::OTHER_DAILY.map(navigator::menu_item);
            items.into_iter().fold(Menu::new(), Menu::item)
        });
        return vec![menu.into_any_element()];
    }
    let buttons = Route::OTHER_DAILY.map(|route| {
        navigator::button(route)
            .variant(ButtonVariant::Ghost)
            .into_any_element()
    });
    buttons.into()
}

impl Shelves {
    fn lead(&self, cx: &mut App) -> Lead {
        if services(cx).network.read(cx).is_offline() {
            let group = self.data.read(cx).downloads();
            let note = common::songs(group.picks.len());
            return Lead::There {
                title: common::downloads().into(),
                note: note.into(),
                route: Route::Downloads,
                group,
                why: Vec::new(),
            };
        }
        if account::is_signed_in(cx) {
            let daily = self.data.update(cx, |data, cx| data.daily(cx));
            match Stand::of(&daily, cx) {
                Stand::There(songs, _) if songs.is_empty() => {}
                Stand::There(songs, _) => {
                    let day = days::day();
                    let note = format!(
                        "{} {} · {}",
                        days::date(day),
                        days::short_weekday(day),
                        common::songs(songs.len())
                    );
                    let why = songs.iter().map(|it| it.reason.clone().map(Into::into));
                    let why = why.collect();
                    let songs = songs.into_iter().map(|it| Arc::new(it.song));
                    return Lead::There {
                        title: common::daily().into(),
                        note: note.into(),
                        route: Route::Daily,
                        group: Group::new(songs, days::source()),
                        why,
                    };
                }
                Stand::Failed(_) => return Lead::Failed(text::daily_not_loaded(), Route::Daily),
                Stand::Coming => {
                    return Lead::Coming {
                        title: common::daily(),
                        route: Route::Daily,
                    };
                }
            }
        }
        // Without an account, or before there are any recommendations, show
        // the hot songs chart.
        let charts = self.data.update(cx, |data, cx| data.charts(cx));
        let coming = Lead::Coming {
            title: text::hot_songs(),
            route: Route::Charts,
        };
        let failed = Lead::Failed(text::hot_songs_not_loaded(), Route::Charts);
        match Stand::of(&charts, cx) {
            Stand::There(..) => {}
            Stand::Coming => return coming,
            Stand::Failed(_) => return failed,
        }
        let data = self.data.read(cx);
        let hot = (data.all_charts(cx)).find(|chart| chart.title.contains("热歌"));
        let Some(chart) = hot.or_else(|| data.all_charts(cx).next()).cloned() else {
            return failed;
        };
        let whole = self.data.update(cx, |data, cx| data.playlist(chart.id, cx));
        match Stand::of(&whole, cx) {
            Stand::There(whole, _) => {
                let count = common::songs(whole.entries.len());
                let note = format!("{} · {count}", chart.schedule);
                let songs: Vec<_> = whole.songs.into_iter().take(LEAD).map(Arc::new).collect();
                let why = (1..=songs.len()).map(|rank| Some(text::rank(rank).into()));
                Lead::There {
                    title: chart.title.clone().into(),
                    note: note.into(),
                    route: Route::Chart(chart.id),
                    why: why.collect(),
                    group: Group::new(songs, Thing::from(&chart).source()),
                }
            }
            Stand::Failed(_) => failed,
            Stand::Coming => coming,
        }
    }

    pub(super) fn top(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let offline = services(cx).network.read(cx).is_offline();
        let lead = self.lead(cx);
        let width = page_width(window, cx);
        let narrow = width < px(680.);
        let others = (!offline && account::is_signed_in(cx)).then(|| others(width < px(900.)));
        let (title, note, route) = match &lead {
            Lead::There {
                title, note, route, ..
            } => (title.clone(), note.clone(), *route),
            Lead::Coming { title, route } => ((*title).into(), "".into(), *route),
            Lead::Failed(_, route) => {
                let title = match route {
                    Route::Daily => common::daily(),
                    _ => text::hot_songs(),
                };
                (title.into(), "".into(), *route)
            }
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
            Some(true) => (IconName::PauseFilled, common::pause()),
            _ => (IconName::PlayFilled, common::play_all()),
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
                    Button::new("lead-open", text::see_list())
                        .on_click(move |_, _, cx| navigator::go(route, cx)),
                )
            })
            .children(others.into_iter().flatten())
            .child(div().flex_1())
            .when(!offline, |header| {
                let again = IconButton::new("renew-all", IconName::RefreshCw)
                    .tooltip(common::another_batch())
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
                        .tooltip(text::arrange())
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
                    _ => (text::no_downloads(), false),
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
                        Button::new("lead-retry", common::retry())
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

    // The shortcuts.

    /// Shortcuts to pages that are not in the sidebar. Unlike the rows, they
    /// cannot be hidden.
    pub(super) fn ways(&self, window: &mut Window, cx: &mut App) -> Option<Div> {
        if services(cx).network.read(cx).is_offline() {
            return None;
        }
        let narrow = page_width(window, cx) < px(680.);
        let scale = if narrow { 0.8 } else { 1. };
        let side = px((56_f32 * scale).round());
        let signed_in = account::is_signed_in(cx);
        let roam = signed_in.then(|| {
            let song = roaming::song(cx);
            let song = song.and_then(|id| services(cx).songs.read(cx).shown(id));
            let playback = services(cx).playback.read(cx);
            let is_on = roaming::is_on(playback);
            let playing = is_on && playback.is_playing();
            let has_begun = roaming::roam(playback).has_begun();
            let note = song.as_ref().map(|song| match (is_on, has_begun) {
                (true, _) => text::roaming_at(&song.title),
                (_, true) => text::roaming_left_at(&song.title),
                _ => text::roaming_starts_with(&song.title),
            });
            let art = match &song {
                Some(song) => {
                    let artwork = &song.album.artwork;
                    artwork::cover(artwork, artwork::seed(&song.album), side, window, cx)
                }
                None => CoverArt::Loading,
            };
            let art = Cover::new(art, side).radius(side / 2.).into_any_element();
            let play = PlayButton::new("roam-play", 34., |_, _, cx| roaming::toggle(cx))
                .still()
                .plain()
                .playing(playing);
            let play = (!narrow).then(|| play.into_any_element());
            let way = Way {
                id: "way-roam",
                title: common::roaming(),
                note,
                art,
                end: play,
                lit: is_on,
                route: Route::Roam,
                pin: Pin::Roam,
            };
            way.draw(cx)
        });
        self.data.update(cx, |data, cx| data.charts(cx));
        let chart = self.data.read(cx).ordered_charts(cx).first().copied();
        let chart = chart.cloned();
        let (top, waits) = match &chart {
            Some(chart) => self
                .data
                .update(cx, |data, cx| data.first_places(chart, cx)),
            None => (Vec::new(), true),
        };
        let chart = chart.as_ref();
        let note = chart
            .zip(top.first())
            .map(|(chart, first)| text::first_place(&chart.title, &first.title));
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
        // Each cover is a little smaller than the one in front of it.
        let step = 20. * scale;
        let all = side + px(step * (shown - 1) as f32);
        let covers = covers.into_iter().enumerate().rev().map(|(at, cover)| {
            let part = 1. - 0.14 * at as f32;
            let small = px((side.as_f32() * part).round());
            let inset = metrics::centering(side, small, window);
            div()
                .absolute()
                .left(px(step * at as f32) + inset)
                .top(inset)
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
        let charts = Way {
            id: "way-charts",
            title: common::charts(),
            note,
            art: covers.into_any_element(),
            end: arrow,
            lit: false,
            route: Route::Charts,
            pin: Pin::Charts,
        };
        let charts = charts.draw(cx);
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
                .child(two(
                    text::signed_out(),
                    text::signed_out_hint().into(),
                    false,
                    cx,
                ))
                .child(
                    Button::new("way-login", common::sign_in())
                        .on_click(|_, _, cx| login::open(cx)),
                )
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
}

/// A shortcut below the songs at the top.
struct Way {
    id: &'static str,
    title: &'static str,
    /// `None` while it is loading.
    note: Option<String>,
    art: AnyElement,
    end: Option<AnyElement>,
    lit: bool,
    route: Route,
    pin: Pin,
}

impl Way {
    fn draw(self, cx: &App) -> AnyElement {
        let Self {
            id,
            title,
            route,
            pin,
            ..
        } = self;
        let theme = cx.theme();
        let (ground, over) = (theme.ink(0.05), theme.ink(0.08));
        let words = match self.note {
            Some(note) => two(title, note.into(), self.lit, cx),
            None => two(title, "".into(), self.lit, cx).child(
                Skeleton::new()
                    .mt(px(4.))
                    .w(relative(0.6))
                    .h(px(8.))
                    .rounded_full(),
            ),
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
            .child(self.art)
            .child(words)
            .children(self.end);
        let menu = ContextMenu::new((ElementId::from(id), "menu"), way, move |_, cx| {
            Menu::new()
                .item(
                    MenuItem::new(common::open())
                        .icon(IconName::ArrowRight)
                        .on_select(move |_, cx| navigator::go(route, cx)),
                )
                .item(arrangement::pin_item(pin, title.into(), cx))
        });
        div().flex_1().min_w_0().child(menu).into_any_element()
    }
}
