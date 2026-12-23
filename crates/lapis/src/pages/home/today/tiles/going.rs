//! Tiles for resuming playback, and tiles that list episodes.

use std::{rc::Rc, sync::Arc};

use gpui::{AnyElement, App, Div, FontWeight, SharedString, Window, div, prelude::*, px, relative};
use lapis_model::{Episode, HomeKind};
use lapis_ui::{
    ActiveTheme, Cover, CoverArt, Ground, Grounded, Icon, IconName, ProgressRing, tipped,
};

use super::super::Period;
use super::super::places::Size;
use super::parts::{Head, Shape, Small, failed, inside, pending, quiet};
use super::{Drawn, Frame, drawn};
use crate::data::artwork;
use crate::pages::home::going;
use crate::pages::home::going::Left;
use crate::pages::part::Stand;
use crate::shell::account;
use crate::shell::route::Route;
use crate::text::{common, home_today as text};
use crate::things::episodes;

/// A play button inside a ring that shows how much has been played.
fn ring(
    id: usize,
    part: f32,
    side: f32,
    playing: Option<bool>,
    tip: &'static str,
    act: impl Fn(&mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let (icon, tip) = match playing {
        Some(true) => (IconName::PauseFilled, common::pause()),
        _ => (IconName::PlayFilled, tip),
    };
    let text = cx.theme().text;
    let face = div()
        .relative()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .child(
            div().absolute().inset_0().child(
                ProgressRing::new(("part", id), part, px(side))
                    .thickness(2.)
                    .quiet(playing.is_none()),
            ),
        )
        .child(Icon::new(icon).size(px((side * 0.37).round())).color(text));
    div()
        .id(("go", id))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            act(cx);
        })
        .child(tipped(("go-tip", id), tip, face))
        .into_any_element()
}

/// A row that plays or resumes an item.
struct Go {
    cover: CoverArt,
    title: SharedString,
    note: SharedString,
    part: f32,
    playing: Option<bool>,
    tip: &'static str,
    /// The item needs the network, which is offline.
    is_away: bool,
    act: Rc<dyn Fn(&mut App)>,
}

impl Go {
    fn draw(self, at: usize, frame: &Frame, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let is_wide = frame.size == Size::Wide;
        let side = go_cover(frame);
        let act = self.act.clone();
        let button = (!self.is_away).then(|| {
            let press = self.act.clone();
            ring(
                at,
                self.part,
                30.,
                self.playing,
                self.tip,
                move |cx| press(cx),
                cx,
            )
        });
        let words = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .line_height(relative(1.4))
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .when(self.playing.is_some(), |it| it.text_color(theme.accent))
                    .child(self.title),
            )
            .child(
                div()
                    .truncate()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .child(self.note),
            );
        div()
            .id(("go-row", at))
            .map(|row| {
                if is_wide {
                    // The rows share the available height.
                    row.flex_1().max_h(px(62.))
                } else {
                    row.h(px(56.))
                }
            })
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .map(|row| {
                if self.is_away {
                    row.opacity(0.45)
                } else {
                    row.ground(Ground::new(theme.radius_md).hover(theme.hover))
                        .cursor_pointer()
                        .on_click(move |_, _, cx| act(cx))
                }
            })
            .child(Cover::new(self.cover, side))
            .child(words)
            .children(button)
            .into_any_element()
    }
}

fn go_cover(frame: &Frame) -> gpui::Pixels {
    px(if frame.size == Size::Wide { 34. } else { 40. })
}

/// How many rows fit into the tile.
fn go_count(frame: &Frame) -> usize {
    match frame.size {
        Size::Large => ((frame.h - 58.) / 52.).floor() as usize,
        _ => (((frame.h - 50.) / 44.).floor() as usize).max(2),
    }
}

fn go_list(rows: Vec<AnyElement>, frame: &Frame) -> Div {
    let list = div()
        .flex_1()
        .min_h_0()
        .mx(px(-8.))
        .mb(px(-6.))
        .flex()
        .flex_col();
    if frame.size == Size::Wide {
        list.justify_around().children(rows)
    } else {
        list.mt(px(-2.)).children(rows)
    }
}

/// Spoken content comes first in the morning and late at night.
fn resumed(period: Period, frame: &Frame, cx: &App) -> Option<Vec<Left>> {
    let mut all = going::all(frame.data.read(cx), cx)?;
    if period.is_quiet() {
        all.sort_by_key(|left| !left.is_talk());
    }
    Some(all)
}

