//! Recent episodes of the subscribed podcasts, grouped by day.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, Render, SharedString, Window,
    div, prelude::*, px,
};
use lapis_model::{Episode, PodcastId, PodcastSummary};
use lapis_store::CacheKey;
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, Chip, ComponentMeta, ComponentUse, CoverArt,
    EpisodeRow, Headings, IconName, ListHeader, Message, PageFrame, PageScroll, Rows, Toast,
    component_meta, metrics, page_width, toast,
};

use super::super::common::{come, signed_out, trouble};
use super::super::pieces::{Pieces, at_end, end_row};
use super::parts;
use crate::data::listened::Heard;
use crate::playing::playback::Turned;
use crate::services::services;
use crate::shell::navigator::{Headline, Page};
use crate::shell::route::Route;
use crate::shell::{account, navigator};
use crate::text::{common, podcasts, podcasts_updates as text};
use crate::things::episodes::{self, Group};

static META: ComponentMeta = component_meta!("PodcastUpdatesPage");

const ROW: f32 = 64.;
/// Width of the day column to the left of the episodes, and height of the day
/// heading above them on narrow pages.
const DAY: f32 = 96.;
const DAY_ABOVE: f32 = 36.;
const BETWEEN: f32 = 12.;
const NARROW: f32 = 560.;
/// How many days back an episode counts as recent.
const MONTH: i32 = 31;
/// Number of podcast chips shown until the user asks for all of them.
const CHIPS: usize = 16;
const PENDING: usize = 8;
/// Height of the title, the button and the filters.
const HEADER: f32 = 150.;
/// Distance from the end at which the next page is requested.
const AHEAD: f32 = 800.;

pub struct UpdatesPage {
    pieces: Entity<Pieces<Episode>>,
    /// Shows only the episodes of this podcast.
    only: Option<PodcastId>,
    /// Shows only unfinished episodes.
    unheard: bool,
    shows_all: bool,
    shown: Group,
    /// The first row of each day, with the label of the day.
    days: Rc<[(usize, SharedString)]>,
    /// When the filter was last changed.
    turned: Option<Instant>,
    scroll: PageScroll,
}

