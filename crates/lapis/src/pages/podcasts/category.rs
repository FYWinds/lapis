//! The podcasts in one category or one of its subcategories.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext as _, Context, ElementId, Entity, IntoElement, Render, SharedString, Window,
    div, prelude::*, px,
};
use lapis_model::{PodcastCategory, PodcastCategoryId, PodcastId, PodcastSummary};
use lapis_store::{CacheKey, Collected, CollectedState};
use lapis_ui::{
    Button, ButtonVariant, Card, CardGrid, CardShape, Chip, ComponentMeta, ComponentUse, CoverArt,
    IconName, ListHeader, Message, PageFrame, PageScroll, Select, SelectOption, component_meta,
    metrics, motion,
};

use super::super::common::{come, trouble};
use super::super::pieces::{Pieces, end_row};
use super::parts;
use crate::data::asked::Asked;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::account;
use crate::shell::navigator::{self, Headline, Page};
use crate::shell::route::{CategoryNumber, Route};
use crate::text::{common, podcasts};

static META: ComponentMeta = component_meta!("PodcastCategoryPage");

const PENDING: usize = 14;
/// Height of the title and the subcategory filter.
const HEADER: f32 = 100.;
/// Entrance animation of new cards: the duration for each card, the delay
/// between cards, and the number of cards that are staggered.
const COME: Duration = Duration::from_millis(360);
const APART: Duration = Duration::from_millis(30);
const COMING: usize = 10;
const BELOW: f32 = 10.;

pub struct CategoryPage {
    number: CategoryNumber,
    categories: Entity<Asked<Vec<PodcastCategory>>>,
    /// `None` for the whole category.
    part: Option<PodcastCategoryId>,
    podcasts: Entity<Pieces<PodcastSummary>>,
    count: usize,
    /// Revision of `podcasts` that was last checked for new episodes.
    looked_at: usize,
    /// Number of new episodes for each subscribed podcast.
    news: HashMap<PodcastId, u32>,
    /// Index of the first card in the last batch, and when it was added.
    added: Option<(usize, Instant)>,
    turned: Option<Instant>,
    scroll: PageScroll,
}

impl CategoryPage {
    pub fn new(number: CategoryNumber, cx: &mut Context<Self>) -> Self {
        let categories = cx.new(parts::categories);
        cx.observe(&categories, |_, _, cx| cx.notify()).detach();
        let playback = services(cx).playback.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        let collection = services(cx).collection.clone();
        cx.observe(&collection, |this, _, cx| this.look_for_news(cx))
            .detach();
        if account::is_signed_in(cx) {
            collection.update(cx, |collection, cx| collection.want::<PodcastSummary>(cx));
        }
        Self {
            number,
            categories,
            part: None,
            podcasts: Self::ask(number, None, cx),
            count: 0,
            looked_at: 0,
            news: HashMap::new(),
            added: None,
            turned: None,
            scroll: PageScroll::new(),
        }
    }

    fn ask(
        number: CategoryNumber,
        part: Option<PodcastCategoryId>,
        cx: &mut Context<Self>,
    ) -> Entity<Pieces<PodcastSummary>> {
        let podcasts = cx.new(|cx| {
            let kept_as = part.clone();
            let pieces = Pieces::new(
                |podcast: &PodcastSummary| podcast.id.0,
                move |from, cx: &App| {
                    services(cx).ask(|it| it.podcasts_in(number.id(), part.clone(), from))
                },
            );
            let key = move || CacheKey::podcasts_in(&number.id(), kept_as.as_ref());
            let mut pieces = pieces.kept(key, cx);
            pieces.more(cx);
            pieces
        });
        cx.observe(&podcasts, |this, podcasts, cx| {
            let podcasts = podcasts.read(cx);
            let (count, revision) = (podcasts.items.len(), podcasts.revision());
            if count > this.count {
                this.added = Some((this.count, Instant::now()));
            }
            this.count = count;
            if std::mem::replace(&mut this.looked_at, revision) != revision {
                this.look_for_news(cx);
            }
            cx.notify();
        })
        .detach();
        podcasts
    }

    /// Looks up how many episodes were released since the user last saw each of
    /// the subscribed podcasts in the list.
    fn look_for_news(&mut self, cx: &mut Context<Self>) {
        let services = services(cx);
        let shelf = services.collection.read(cx).shelf::<PodcastSummary>();
        let podcasts = self.podcasts.read(cx).items.iter();
        let mine = podcasts.filter(|podcast| shelf.has(podcast.id.0) == Some(true));
        let mine: Vec<_> = mine.map(CollectedState::from).collect();
        if mine.is_empty() {
            return;
        }
        let updates = services.engine.profile().updates(mine);
        cx.spawn(async move |this, cx| {
            let updates = updates.await.unwrap_or_else(|error| {
                log::warn!("failed to check the podcasts for new episodes: {error}");
                Vec::new()
            });
            let _ = this.update(cx, |this, cx| {
                this.news = (updates.into_iter())
                    .filter_map(|update| match update.item {
                        Collected::Podcast(id) => Some((id, update.added)),
                        _ => None,
                    })
                    .collect();
                cx.notify();
            });
        })
        .detach();
    }

    fn choose(&mut self, part: Option<PodcastCategoryId>, cx: &mut Context<Self>) {
        if self.part != part {
            self.podcasts = Self::ask(self.number, part.clone(), cx);
            (self.part, self.count, self.added) = (part, 0, None);
            self.looked_at = 0;
            self.turned = Some(Instant::now());
            cx.notify();
        }
    }

