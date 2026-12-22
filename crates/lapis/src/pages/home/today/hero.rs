//! The large tile: what to listen to at this time of the day, and the covers
//! of the songs to come in a pile. With the next song the pile moves one step.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, Div, Effect, ElementId, Entity, FontWeight, IntoElement,
    SharedString, Window, black, div, point, prelude::*, px, relative, white, with_effect,
};
use gpui_base::transition;
use lapis_model::{Artwork, FeatureTarget, HomeKind, PlaylistId, Song, SongId, Track};
use lapis_player::Timer;
use lapis_ui::format::{length, thousands};
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, ContextMenu, Cover, DropdownMenu, IconButton, IconName,
    Levels, Menu, MenuItem, Message, Skeleton, motion, tipped,
};

use super::{Today, Turning};
use crate::asked::Asked;
use crate::pages::files;
use crate::pages::home::data::HomeData;
use crate::pages::home::item::{self, Play};
use crate::route::Route;
use crate::services::services;
use crate::song_rows::Group;
use crate::things::{self, Kind, Summary, Thing};
use crate::{artwork, days, navigator};

/// How long the pile takes to move.
const STEP: Duration = Duration::from_millis(420);
const PILE: usize = 4;
/// Of more songs than this nobody adds up how long they take.
const SUMMED: usize = 200;
const SLEEPS: [u64; 3] = [15, 30, 60];

/// One thing it can show.
#[derive(Clone)]
pub struct Choice {
    title: SharedString,
    why: SharedString,
    from: SharedString,
    route: Route,
    play: Play,
    /// The first songs of it, or all of them.
    songs: Vec<Arc<Song>>,
    /// They are still to come.
    waits: bool,
    facts: SharedString,
}

pub enum Choices {
    There(Vec<Choice>),
    Coming,
    Failed,
}

/// A cover on the pile. Where it is goes from 0, in front, to the back.
struct Card {
    song: Arc<Song>,
    from: f32,
    to: f32,
    since: Instant,
    /// It was not there before.
    comes: bool,
    leaves: bool,
}

#[derive(Default)]
pub struct Pile {
    cards: Vec<Card>,
}

impl Card {
    fn done(&self) -> f32 {
        let part = motion::passed(self.since) / STEP.as_secs_f32();
        motion::EMPHASIZED_OUT.sample(part.min(1.))
    }

    fn at(&self) -> f32 {
        self.from + (self.to - self.from) * self.done()
    }
}

impl Pile {
    /// The songs to come, the first in front. Each keeps its cover, which only
    /// moves.
    fn set(&mut self, songs: &[Arc<Song>]) {
        self.cards.retain(|card| !card.leaves || card.done() < 1.);
        let there = self.cards.iter().filter(|card| !card.leaves);
        if there
            .map(|card| card.song.id)
            .eq(songs.iter().map(|song| song.id))
        {
            return;
        }
        let is_first = self.cards.is_empty();
        let now = Instant::now();
        let mut old = std::mem::take(&mut self.cards);
        for (at, song) in songs.iter().enumerate() {
            let to = at as f32;
            let known = old
                .iter()
                .position(|card| card.song.id == song.id && !card.leaves);
            let card = match known {
                Some(place) => {
                    let card = old.remove(place);
                    Card {
                        from: card.at(),
                        to,
                        since: now,
                        comes: false,
                        ..card
                    }
                }
                None => Card {
                    song: song.clone(),
                    from: if is_first { to } else { to + 1.4 },
                    to,
                    since: now,
                    comes: !is_first,
                    leaves: false,
                },
            };
            self.cards.push(card);
        }
        self.cards.extend(old.into_iter().map(|card| {
            if card.leaves {
                return card;
            }
            Card {
                from: card.at(),
                to: -1.6,
                since: now,
                leaves: true,
                comes: false,
                ..card
            }
        }));
    }
}