impl UpdatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let pieces = cx.new(|cx| {
            Pieces::new(
                |episode: &Episode| episode.id.0,
                |from, cx| services(cx).ask(|it| it.podcast_updates(from)),
            )
            .kept(CacheKey::podcast_updates, cx)
        });
        cx.observe(&pieces, |this, _, cx| this.sort_out(cx))
            .detach();
        let services = services(cx);
        let (playback, listened) = (services.playback.clone(), services.listened.clone());
        let collection = services.collection.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.subscribe(&listened, |this, _, heard, cx| this.heard(heard, cx))
            .detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        if account::is_signed_in(cx) {
            // The user may have subscribed to podcasts elsewhere.
            collection.update(cx, |collection, cx| collection.reload::<PodcastSummary>(cx));
            pieces.update(cx, |pieces, cx| pieces.more(cx));
        }
        Self {
            pieces,
            only: None,
            unheard: false,
            shows_all: false,
            shown: Group::new([], episodes::mixed(podcasts::updates())),
            days: Rc::new([]),
            turned: None,
            scroll: PageScroll::new(),
        }
    }

    /// All episodes loaded so far, without the filter applied.
    fn all<'a>(&'a self, cx: &'a App) -> &'a [Episode] {
        &self.pieces.read(cx).items
    }

    fn sort_out(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let passes = |episode: &&Episode| {
            self.only.is_none_or(|only| episode.podcast.id == only)
                && !(self.unheard && listened.is_finished(episode.id, cx))
        };
        let shown = self.all(cx).iter().filter(passes).cloned().map(Arc::new);
        let shown = Group::new(shown, episodes::mixed(podcasts::updates()));
        let calendar = Calendar::now();
        let mut days: Vec<(usize, SharedString)> = Vec::new();
        for (row, episode) in shown.episodes.iter().enumerate() {
            let day = episodes::day(episode, &calendar).unwrap_or_else(|| text::earlier().into());
            if days.last().is_none_or(|(_, last)| *last != day) {
                days.push((row, day.into()));
            }
        }
        (self.shown, self.days) = (shown, days.into());
        // The playback progress is only loaded on request.
        let ids: Vec<_> = self.all(cx).iter().map(|episode| episode.id).collect();
        let listened = services(cx).listened.clone();
        listened.update(cx, |listened, cx| listened.want(ids, cx));
        cx.notify();
    }

    fn heard(&mut self, heard: &Heard, cx: &mut Context<Self>) {
        match heard {
            Heard::Changed if self.unheard => self.sort_out(cx),
            Heard::Changed => cx.notify(),
            Heard::Further { episode, .. } if self.shown.has(*episode) => cx.notify(),
            Heard::Further { .. } => {}
        }
    }

    fn choose(&mut self, only: Option<PodcastId>, unheard: bool, cx: &mut Context<Self>) {
        if (self.only, self.unheard) != (only, unheard) {
            (self.only, self.unheard) = (only, unheard);
            self.turned = Some(Instant::now());
            self.sort_out(cx);
        }
    }

    /// Whether the last loaded episode is older than `MONTH`.
    fn goes_far(&self, cx: &App) -> bool {
        let mut all = self.all(cx).iter().rev();
        let last = all.find_map(|episode| episode.published_at);
        last.is_some_and(|last| Calendar::now().days_since(last) > MONTH)
    }

    fn play_unheard(&self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let left = self.shown.episodes.iter().filter(|episode| {
            !listened.is_finished(episode.id, cx) && episodes::blocked(episode, cx).is_none()
        });
        let left = Group::new(left.cloned(), self.shown.source.clone());
        if left.episodes.is_empty() {
            let nothing = Toast::new(text::none_unheard());
            return toast(cx, nothing.icon(IconName::Check));
        }
        left.play(0, cx);
    }

    // Rendering.

    fn header(
        &self,
        podcasts: &[PodcastSummary],
        is_whole: bool,
        cx: &mut Context<Self>,
    ) -> ListHeader {
        let mut header = ListHeader::new("header", &self.scroll, podcasts::updates());
        if is_whole {
            header = header.fact(text::podcasts(podcasts.len()));
        }
        if !self.all(cx).is_empty() && !self.goes_far(cx) {
            header = header.fact(text::last_month());
        }
        header.action(
            Button::new("play-unheard", text::play_unheard())
                .icon(IconName::PlayFilled)
                .variant(ButtonVariant::Primary)
                .disabled(self.shown.episodes.is_empty())
                .on_click(cx.listener(|this, _, _, cx| this.play_unheard(cx))),
        )
    }

    fn filters(
        &self,
        podcasts: &[PodcastSummary],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        // Podcasts with new episodes come first.
        let new: HashSet<_> = self.all(cx).iter().map(|it| it.podcast.id).collect();
        let (first, last): (Vec<_>, Vec<_>) = podcasts.iter().partition(|it| new.contains(&it.id));
        let ordered = first.into_iter().chain(last);
        let most = if self.shows_all { usize::MAX } else { CHIPS };
        let mut chips = vec![
            Chip::new("all", common::all())
                .chosen(self.only.is_none())
                .on_click(cx.listener(|this, _, _, cx| this.choose(None, this.unheard, cx))),
        ];
        for (at, podcast) in ordered.enumerate() {
            let id = podcast.id;
            let is_chosen = self.only == Some(id);
            if at >= most && !is_chosen {
                continue;
            }
            let cover = episodes::art(&podcast.artwork, px(20.), window, cx);
            chips.push(
                Chip::new(("podcast", id.0), podcast.title.clone())
                    .cover(cover)
                    .chosen(is_chosen)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.choose(Some(id), this.unheard, cx);
                    })),
            );
        }
        let hidden = podcasts.len().saturating_sub(most);
        if hidden > 0 {
            chips.push(
                Chip::new("others", text::others(hidden)).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.shows_all = true;
                        cx.notify();
                    },
                )),
            );
        }
        let page = cx.entity();
        let unheard = Checkbox::new("unheard", self.unheard)
            .label(text::only_unfinished())
            .on_change(move |unheard, _, cx| {
                page.update(cx, |page, cx| page.choose(page.only, unheard, cx));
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
            .child(
                div()
                    .flex_none()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .child(unheard),
            )
    }

    fn rows(&self, window: &Window, cx: &App) -> Rows {
        let is_narrow = page_width(window, cx) <= px(NARROW);
        let (group, days) = (self.shown.clone(), self.days.clone());
        let draw = move |range: std::ops::Range<usize>, _: _, window: &mut Window, cx: &mut App| {
            range
                .map(|at| {
                    let begins = days.binary_search_by_key(&at, |(row, _)| *row).ok();
                    let day = begins.map(|day| days[day].1.clone());
                    row(
                        &group,
                        at,
                        day.filter(|_| !is_narrow),
                        is_narrow,
                        window,
                        cx,
                    )
                })
                .collect()
        };
        let rows = Rows::new(
            "updates",
            self.shown.episodes.len(),
            px(ROW),
            &self.scroll,
            draw,
        );
        let begins = self.days.iter().map(|(row, _)| *row);
        if is_narrow {
            let days = self.days.clone();
            let before: Vec<_> = begins.collect();
            return rows.headings(Headings::new(before, px(DAY_ABOVE)), move |day, _, cx| {
                self::day(days[day].1.clone(), cx)
                    .h(px(DAY_ABOVE))
                    .pl(px(metrics::GUTTER))
                    .flex()
                    .items_center()
                    .into_any_element()
            });
        }
        let before: Vec<_> = begins.skip(1).collect();
        rows.headings(Headings::new(before, px(BETWEEN)), |_, _, _| {
            div().into_any_element()
        })
    }

    /// The message shown instead of the rows when there are none.
    fn nothing(&self, cx: &mut Context<Self>) -> Option<Message> {
        if !self.shown.episodes.is_empty() {
            return None;
        }
        let pieces = self.pieces.read(cx);
        if let Some(error) = pieces.error().filter(|_| self.all(cx).is_empty()) {
            let gone = Message::new(IconName::Podcast, text::none());
            let pieces = self.pieces.clone();
            let trouble = trouble(error, gone, move |_, cx| {
                pieces.update(cx, |pieces, cx| pieces.retry(cx));
            });
            return Some(trouble.below(px(HEADER)));
        }
        if !pieces.is_whole() && !self.goes_far(cx) {
            // Later pages may still contain matching episodes.
            return None;
        }
        Some(if self.unheard {
            Message::new(IconName::Check, text::all_heard()).text(if self.only.is_some() {
                text::all_heard_hint_one()
            } else {
                text::all_heard_hint()
            })
        } else {
            Message::new(IconName::Podcast, text::none_lately()).text(podcasts::new_come_here())
        })
    }

    /// The area below the rows, which loads more of them.
    fn end(&self, cx: &mut Context<Self>) -> gpui::Div {
        let is_filtered = self.unheard || self.only.is_some();
        let pieces = self.pieces.read(cx);
        // Matches may be rare, so the user has to request episodes older than
        // a month.
        if is_filtered && self.goes_far(cx) && !pieces.is_whole() && pieces.error().is_none() {
            if pieces.is_asking() {
                return div().children(end_row(&self.pieces, cx));
            }
            let pieces = self.pieces.clone();
            let more = Button::new("earlier", text::find_earlier())
                .variant(ButtonVariant::Ghost)
                .on_click(move |_, _, cx| pieces.update(cx, |pieces, cx| pieces.more(cx)));
            return div().py(px(10.)).flex().justify_center().child(more);
        }
        div()
            .children(at_end(&self.pieces, px(AHEAD), cx))
            .children(
                (!pieces.is_pending())
                    .then(|| end_row(&self.pieces, cx))
                    .flatten(),
            )
    }
}

