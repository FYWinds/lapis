//! What stands in the rows, where no card of the whole program does.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, AppContext as _, Div, Entity, FontWeight, MouseButton, Pixels, SharedString,
    Window, div, prelude::*, px, relative,
};
use lapis_model::{Artwork, Chart, ChartEntry, Episode, PlaylistSummary, Song, Track};
use lapis_ui::{
    ActiveTheme, Card, CardShape, ContextMenu, Cover, Moved, PlayButton, ProgressBar, Skeleton,
    format::Calendar, format::length, format::thousands, tipped,
};

use super::super::below::set_source;
use super::super::data::{HomeData, chart_entry, ranked};
use super::super::going::Left;
use super::rows::SEED;
use crate::artwork;
use crate::cards;
use crate::episodes;
use crate::navigator;
use crate::route::Route;
use crate::services::services;
use crate::song_list::Start;
use crate::song_rows::Group;
use crate::song_rows::moved;
use crate::things;
use crate::things::Kind;
use crate::things::Thing;

/// Places of a chart in its column.
const PLACES: usize = 5;

pub(super) fn two(title: impl Into<SharedString>, note: SharedString, lit: bool, cx: &App) -> Div {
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

fn chart_frame(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .pt(px(12.))
        .px(px(6.))
        .pb(px(8.))
        .rounded(theme.radius_lg)
        .bg(theme.ink(0.04))
}

pub(super) fn chart_loading(at: usize, cx: &App) -> AnyElement {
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
pub(super) fn chart_column(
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
pub(super) fn preview(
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

pub(super) fn talk_loading(cx: &App) -> AnyElement {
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
pub(super) fn talk(
    episode: &Arc<Episode>,
    calendar: &Calendar,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let podcast = &episode.podcast;
    let artwork = match &podcast.artwork {
        Artwork::None => &episode.artwork,
        artwork => artwork,
    };
    let cover = episodes::art(artwork, px(32.), window, cx);
    let playing = crate::listened::is_playing(episode.id, cx);
    let (id, of) = (episode.id, podcast.id);
    let source = episodes::source(podcast.id, &podcast.title);
    let group = episodes::Group::new([episode.clone()], source);
    let (played, opened) = (group.clone(), episode.clone());
    let about = episode.description.clone().unwrap_or_default();
    let long = (!episode.duration.is_zero()).then(|| length(episode.duration));
    let ago = (episode.published_at > 0).then(|| calendar.ago(episode.published_at));
    let note: Vec<String> = long.into_iter().chain(ago).collect();
    let note = note.join(" · ");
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
            PlayButton::new("talk-play", 34., move |_, _, cx| played.toggle(0, cx))
                .still()
                .plain()
                .playing(playing == Some(true)),
        );
    let card = talk_frame(cx)
        .id(("talk", id.0))
        .cursor_pointer()
        .hover(move |style| style.bg(over))
        .on_click(move |_, _, cx| episodes::open(&opened, cx))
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
    ContextMenu::new(("talk-menu", id.0), card, move |_, cx| group.menu(0, cx)).into_any_element()
}

pub(super) fn seed_card(song: &Arc<Song>, window: &mut Window, cx: &mut App) -> AnyElement {
    let artwork = &song.album.artwork;
    let side = px(SEED);
    let cover = artwork::cover(artwork, artwork::seed(&song.album), side, window, cx);
    let playback = services(cx).playback.read(cx);
    let track = Track::Song(song.id);
    let is_current = playback.track() == Some(track);
    let playing = is_current && playback.is_playing();
    let group = Group::new([song.clone()], set_source(&song.title));
    let (played, menu) = (group.clone(), group);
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
        .when_some(song.album.id, |card, album| {
            card.cursor_pointer()
                .on_click(move |_, _, cx| navigator::go(Route::Album(album), cx))
        })
        .child(Cover::new(cover, side).radius(cx.theme().radius_lg))
        .child(play);
    let card = tipped("seed-tip", names.join(" / "), card);
    ContextMenu::new("seed-menu", card, move |_, cx| menu.menu(0, cx)).into_any_element()
}

pub(super) fn resume_card(
    left: &Left,
    calendar: &Calendar,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let shape = CardShape::Row;
    let played = left.clone();
    let play = move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| played.toggle(cx);
    let from_menu = left.clone();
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
    let opened = episode.clone();
    let card = Card::new(("left-episode", id.0), shape, width, episode.title.clone())
        .cover(cover)
        .details(format!("播客 · {}", left.short()))
        .playing(left.playing(cx))
        .on_open(move |_, _, cx| episodes::open(&opened, cx))
        .on_play(play)
        .menu(move |_, cx| {
            let left = from_menu.clone();
            let start: Start = Rc::new(move |cx| left.toggle(cx));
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