#[expect(clippy::too_many_arguments, reason = "each is said once, by name")]
fn of_playlist(
    id: PlaylistId,
    title: Arc<str>,
    why: Option<Arc<str>>,
    from: Option<Arc<str>>,
    artwork: Artwork,
    near: bool,
    data: &Entity<HomeData>,
    cx: &mut App,
) -> Choice {
    let is_chart = matches!(things::playlist_route(id, cx), Route::Chart(_));
    let whole = near.then(|| data.update(cx, |data, cx| data.playlist(id, cx)));
    let waits = whole.as_ref().is_some_and(|whole| {
        let load = whole.read(cx).load();
        load.value().is_none() && load.error().is_none()
    });
    let whole = whole.and_then(|whole| whole.read(cx).value().cloned());
    let kind = if is_chart {
        Kind::Chart(id)
    } else {
        Kind::Playlist(id)
    };
    let name = whole.as_ref().map(|whole| whole.summary.title.clone());
    let name = from.or(name).unwrap_or_else(|| title.clone());
    let thing = Thing {
        kind,
        title: name.clone(),
        artwork,
        summary: Summary::Unknown,
    };
    let mut facts = String::new();
    let mut songs = Vec::new();
    if let Some(whole) = &whole {
        let count = whole.entries.len();
        facts = format!("{} 首", thousands(count));
        let known = services(cx).songs.clone();
        if count <= SUMMED {
            let ids: Vec<SongId> = whole.entries.iter().map(|entry| entry.song).collect();
            let store = known.read(cx);
            let lengths = ids
                .iter()
                .map(|id| store.song(*id).map(|song| song.duration));
            match lengths.sum::<Option<Duration>>() {
                Some(sum) => facts = format!("{facts} · {}", length(sum)),
                None => known.update(cx, |known, cx| known.want(ids.into_iter(), cx)),
            }
        }
        songs = whole.songs.iter().cloned().map(Arc::new).collect();
    }
    Choice {
        title: title.into(),
        why: why.map(Into::into).unwrap_or_default(),
        from: name.into(),
        route: kind.route(),
        play: Play::Thing(thing),
        songs,
        waits,
        facts: facts.into(),
    }
}

/// What it offers now. Of the one that `shown` counts to all is asked for.
pub fn choices(shown: usize, data: &Entity<HomeData>, cx: &mut App) -> Choices {
    if services(cx).network.read(cx).is_offline() {
        let songs = item::downloaded(cx);
        if songs.is_empty() {
            return Choices::Failed;
        }
        let sum = songs.iter().map(|song| song.duration).sum();
        let facts = format!("{} 首 · {}", thousands(songs.len()), length(sum));
        return Choices::There(vec![Choice {
            title: "没有网络，听下载好的".into(),
            why: "这些歌都在这台电脑上".into(),
            from: "下载好的歌".into(),
            route: Route::Downloads,
            play: Play::Group(Group::new(songs.clone(), files::downloads_source())),
            songs,
            waits: false,
            facts: facts.into(),
        }]);
    }
    let today = data.update(cx, |data, cx| data.section(HomeKind::Today, cx));
    let (is_there, has_failed) = {
        let load = today.read(cx).load();
        (load.value().is_some(), load.error().is_some())
    };
    if !is_there {
        return if has_failed {
            Choices::Failed
        } else {
            Choices::Coming
        };
    }
    let features = data.read(cx).features(cx);
    // The other two have tiles of their own.
    let lists = features.into_iter().filter_map(|it| match it.target {
        FeatureTarget::Playlist(id) => Some((id, it)),
        _ => None,
    });
    let lists: Vec<_> = lists.collect();
    if !lists.is_empty() {
        let near = shown % lists.len();
        let all = lists.into_iter().enumerate().map(|(at, (id, it))| {
            let (title, why, artwork) = (it.title, it.reason, it.artwork);
            of_playlist(id, title, why, it.subtitle, artwork, at == near, data, cx)
        });
        return Choices::There(all.collect());
    }
    let charts = data.update(cx, |data, cx| {
        data.section(HomeKind::Playlists, cx);
        data.charts(cx)
    });
    let cards = data.read(cx).cards(cx);
    if !cards.is_empty() {
        let count = cards.len().min(3);
        let near = shown % count;
        let all = cards.into_iter().take(count).enumerate();
        let all = all.map(|(at, card)| {
            let why = Some("按你平常听的挑的".into());
            of_playlist(
                card.id,
                card.title,
                why,
                None,
                card.artwork,
                at == near,
                data,
                cx,
            )
        });
        return Choices::There(all.collect());
    }
    let Some(chart) = data.read(cx).ordered_charts(cx).into_iter().next() else {
        let load = charts.read(cx).load();
        return if load.value().is_some() || load.error().is_some() {
            Choices::Failed
        } else {
            Choices::Coming
        };
    };
    things::know_chart(chart.id, cx);
    let title = "先听听大家在听什么".into();
    let why = Some("多听几首、点几颗红心，之后这里会按你的口味换".into());
    let (from, artwork) = (Some(chart.title.clone()), chart.artwork.clone());
    let chart = of_playlist(chart.id, title, why, from, artwork, true, data, cx);
    Choices::There(vec![chart])
}