fn day(name: SharedString, cx: &App) -> gpui::Div {
    div()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().text_secondary)
        .child(name)
}

fn row(
    group: &Group,
    at: usize,
    day: Option<SharedString>,
    is_narrow: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let episode = &group.episodes[at];
    let mut about = Vec::new();
    if let Some(number) = episode.number {
        about.push(common::episode_number(number));
    }
    about.extend(episodes::time(episode));
    about.extend(parts::first_line(episode).map(str::to_owned));
    let line = episodes::line(episode, about);
    let cover = episodes::art(
        episodes::picture(episode),
        EpisodeRow::cover_size(),
        window,
        cx,
    );
    let row = group.bare_row(at, window, cx).cover(cover).line(line);
    let left = (!is_narrow).then(|| {
        div()
            .flex_none()
            .w(px(DAY))
            .children(day.map(|name| self::day(name, cx)))
    });
    div()
        .w_full()
        .h(px(ROW))
        .pl(px(if is_narrow {
            metrics::GUTTER - 8.
        } else {
            metrics::GUTTER
        }))
        .pr(px(metrics::GUTTER - 8.))
        .flex()
        .items_center()
        .children(left)
        .child(div().flex_1().min_w_0().child(row))
}

fn pending() -> gpui::Div {
    div()
        .pl(px(metrics::GUTTER + DAY))
        .pr(px(metrics::GUTTER - 8.))
        .children((0..PENDING).map(EpisodeRow::loading))
}

impl Page for UpdatesPage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(_: &Entity<Self>, _: &mut Window, _: &mut App) -> Option<Headline> {
        Some(Headline {
            title: podcasts::updates().into(),
            cover: CoverArt::Sign(IconName::Podcast),
            playing: false,
            play: None,
        })
    }
}

impl Render for UpdatesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = ComponentUse::new(&META);
        let frame = PageFrame::new("podcast-updates", &self.scroll);
        if !account::is_signed_in(cx) {
            let message = signed_out(text::signed_out());
            return usage.tag(frame.child(message));
        }
        let (podcasts, is_whole) = {
            let shelf = services(cx).collection.read(cx).shelf::<PodcastSummary>();
            let items = shelf.items().value().cloned();
            (items.unwrap_or_default(), shelf.is_whole())
        };
        if is_whole && podcasts.is_empty() {
            let message = Message::new(IconName::Podcast, podcasts::none_subscribed())
                .text(text::subscribe_hint())
                .page()
                .action(
                    Button::new("suggestions", text::to_suggestions())
                        .on_click(|_, _, cx| navigator::go(Route::Podcasts, cx)),
                );
            return usage.tag(frame.child(message));
        }
        let body = match self.nothing(cx) {
            Some(nothing) => div().child(nothing),
            None if self.all(cx).is_empty() => div().child(pending()),
            None => div().child(self.rows(window, cx)).child(self.end(cx)),
        };
        let page = frame
            .child(self.header(&podcasts, is_whole, cx))
            .when(!podcasts.is_empty(), |page| {
                page.child(self.filters(&podcasts, window, cx))
            })
            .child(come(body, self.turned, window, cx));
        usage.tag(page)
    }
}
