//! Asks what is to stand in a tile.

use std::time::Instant;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, Render, SharedString, WeakEntity,
    Window, div, prelude::*, px, relative,
};
use lapis_model::{Artwork, PlaylistKind};
use lapis_store::HomeTile;
use lapis_ui::format::thousands;
use lapis_ui::{ActiveTheme, Badge, Cover, Dialog, Icon, IconName, motion};

use super::Today;
use super::tiles::KINDS;
use crate::data::artwork;
use crate::pages::home::data::HomeData;
use crate::services::services;
use crate::text::{common, home_today as text};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Kinds,
    Playlists,
    Charts,
}

pub struct Choose {
    today: WeakEntity<Today>,
    data: Entity<HomeData>,
    slot: usize,
    step: Step,
    turned: Option<Instant>,
    is_open: bool,
}

struct Row {
    picture: AnyElement,
    title: SharedString,
    hint: SharedString,
    /// What it puts there, or where one chooses further.
    leads: Result<HomeTile, Step>,
}

impl Choose {
    pub fn new(
        today: WeakEntity<Today>,
        data: Entity<HomeData>,
        slot: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        data.update(cx, |data, cx| data.charts(cx));
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        Self {
            today,
            data,
            slot,
            step: Step::Kinds,
            turned: None,
            is_open: true,
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.is_open = false;
        cx.notify();
    }

    fn step_to(&mut self, step: Step, cx: &mut Context<Self>) {
        (self.step, self.turned) = (step, Some(Instant::now()));
        cx.notify();
    }

    fn rows(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Row> {
        let mut cover = |artwork: &Artwork, seed: u64, cx: &mut Context<Self>| {
            let cover = artwork::cover(artwork, seed, px(40.), window, cx);
            Cover::new(cover, px(40.)).into_any_element()
        };
        match self.step {
            Step::Kinds => {
                let theme = cx.theme();
                let rows = KINDS.iter().map(|&(tile, icon, title, hint)| Row {
                    picture: div()
                        .flex_none()
                        .size(px(40.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(theme.radius_sm)
                        .bg(theme.ink(0.08))
                        .child(Icon::new(icon).size(px(17.)).color(theme.text_secondary))
                        .into_any_element(),
                    title: title().into(),
                    hint: hint().into(),
                    leads: match tile {
                        HomeTile::TopChart => Err(Step::Charts),
                        HomeTile::Playlist(_) => Err(Step::Playlists),
                        tile => Ok(tile),
                    },
                });
                rows.collect()
            }
            Step::Playlists => {
                let library = services(cx).library.clone();
                let all = library.read(cx).playlists().value().cloned();
                let mut all = all.unwrap_or_default();
                // One's own come first.
                all.sort_by_key(|playlist| playlist.kind == PlaylistKind::Subscribed);
                let rows = all.into_iter().map(|playlist| Row {
                    picture: cover(&playlist.artwork, playlist.id.0, cx),
                    title: playlist.title.clone().into(),
                    hint: match playlist.song_count {
                        Some(count) => common::songs(thousands(count as usize)).into(),
                        None => "".into(),
                    },
                    leads: Ok(HomeTile::Playlist(playlist.id)),
                });
                rows.collect()
            }
            Step::Charts => {
                let charts = self.data.read(cx).all_charts(cx).cloned();
                let charts: Vec<_> = charts.collect();
                let rows = charts.into_iter().enumerate().map(|(at, chart)| Row {
                    picture: cover(&chart.artwork, chart.id.0, cx),
                    title: chart.title.clone().into(),
                    hint: chart.schedule.clone().into(),
                    leads: Ok(match at {
                        0 => HomeTile::TopChart,
                        _ => HomeTile::Chart(chart.id),
                    }),
                });
                rows.collect()
            }
        }
    }
}

impl Render for Choose {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows(window, cx);
        let tiles = services(cx).arrangement.read(cx).layout().tiles;
        let now = tiles[self.slot];
        let come = self.turned.map_or(1., |at| {
            motion::since(
                at,
                std::time::Duration::from_millis(240),
                motion::EMPHASIZED_OUT,
                window,
                cx,
            )
        });
        let theme = cx.theme();
        let (hover, accent, tertiary) = (theme.hover, theme.accent, theme.text_tertiary);
        let (radius, small) = (theme.radius_md, theme.text_small);
        let slot = self.slot;
        let rows = rows.into_iter().enumerate().map(|(at, row)| {
            let is_same_kind = match (row.leads, now) {
                (Ok(tile), now) => tile == now,
                (Err(Step::Playlists), HomeTile::Playlist(_)) => true,
                (Err(Step::Charts), HomeTile::Chart(_) | HomeTile::TopChart) => true,
                _ => false,
            };
            let leads = row.leads;
            let is_there = matches!(leads, Ok(tile) if tiles.contains(&tile) && tile != now);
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
                        .child(row.title),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(small)
                        .text_color(tertiary)
                        .child(row.hint),
                );
            div()
                .id(("choice", at))
                .w(relative(0.5))
                .h(px(54.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(12.))
                .rounded(radius)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| match leads {
                    Ok(tile) => {
                        this.close(cx);
                        let _ = this.today.update(cx, |today, cx| today.put(slot, tile, cx));
                    }
                    Err(step) => this.step_to(step, cx),
                }))
                .child(row.picture)
                .child(words)
                .when(is_same_kind, |row| {
                    row.child(Icon::new(IconName::Check).size(px(15.)).color(accent))
                })
                .when(is_there, |row| row.child(Badge::new(text::trade())))
                .when(leads.is_err(), |row| {
                    let sign = Icon::new(IconName::ChevronRight).size(px(15.));
                    row.child(sign.color(tertiary))
                })
        });
        let rows: Vec<_> = rows.collect();
        let back = (self.step != Step::Kinds).then(|| {
            let title = if self.step == Step::Charts {
                text::choose_chart()
            } else {
                text::choose_playlist()
            };
            div()
                .id("back")
                .h(px(36.))
                .mx(px(-8.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(radius)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(|this, _, _, cx| this.step_to(Step::Kinds, cx)))
                .child(
                    Icon::new(IconName::ChevronLeft)
                        .size(px(16.))
                        .color(tertiary),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(title))
        });
        let body = div()
            .relative()
            .top(px(6. * (1. - come)))
            .opacity(come)
            .children(back)
            .child(div().mx(px(-8.)).flex().flex_wrap().children(rows));
        let this = cx.entity();
        Dialog::new("choose-tile", self.is_open)
            .title(text::choose())
            .width(px(560.))
            .child(body)
            .on_close(move |_: &mut Window, cx: &mut App| {
                this.update(cx, |this, cx| this.close(cx));
            })
    }
}