/// When playing stops by itself, as a time of the day.
fn stops(cx: &App) -> Option<String> {
    match services(cx).playback.read(cx).snapshot().timer? {
        Timer::TrackEnd => Some("播完这首停".to_owned()),
        Timer::At(at) => {
            let rest = at.saturating_duration_since(Instant::now());
            let then = days::now().checked_add(rest).ok()?.time();
            Some(format!("{:02}:{:02} 停", then.hour(), then.minute()))
        }
    }
}

fn sleep_menu(cx: &App) -> Menu {
    let timer = services(cx).playback.read(cx).snapshot().timer;
    let menu = SLEEPS.into_iter().fold(Menu::new(), |menu, minutes| {
        let time = Duration::from_secs(minutes * 60);
        menu.item(
            MenuItem::new(format!("{minutes} 分钟后停"))
                .chosen(false)
                .on_select(move |_, cx| services(cx).engine.player().stop_in(time)),
        )
    });
    let menu = menu.item(
        MenuItem::new("播完这首停")
            .chosen(timer == Some(Timer::TrackEnd))
            .on_select(|_, cx| services(cx).engine.player().stop_after_track()),
    );
    match timer {
        Some(_) => menu.separator().item(
            MenuItem::new("不停").on_select(|_, cx| services(cx).engine.player().cancel_timer()),
        ),
        None => menu,
    }
}

/// How large everything is in it.
struct Sizes {
    side: f32,
    step: f32,
    around: (f32, f32),
    gap: f32,
    title: f32,
    /// The pile stands over the words.
    is_high: bool,
}

impl Sizes {
    fn of(w: f32, h: f32) -> Self {
        if w / h <= 1.4 {
            let side = (h - 244.).min(0.6 * w);
            return Self {
                side,
                step: (w - 56. - side) / 3.,
                around: (28., 28.),
                gap: 22.,
                title: 28.,
                is_high: true,
            };
        }
        let is_tight = w <= 600. && h <= 270.;
        let side = (h - 48.).min(w * if is_tight { 0.34 } else { 0.37 });
        Self {
            side,
            step: side * 0.115,
            around: if is_tight { (20., 20.) } else { (24., 22.) },
            gap: if is_tight { 18. } else { 24. },
            title: if is_tight { 24. } else { 28. },
            is_high: false,
        }
    }
}

impl Today {
    /// The songs on the pile: what plays from it and what comes after, or its
    /// first ones.
    fn coming(choice: &Choice, playing: Option<bool>, cx: &mut App) -> Vec<Arc<Song>> {
        let first = || choice.songs.iter().take(PILE).cloned().collect();
        if playing.is_none() {
            return first();
        }
        let services = services(cx);
        let (playback, store) = (services.playback.read(cx), services.songs.read(cx));
        let current = playback.track().into_iter();
        let queue = &playback.snapshot().queue;
        let tracks = current.chain(queue.upcoming().map(|entry| entry.track));
        let ids = tracks.filter_map(|track| match track {
            Track::Song(id) => Some(id),
            _ => None,
        });
        let ids: Vec<SongId> = ids.take(PILE).collect();
        let songs = ids.iter().filter_map(|id| store.song(*id).cloned());
        let mut songs: Vec<Arc<Song>> = songs.collect();
        // After a start of the program only their numbers are known.
        if songs.len() < ids.len() {
            let store = services.songs.clone();
            store.update(cx, |store, cx| store.want(ids.into_iter(), cx));
        }
        // The same one again is no other cover.
        let mut seen = Vec::new();
        songs.retain(|song| {
            let is_new = !seen.contains(&song.id);
            seen.push(song.id);
            is_new
        });
        if songs.is_empty() { first() } else { songs }
    }