pub(super) fn resume(period: Period, frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Recent);
    let Some(all) = resumed(period, frame, cx) else {
        return pending(Shape::Rows, frame);
    };
    let Some(first) = all.first() else {
        let head = Head::new(text::resume(), to);
        let text = text::resume_none();
        return drawn(quiet(head, IconName::History, text, None, frame, cx), None);
    };
    let playing = all.iter().find_map(|left| left.playing(cx));
    if frame.size == Size::Small {
        let left = first.clone();
        let button = ring(
            0,
            first.part,
            32.,
            first.playing(cx),
            text::go_on(),
            move |cx| left.toggle(cx),
            cx,
        );
        let small = Small {
            artwork: first.artwork(),
            open: to,
            name: first.title().into(),
            to: None,
            about: format!("{} · {}", text::go_on(), first.short()).into(),
            lit: false,
            buttons: vec![button],
        };
        return drawn(small.draw(frame, window, cx), playing);
    }
    let shown: Vec<Left> = all.into_iter().take(go_count(frame)).collect();
    let rows = shown.into_iter().enumerate().map(|(at, left)| {
        let is_away = frame.offline && !left.is_here(cx);
        let (artwork, seed) = left.artwork();
        let go = Go {
            cover: artwork::cover(&artwork, seed, go_cover(frame), window, cx),
            title: left.title(),
            note: if is_away {
                text::not_downloaded().into()
            } else {
                left.note(cx).into()
            },
            part: left.part,
            playing: left.playing(cx),
            tip: text::go_on(),
            is_away,
            act: Rc::new(move |cx| left.toggle(cx)),
        };
        go.draw(at, frame, cx)
    });
    let rows: Vec<_> = rows.collect();
    let head = Head::new(text::resume(), to).playing(playing);
    let body = inside()
        .child(head.draw(frame, cx))
        .child(go_list(rows, frame));
    drawn(body, playing)
}

pub(super) fn podcasts(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Podcasts);
    if !account::is_signed_in(cx) {
        return suggested_podcasts(frame, window, cx);
    }
    let updates = frame.data.update(cx, |data, cx| data.updates(cx));
    let news: Vec<Arc<Episode>> = match Stand::of(&updates, cx) {
        Stand::There(page, _) => page.items.into_iter().map(Arc::new).collect(),
        Stand::Coming => return pending(Shape::Rows, frame),
        Stand::Failed(retry) => {
            return failed(Head::new(text::podcast_updates(), to), retry, frame, cx);
        }
    };
    if news.is_empty() {
        return suggested_podcasts(frame, window, cx);
    }
    let group = episodes::Group::new(news, episodes::mixed(text::podcast_updates()));
    let first = text::new_episode(&group.episodes[0].podcast.title);
    some_episodes(text::podcast_updates(), first, &group, frame, window, cx)
}

fn suggested_podcasts(frame: &Frame, window: &mut Window, cx: &mut App) -> Drawn {
    let to = Some(Route::Podcasts);
    let kind = HomeKind::EpisodePicks;
    let asked = frame.data.update(cx, |data, cx| data.section(kind, cx));
    match Stand::of(&asked, cx) {
        Stand::Coming => return pending(Shape::Rows, frame),
        Stand::Failed(retry) => return failed(Head::new(text::podcasts(), to), retry, frame, cx),
        Stand::There(..) => {}
    }
    let picks = frame.data.read(cx).picks(cx);
    if picks.is_empty() {
        let head = Head::new(text::podcasts(), to);
        let text = text::podcasts_none();
        return drawn(quiet(head, IconName::Podcast, text, None, frame, cx), None);
    }
    let picks = picks.iter().cloned().map(Arc::new);
    let group = episodes::Group::new(picks, episodes::mixed(text::podcast_picks()));
    let first = group.episodes[0].podcast.title.to_string();
    some_episodes(text::podcasts(), first, &group, frame, window, cx)
}

/// `about` is the text below the first episode's name in a small tile.
fn some_episodes(
    title: &'static str,
    about: String,
    group: &episodes::Group,
    frame: &Frame,
    window: &mut Window,
    cx: &mut App,
) -> Drawn {
    let playing = (group.episodes.iter()).find_map(|it| episodes::playing(it.id, cx));
    if frame.size == Size::Small {
        let first = &group.episodes[0];
        let pressed = group.clone();
        let button = ring(
            0,
            0.,
            32.,
            episodes::playing(first.id, cx),
            common::play(),
            move |cx| pressed.play(0, cx),
            cx,
        );
        let small = Small {
            artwork: (episodes::picture(first).clone(), first.podcast.id.0),
            open: Some(Route::Episode(first.id)),
            name: first.title.clone().into(),
            to: Some(Route::Episode(first.id)),
            about: about.into(),
            lit: false,
            buttons: vec![button],
        };
        return drawn(small.draw(frame, window, cx), playing);
    }
    let count = go_count(frame).min(group.episodes.len());
    let rows: Vec<_> = (0..count)
        .map(|at| {
            let episode = &group.episodes[at];
            let pressed = group.clone();
            let go = Go {
                cover: episodes::art(episodes::picture(episode), go_cover(frame), window, cx),
                title: episode.title.clone().into(),
                note: episodes::of_podcast(episode).into(),
                part: 0.,
                playing: episodes::playing(episode.id, cx),
                tip: common::play(),
                is_away: false,
                act: Rc::new(move |cx| pressed.play(at, cx)),
            };
            go.draw(at, frame, cx)
        })
        .collect();
    let head = Head::new(title, Some(Route::Podcasts)).playing(playing);
    let body = inside()
        .child(head.draw(frame, cx))
        .child(go_list(rows, frame));
    drawn(body, playing)
}