    fn again(&mut self, cx: &mut Context<Self>) {
        if self.categories.read(cx).load().error().is_some() {
            self.categories.update(cx, |all, cx| all.again(cx));
        }
        self.podcasts.update(cx, |podcasts, cx| podcasts.retry(cx));
    }

    // Rendering.

    fn filters(
        &self,
        all: &[PodcastCategory],
        this: Option<&PodcastCategory>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let parts = this.map_or(&[][..], |this| &this.parts);
        let chips = parts.iter().enumerate().map(|(at, part)| {
            // The first part stands for the whole category.
            let id = (at > 0).then(|| part.id.clone());
            let chosen = self.part == id;
            Chip::new(ElementId::from(("part", at)), part.name.clone())
                .chosen(chosen)
                .on_click(cx.listener(move |this, _, _, cx| this.choose(id.clone(), cx)))
        });
        let chips: Vec<_> = chips.collect();
        let numbers: Vec<_> = all
            .iter()
            .filter_map(|category| Some((CategoryNumber::of(&category.id)?, category)))
            .collect();
        let selected = numbers
            .iter()
            .position(|(number, _)| *number == self.number);
        let from = self.number;
        let options: Vec<_> = (numbers.iter())
            .map(|(_, category)| SelectOption::new(category.name.clone()))
            .collect();
        let routes: Vec<_> = numbers.into_iter().map(|(number, _)| number).collect();
        let select = selected.map(|selected| {
            Select::new("category", selected)
                .quiet()
                .options(options)
                .on_change(move |index, _, cx| {
                    let to = Route::PodcastCategory(routes[index]);
                    navigator::replace(Route::PodcastCategory(from), to, cx);
                })
        });
        div()
            .px(px(metrics::GUTTER))
            .pb(px(14.))
            .flex()
            .items_start()
            .gap(px(12.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .children(chips),
            )
            .children(select.map(|select| div().flex_none().child(select)))
    }

    fn grid(&self, cx: &mut Context<Self>) -> gpui::Div {
        let podcasts = self.podcasts.read(cx);
        let count = podcasts.items.len();
        if count == 0 && podcasts.is_pending() {
            let loading = |at, width, _: &mut Window, _: &mut App| {
                Card::loading(CardShape::Square, width, at).into_any_element()
            };
            return div().child(CardGrid::new(CardShape::Square, PENDING, loading));
        }
        if count == 0 {
            let this = cx.entity().downgrade();
            let nothing = Message::new(IconName::Podcast, podcasts::category_empty());
            let nothing = nothing.text(podcasts::category_empty_hint());
            let message = match podcasts.error() {
                Some(error) => trouble(error, nothing, move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.again(cx));
                }),
                None => nothing,
            };
            return div().child(message.below(px(HEADER)));
        }
        let is_idle = !podcasts.is_whole() && !podcasts.is_asking() && podcasts.error().is_none();
        let (pieces, names, added) = (self.podcasts.clone(), self.podcasts.clone(), self.added);
        let news = self.news.clone();
        let titles: Vec<SharedString> = (names.read(cx).items.iter())
            .map(|podcast| podcast.title.clone().into())
            .collect();
        let grid = CardGrid::new(CardShape::Square, count, move |at, width, window, cx| {
            let Some(podcast) = pieces.read(cx).items.get(at).cloned() else {
                return div().into_any_element();
            };
            let fresh = news.get(&podcast.id).copied().unwrap_or(0);
            let card = parts::card(&podcast, fresh, width, window, cx);
            let come = match added {
                Some((from, since)) if at >= from => {
                    let since = since + APART * (at - from).min(COMING - 1) as u32;
                    motion::since(since, COME, motion::EMPHASIZED_OUT, window, cx)
                }
                _ => 1.,
            };
            if come >= 1. {
                return card.into_any_element();
            }
            div()
                .relative()
                .top(px(BELOW * (1. - come)))
                .opacity(come)
                .child(card)
                .into_any_element()
        })
        .titles(move |at| titles[at].clone());
        let more = is_idle.then(|| {
            let pieces = self.podcasts.clone();
            div().py(px(12.)).flex().justify_center().child(
                Button::new("more", common::load_more())
                    .variant(ButtonVariant::Ghost)
                    .on_click(move |_, _, cx| pieces.update(cx, |pieces, cx| pieces.more(cx))),
            )
        });
        let end = (!is_idle).then(|| end_row(&self.podcasts, cx)).flatten();
        div().child(grid).children(more).children(end)
    }
}

impl Page for CategoryPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, _: &mut Window, cx: &mut App) -> Option<Headline> {
        let this = this.read(cx);
        let id = this.number.id();
        let all = this.categories.read(cx).value()?;
        let category = all.iter().find(|category| category.id == id)?;
        Some(Headline {
            title: category.name.clone().into(),
            cover: CoverArt::Sign(IconName::Podcast),
            playing: false,
            play: None,
        })
    }
}

impl Render for CategoryPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self
            .categories
            .read(cx)
            .value()
            .cloned()
            .unwrap_or_default();
        let id = self.number.id();
        let this = all.iter().find(|category| category.id == id);
        let title = this.map_or_else(|| podcasts::category().into(), |this| this.name.clone());
        let grid = self.grid(cx);
        let page = PageFrame::new("podcast-category", &self.scroll)
            .child(ListHeader::new("header", &self.scroll, title))
            .child(self.filters(&all, this, cx))
            .child(come(grid, self.turned, window, cx));
        ComponentUse::new(&META).tag(page)
    }
}