    pub(super) fn hero(
        &mut self,
        w: f32,
        h: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, Option<bool>) {
        let sizes = Sizes::of(w, h);
        let body = div()
            .absolute()
            .inset_0()
            .px(px(sizes.around.0))
            .py(px(sizes.around.1))
            .flex()
            .gap(px(sizes.gap))
            .map(|body| {
                if sizes.is_high {
                    body.flex_col_reverse()
                } else {
                    body.items_center()
                }
            });
        let choices = choices(self.shown, &self.data, cx);
        let all = match choices {
            Choices::There(all) => all,
            Choices::Coming => return (pending(body, &sizes, cx), None),
            Choices::Failed => {
                let today = self
                    .data
                    .update(cx, |data, cx| data.section(HomeKind::Today, cx));
                let message = if services(cx).network.read(cx).is_offline() {
                    Message::new(IconName::WifiOff, "没有网络").text("下载过的歌会在这里")
                } else {
                    Message::new(IconName::CircleAlert, "推荐没能加载出来")
                        .text("其他格子还能用")
                        .action(
                            Button::new("retry-today", "重试")
                                .icon(IconName::RotateCw)
                                .on_click(move |_, _, cx| again(&today, cx)),
                        )
                };
                let body = body.items_center().justify_center().child(message);
                return (body.into_any_element(), None);
            }
        };
        // What plays is what it shows.
        let from = all
            .iter()
            .position(|choice| choice.play.playing(cx).is_some());
        // It comes to the front when it begins, and can be turned away from.
        if from != self.playing {
            self.playing = from;
            self.shown = from.unwrap_or(self.shown);
        }
        let shown = self.shown % all.len();
        let choice = all[shown].clone();
        let playing = choice.play.playing(cx);
        let coming = Self::coming(&choice, playing, cx);
        if !coming.is_empty() {
            self.pile.set(&coming);
        }
        let pile = self.pile(&choice, &sizes, window, cx);
        let words = self.words(&choice, all.len(), playing, &sizes, window, cx);
        (body.child(words).child(pile).into_any_element(), playing)
    }

