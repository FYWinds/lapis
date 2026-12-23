//! The two podcast charts: the top podcasts, and today's most played episodes.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, Render, Window, div, prelude::*, px,
};
use lapis_model::{Episode, Error, PodcastSummary};
use lapis_ui::format::{Calendar, count};
use lapis_ui::{
    ActiveTheme, ComponentMeta, ComponentUse, CoverArt, EpisodeRow, IconName, ListHeader, Message,
    PageFrame, PageScroll, Rows, Tabs, component_meta, metrics, page_width,
};

use super::super::common::{come, section, trouble};
use super::parts;
use crate::data::asked::Asked;
use crate::data::listened::Heard;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator::{Headline, Page};
use crate::text::podcasts;
use crate::things::episodes::{self, Group};

static META: ComponentMeta = component_meta!("PodcastChartPage");

const ROW: f32 = 64.;
const PENDING: usize = 8;
/// Height of the title and the tabs.
const HEADER: f32 = 110.;
/// The subscriber count is hidden at or below this page width.
const NARROW: f32 = 560.;

pub struct ChartPage {
    podcasts: Entity<Asked<Vec<PodcastSummary>>>,
    episodes: Entity<Asked<Vec<Episode>>>,
    best: Rc<[PodcastSummary]>,
    hottest: Group,
    shows_episodes: bool,
    turned: Option<Instant>,
    scroll: PageScroll,
}

impl ChartPage {
    pub fn new(shows_episodes: bool, cx: &mut Context<Self>) -> Self {
        let podcasts = cx.new(parts::top_podcasts);
        cx.observe(&podcasts, |this, podcasts, cx| {
            let all = podcasts.read(cx).value();
            this.best = all.map_or_else(|| Rc::new([]) as _, |all| all.as_slice().into());
            cx.notify();
        })
        .detach();
        let episodes = cx.new(parts::top_episodes);
        cx.observe(&episodes, |this, episodes, cx| {
            let all = episodes.read(cx).value().into_iter().flatten();
            let source = episodes::mixed(podcasts::hottest());
            this.hottest = Group::new(all.cloned().map(Arc::new), source);
            cx.notify();
        })
        .detach();
        let services = services(cx);
        let (playback, listened) = (services.playback.clone(), services.listened.clone());
        let collection = services.collection.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&listened, |this, _, heard, cx| this.heard(heard, cx))
            .detach();
        if crate::shell::account::is_signed_in(cx) {
            collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
        }
        Self {
            podcasts,
            episodes,
            best: Rc::new([]),
            hottest: Group::new([], episodes::mixed(podcasts::hottest())),
            shows_episodes,
            turned: None,
            scroll: PageScroll::new(),
        }
    }

    fn heard(&mut self, heard: &Heard, cx: &mut Context<Self>) {
        let is_shown = match heard {
            Heard::Changed => true,
            Heard::Further { episode, .. } => self.hottest.has(*episode),
        };
        if self.shows_episodes && is_shown {
            cx.notify();
        }
    }

    fn turn_to(&mut self, shows_episodes: bool, cx: &mut Context<Self>) {
        if self.shows_episodes != shows_episodes {
            self.shows_episodes = shows_episodes;
            self.turned = Some(Instant::now());
            cx.notify();
        }
    }

    // Rendering.

    fn podcast_rows(&self, is_narrow: bool) -> Rows {
        let best = self.best.clone();
        self.rows(best.len(), move |at, window, cx| {
            let podcast = &best[at];
            let row = parts::chart_row(podcast, at as u32 + 1, parts::about(podcast), window, cx);
            let shelf = services(cx).collection.read(cx).shelf::<PodcastSummary>();
            let told = shelf.has(podcast.id.0).unwrap_or(false);
            let subscribe = parts::subscribe(podcast, told, cx)
                .small()
                .min_width(px(76.));
            let theme = cx.theme();
            let subscribers = (!is_narrow && podcast.subscriber_count > 0).then(|| {
                div()
                    .min_w(px(84.))
                    .text_right()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(podcasts::subscribers(count(podcast.subscriber_count)))
            });
            row.end(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .children(subscribers)
                    .child(parts::subscribe_within(subscribe)),
            )
        })
    }

    fn episode_rows(&self) -> Rows {
        let (group, calendar) = (self.hottest.clone(), Calendar::now());
        self.rows(group.episodes.len(), move |at, window, cx| {
            group.row(at, &calendar, window, cx).rank(at as u32 + 1)
        })
    }

    fn rows(
        &self,
        count: usize,
        row: impl Fn(usize, &mut Window, &mut App) -> EpisodeRow + 'static,
    ) -> Rows {
        let id = if self.shows_episodes {
            "episodes"
        } else {
            "podcasts"
        };
        Rows::new(
            id,
            count,
            px(ROW),
            &self.scroll,
            move |range, _, window, cx| range.map(|at| row(at, window, cx)).collect(),
        )
    }

    fn body(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Div {
        let (count, is_there, error): (_, _, Option<Error>) = if self.shows_episodes {
            let state = self.episodes.read(cx);
            let error = state.load().error().cloned();
            (self.hottest.episodes.len(), state.value().is_some(), error)
        } else {
            let state = self.podcasts.read(cx);
            let error = state.load().error().cloned();
            (self.best.len(), state.value().is_some(), error)
        };
        let list = div().px(px(metrics::GUTTER - 8.)).pb(px(12.));
        if count > 0 {
            return list.child(if self.shows_episodes {
                self.episode_rows()
            } else {
                self.podcast_rows(page_width(window, cx) <= px(NARROW))
            });
        }
        let nothing = Message::new(IconName::Chart, podcasts::chart_empty())
            .text(podcasts::chart_empty_hint());
        match error {
            _ if is_there => div().child(nothing.below(px(HEADER))),
            None => list.children((0..PENDING).map(EpisodeRow::loading)),
            Some(error) => {
                let this = cx.entity().downgrade();
                let trouble = trouble(&error, nothing, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.again(cx));
                });
                div().child(trouble.below(px(HEADER)))
            }
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        if self.shows_episodes {
            self.episodes.update(cx, |episodes, cx| episodes.again(cx));
        } else {
            self.podcasts.update(cx, |podcasts, cx| podcasts.again(cx));
        }
    }
}

impl Page for ChartPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: podcasts::chart_title().into(),
            cover: CoverArt::Sign(IconName::Podcast),
            playing: false,
            play: None,
        })
    }
}

impl Render for ChartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let tabs = Tabs::new("tabs", self.shows_episodes)
            .items([(false, podcasts::best()), (true, podcasts::hottest())])
            .divider(true)
            .on_change(move |episodes, _, cx| {
                this.update(cx, |this, cx| this.turn_to(episodes, cx));
            });
        let body = self.body(window, cx);
        let page = PageFrame::new("podcast-chart", &self.scroll)
            .child(ListHeader::new(
                "header",
                &self.scroll,
                podcasts::chart_title(),
            ))
            .child(section().child(tabs))
            .child(come(body, self.turned, window, cx));
        ComponentUse::new(&META).tag(page)
    }
}
