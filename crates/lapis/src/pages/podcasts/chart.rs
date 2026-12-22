//! The two charts of podcasts: the podcasts themselves, and the episodes heard
//! most today.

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
use crate::asked::Asked;
use crate::episodes::{self, Group};
use crate::navigator::{Headline, Page};
use crate::playback::Turned;
use crate::services::services;

static META: ComponentMeta = component_meta!("PodcastChartPage");

const TITLE: &str = "播客榜单";
const TABS: [&str; 2] = ["高分必听", "今日最热"];
const ROW: f32 = 64.;
const PENDING: usize = 8;
/// The title and the tabs.
const HEADER: f32 = 110.;
/// A narrower page goes without how many subscribed.
const NARROW: f32 = 560.;

pub struct ChartPage {
    podcasts: Entity<Asked<Vec<PodcastSummary>>>,
    episodes: Entity<Asked<Vec<Episode>>>,
    best: Rc<[PodcastSummary]>,
    hottest: Group,
    shows_episodes: bool,
    turned: Option<Instant>,
    version: u64,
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
            this.hottest = Group::new(all.cloned().map(Arc::new), episodes::mixed(TABS[1]));
            cx.notify();
        })
        .detach();
        let services = services(cx);
        let (playback, listened) = (services.playback.clone(), services.listened.clone());
        let collection = services.collection.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.observe(&listened, |this, _, cx| this.heard(cx)).detach();
        if crate::account::is_signed_in(cx) {
            collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
        }
        Self {
            podcasts,
            episodes,
            best: Rc::new([]),
            hottest: Group::new([], episodes::mixed(TABS[1])),
            shows_episodes,
            turned: None,
            version: 0,
            scroll: PageScroll::new(),
        }
    }

    fn heard(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let version = listened.version();
        let mut shown = self.hottest.episodes.iter();
        let is_new = version != self.version;
        if self.shows_episodes && (is_new || shown.any(|it| listened.is_current(it.id))) {
            cx.notify();
        }
        self.version = version;
    }

    fn turn_to(&mut self, shows_episodes: bool, cx: &mut Context<Self>) {
        if self.shows_episodes != shows_episodes {
            self.shows_episodes = shows_episodes;
            self.turned = Some(Instant::now());
            cx.notify();
        }
    }

    // Drawing.

    fn podcast_rows(&self, is_narrow: bool) -> Rows {
        let best = self.best.clone();
        self.rows(best.len(), move |at, window, cx| {
            let podcast = &best[at];
            let about = podcast.description.as_deref().unwrap_or_default();
            let about = about.lines().next().unwrap_or_default().to_owned();
            let row = parts::chart_row(podcast, at as u32 + 1, about, window, cx);
            let shelf = services(cx).collection.read(cx).shelf::<PodcastSummary>();
            let told = shelf.has(podcast.id.0).unwrap_or(false);
            let subscribe = parts::subscribe(podcast, told, cx)
                .small()
                .min_width(px(76.));
            let theme = cx.theme();
            let subscribers = (!is_narrow).then(|| {
                div()
                    .min_w(px(84.))
                    .text_right()
                    .text_size(theme.text_small)
                    .text_color(theme.text_tertiary)
                    .child(format!("{} 订阅", count(podcast.subscriber_count)))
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
        let nothing = Message::new(IconName::Chart, "榜单还没有出来").text("过一会儿再来看看");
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
            title: TITLE.into(),
            cover: CoverArt::Sign(IconName::Podcast),
            playing: false,
            play: None,
        })
    }
}

impl Render for ChartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let tabs = Tabs::new("tabs", usize::from(self.shows_episodes))
            .items(TABS)
            .divider(true)
            .on_change(move |index, _, cx| {
                this.update(cx, |this, cx| this.turn_to(index == 1, cx));
            });
        let body = self.body(window, cx);
        let page = PageFrame::new("podcast-chart", &self.scroll)
            .child(ListHeader::new("header", &self.scroll, TITLE))
            .child(section().child(tabs))
            .child(come(body, self.turned, window, cx));
        ComponentUse::new(&META).tag(page)
    }
}