    fn words(
        &mut self,
        choice: &Choice,
        count: usize,
        playing: Option<bool>,
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (opacity, below) = self.turning(Turning::Words, window, cx);
        let stops = stops(cx);
        let theme = cx.theme();
        let (icon, say) = (
            self.period.icon(),
            if playing.is_some() {
                "正在放"
            } else {
                "现在听"
            },
        );
        let above = div()
            .flex_none()
            .h(px(20.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(theme.text_small)
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .child(
                lapis_ui::Icon::new(icon)
                    .size(px(14.))
                    .color(theme.text_secondary),
            )
            .child(say)
            .children(playing.map(|moving| Levels::new(px(12.), theme.accent, moving)))
            .children(stops.map(|stops| {
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text_tertiary)
                    .child(stops)
            }));
        let route = choice.route;
        let from = div()
            .mt(px(6.))
            .min_w_0()
            .flex()
            .gap(px(8.))
            .text_size(theme.text_small)
            .line_height(relative(1.4))
            .text_color(theme.text_tertiary)
            .whitespace_nowrap()
            .child(
                div()
                    .id("today-source")
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, _, cx| navigator::go(route, cx))
                    .child(choice.from.clone()),
            )
            .child(div().flex_none().child(choice.facts.clone()));
        let (sign, label) = match playing {
            Some(true) => (IconName::PauseFilled, "暂停"),
            Some(false) => (IconName::PlayFilled, "继续"),
            None => (IconName::PlayFilled, "播放"),
        };
        let play = choice.play.clone();
        let other = (count > 1).then(|| {
            Button::new("today-other", "换一个")
                .icon(IconName::RefreshCw)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.turn(Turning::Words, |this, _| this.shown += 1, cx);
                }))
        });
        let is_set = services(cx).playback.read(cx).snapshot().timer.is_some();
        let accent = cx.theme().accent;
        let timer = self.period.is_night().then(|| {
            let button = IconButton::new("today-timer-button", IconName::Timer)
                .icon_size(px(17.))
                .tooltip("定时停止")
                .when(is_set, |button| button.color(accent));
            DropdownMenu::new("today-timer", button, |_, cx| sleep_menu(cx))
        });
        let acts = div()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap(px(8.))
            .child(
                Button::new("today-play", label)
                    .icon(sign)
                    .variant(ButtonVariant::Primary)
                    .on_click(move |_, _, cx| play.toggle(cx)),
            )
            .children(other)
            .children(timer);
        let theme = cx.theme();
        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!sizes.is_high, |words| words.h_full())
            .flex()
            .flex_col()
            .relative()
            .top(px(below))
            .opacity(opacity)
            .child(above)
            .child(
                div()
                    .mt(px(if sizes.title < 28. || sizes.is_high {
                        4.
                    } else {
                        8.
                    }))
                    .text_size(px(sizes.title))
                    .line_height(relative(1.28))
                    .font_weight(FontWeight::BOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(choice.title.clone()),
            )
            .child(
                div()
                    .mt(px(6.))
                    .line_height(relative(1.5))
                    .text_color(theme.text_secondary)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(choice.why.clone()),
            )
            .child(from)
            .child(div().flex_1())
            .child(acts)
    }

    fn pile(
        &mut self,
        choice: &Choice,
        sizes: &Sizes,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (side, step) = (sizes.side.floor(), sizes.step);
        if self.pile.cards.is_empty() {
            return match &choice.play {
                _ if choice.waits => waiting_pile(sizes, cx),
                // Its songs cannot be had, but it plays.
                Play::Thing(thing) => {
                    let cover = artwork::cover(&thing.artwork, 0, px(side), window, cx);
                    let cover = Cover::new(cover, px(side)).radius(cx.theme().radius_lg);
                    div().flex_none().w(px(side + 3. * step)).child(cover)
                }
                _ => div(),
            };
        }
        let mut moving = false;
        let mut cards = Vec::new();
        // The ones behind are drawn first, and the one that goes last.
        let mut order: Vec<usize> = (0..self.pile.cards.len()).collect();
        order.sort_by(|&a, &b| {
            let depth = |at: usize| {
                let card = &self.pile.cards[at];
                if card.leaves { -2. } else { card.to }
            };
            depth(b).total_cmp(&depth(a))
        });
        for index in order {
            let card = &self.pile.cards[index];
            let done = if cx.reduce_motion() { 1. } else { card.done() };
            moving |= done < 1.;
            let at = card.from + (card.to - card.from) * done;
            let song = card.song.clone();
            let (opacity, scale) = match (card.comes, card.leaves) {
                (true, _) => (done, 1. - at * 0.09),
                (_, true) => (1. - done, 1. - 0.04 * done),
                _ => (1., 1. - at * 0.09),
            };
            let (is_front, leaves) = (card.to == 0., card.leaves);
            let is_over = self.over == Some(song.id) && !leaves;
            let veil = transition(
                ElementId::from(("today-veil", song.id.0)),
                if is_over { 0.08 } else { 0.17 },
                motion::fade(),
                window,
                cx,
            );
            let picture = &song.album.artwork;
            let cover = artwork::cover(picture, artwork::seed(&song.album), px(side), window, cx);
            let theme = cx.theme();
            let radius = theme.radius_lg;
            let caption = (at < 0.25 && at > -0.25).then(|| {
                let names: Vec<&str> = song.artists.iter().map(|artist| &*artist.name).collect();
                div()
                    .absolute()
                    .left(px(8.))
                    .bottom(px(8.))
                    .max_w(px(side - 16.))
                    .h(px(24.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .rounded(px(12.))
                    .bg(black().opacity(0.55))
                    .text_color(white())
                    .text_size(theme.text_caption)
                    .whitespace_nowrap()
                    .opacity(1. - at.abs() * 4.)
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(song.title.clone())),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_shrink(100.)
                            .truncate()
                            .opacity(0.75)
                            .child(names.join("/")),
                    )
            });
            let face = div()
                .relative()
                .size(px(side))
                .rounded(radius)
                .bg(theme.over_window(0.12))
                .shadow(vec![gpui::BoxShadow {
                    color: black().opacity(0.55),
                    offset: point(px(0.), px(14.)),
                    blur_radius: px(30.),
                    spread_radius: px(-14.),
                    inset: false,
                }])
                .child(Cover::new(cover, px(side)).radius(radius))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded(radius)
                        .bg(theme.window)
                        .opacity((at.max(0.) * veil).min(1.)),
                )
                .children(caption);
            let face = with_effect(
                face,
                Effect::new()
                    .origin(relative(1.), relative(0.5))
                    .scale(scale)
                    .opacity(opacity)
                    .translate(point(px(at * step), px(0.))),
            );
            let id = song.id;
            let (pressed, play) = (choice.clone(), choice.play.clone());
            let target =
                div()
                    .id(("today-cover", id.0))
                    .size(px(side * scale))
                    .when(!leaves, |target| {
                        target
                            .cursor_pointer()
                            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                                if *over {
                                    this.over = Some(id);
                                } else if this.over == Some(id) {
                                    this.over = None;
                                }
                                cx.notify();
                            }))
                            .on_click(move |_, _, cx| start_at(&pressed, id, cx))
                    });
            let target = if is_front || leaves {
                target.into_any_element()
            } else {
                let tip = format!("从《{}》开始", song.title);
                tipped(("today-tip", id.0), tip, target).into_any_element()
            };
            let menu = move |_: &mut Window, cx: &mut App| match &play {
                Play::Thing(thing) => things::song_menu(thing, id, cx),
                _ => Menu::new(),
            };
            // An effect leaves what can be pressed where it was laid out, so that
            // is a part of its own, where the cover is seen.
            let small = side * (1. - scale);
            let target = div()
                .absolute()
                .top(px(small / 2.))
                .left(px(at * step + small))
                .child(ContextMenu::new(("today-song", id.0), target, menu));
            cards.push(div().absolute().top_0().left_0().child(face).child(target));
        }
        if moving {
            window.request_animation_frame();
        }
        div()
            .relative()
            .flex_none()
            .w(px(side + 3. * step))
            .h(px(side))
            .children(cards)
    }
}

/// Plays from one of the covers on, or pauses what plays.
fn start_at(choice: &Choice, id: SongId, cx: &mut App) {
    let playback = services(cx).playback.read(cx);
    if choice.play.playing(cx).is_some() && playback.track() == Some(Track::Song(id)) {
        return playback.toggle(cx);
    }
    match &choice.play {
        Play::Thing(thing) => things::play_from(thing, id, cx),
        Play::Group(group) => {
            let at = group.picks.iter().position(|pick| pick.song.id == id);
            group.play(at, cx);
        }
        _ => {}
    }
}

fn again<T: Clone + Send + 'static>(asked: &Entity<Asked<T>>, cx: &mut App) {
    asked.update(cx, |asked, cx| asked.again(cx));
}

fn pending(body: Div, sizes: &Sizes, cx: &App) -> AnyElement {
    let bar =
        |wide: gpui::DefiniteLength, high: f32| Skeleton::new().w(wide).h(px(high)).rounded_full();
    let button = |wide: f32| Skeleton::new().w(px(wide)).h(px(32.)).rounded(px(8.));
    let words = div()
        .flex_1()
        .min_w_0()
        .when(!sizes.is_high, |words| words.h_full())
        .flex()
        .flex_col()
        .child(bar(px(52.).into(), 9.))
        .child(div().mt(px(20.)).child(bar(relative(0.82), 20.)))
        .child(div().mt(px(16.)).child(bar(relative(0.64), 10.)))
        .child(div().flex_1())
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(button(92.))
                .child(button(88.)),
        );
    body.child(words)
        .child(waiting_pile(sizes, cx))
        .into_any_element()
}

fn waiting_pile(sizes: &Sizes, cx: &App) -> Div {
    let side = px(sizes.side.floor());
    let radius = cx.theme().radius_lg;
    let covers = (0..PILE).rev().map(|at| {
        let at = at as f32;
        let cover = div()
            .size(side)
            .rounded(radius)
            .bg(cx.theme().over_window(0.1 - at * 0.02));
        div().absolute().top_0().left_0().child(with_effect(
            cover,
            Effect::new()
                .origin(relative(1.), relative(0.5))
                .scale(1. - at * 0.09)
                .translate(point(px(at * sizes.step), px(0.))),
        ))
    });
    div()
        .relative()
        .flex_none()
        .w(side + px(3. * sizes.step))
        .h(side)
        .children(covers)
}
