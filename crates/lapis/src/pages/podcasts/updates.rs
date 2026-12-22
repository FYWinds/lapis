//! What came out lately of the podcasts the account subscribed to, a day at a
//! time.

use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, IntoElement, Render, SharedString, Window,
    div, prelude::*, px,
};
use lapis_model::{Episode, Page as Piece, PodcastId, PodcastSummary};
use lapis_store::{CacheKey, Cached};
use lapis_ui::format::Calendar;
use lapis_ui::{
    ActiveTheme, Button, ButtonVariant, Checkbox, Chip, ComponentMeta, ComponentUse, CoverArt,
    EpisodeRow, Headings, IconName, ListHeader, Message, PageFrame, PageScroll, Rows, Toast,
    component_meta, metrics, page_width, toast,
};

use super::super::common::{come, trouble};
use super::super::pieces::{Pieces, at_end, end_row};
use super::parts;
use crate::episodes::{self, Group};
use crate::navigator::{Headline, Page};
use crate::playback::Turned;
use crate::route::Route;
use crate::services::services;
use crate::{account, login, navigator};

static META: ComponentMeta = component_meta!("PodcastUpdatesPage");

const NAME: &str = "订阅的更新";
const ROW: f32 = 64.;
/// The day stands left of its episodes, above them in a narrow page.
const DAY: f32 = 96.;
const DAY_ABOVE: f32 = 36.;
const BETWEEN: f32 = 12.;
const NARROW: f32 = 560.;
/// What counts as lately, in days.
const MONTH: i32 = 31;
/// No more podcasts are offered before somebody asks for all.
const CHIPS: usize = 16;
const PENDING: usize = 8;
/// The title, the button and what one can filter by.
const HEADER: f32 = 150.;
/// So close to the end more is asked for.
const AHEAD: f32 = 800.;

pub struct UpdatesPage {
    pieces: Entity<Pieces<Episode>>,
    /// What was there the last time, until the service has answered.
    kept: Vec<Episode>,
    /// Only those of this podcast.
    only: Option<PodcastId>,
    /// Only those that were not heard to their end.
    unheard: bool,
    shows_all: bool,
    shown: Group,
    /// The rows that begin a day, and what it is called.
    days: Rc<[(usize, SharedString)]>,
    /// When it was chosen what is shown.
    turned: Option<Instant>,
    version: u64,
    scroll: PageScroll,
}

impl UpdatesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let pieces = cx.new(|_| {
            Pieces::new(
                |episode: &Episode| episode.id.0,
                |from, cx| services(cx).ask(|it| it.podcast_updates(from)),
            )
        });
        cx.observe(&pieces, |this, _, cx| this.sort_out(cx))
            .detach();
        let services = services(cx);
        let (playback, listened) = (services.playback.clone(), services.listened.clone());
        let collection = services.collection.clone();
        cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify())
            .detach();
        cx.observe(&listened, |this, _, cx| this.heard(cx)).detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        if account::is_signed_in(cx) {
            // Some may have been subscribed to elsewhere.
            collection.update(cx, |collection, cx| collection.reload::<PodcastSummary>(cx));
            pieces.update(cx, |pieces, cx| pieces.more(cx));
            let profile = self::services(cx).engine.profile();
            let kept = profile.cached(CacheKey::<Piece<Episode>>::other("podcast_updates"));
            cx.spawn(async move |this, cx| {
                if let Ok(Some(Cached { value, .. })) = kept.await {
                    let _ = this.update(cx, |this: &mut Self, cx| {
                        this.kept = value.items;
                        this.sort_out(cx);
                    });
                }
            })
            .detach();
        }
        Self {
            pieces,
            kept: Vec::new(),
            only: None,
            unheard: false,
            shows_all: false,
            shown: Group::new([], episodes::mixed(NAME)),
            days: Rc::new([]),
            turned: None,
            version: 0,
            scroll: PageScroll::new(),
        }
    }

    /// All of them, as far as they are there.
    fn all<'a>(&'a self, cx: &'a App) -> &'a [Episode] {
        let pieces = self.pieces.read(cx);
        if pieces.items.is_empty() && !pieces.is_whole() {
            &self.kept
        } else {
            &pieces.items
        }
    }

    fn sort_out(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let passes = |episode: &&Episode| {
            self.only.is_none_or(|only| episode.podcast.id == only)
                && !(self.unheard && listened.is_finished(episode.id, cx))
        };
        let shown = self.all(cx).iter().filter(passes).cloned().map(Arc::new);
        let shown = Group::new(shown, episodes::mixed(NAME));
        let calendar = Calendar::now();
        let mut days: Vec<(usize, SharedString)> = Vec::new();
        for (row, episode) in shown.episodes.iter().enumerate() {
            let day = episodes::day(episode, &calendar).unwrap_or_else(|| "更早".to_owned());
            if days.last().is_none_or(|(_, last)| *last != day) {
                days.push((row, day.into()));
            }
        }
        (self.shown, self.days) = (shown, days.into());
        // How far they were heard is known only once it is asked for.
        let ids: Vec<_> = self.all(cx).iter().map(|episode| episode.id).collect();
        let listened = services(cx).listened.clone();
        listened.update(cx, |listened, cx| listened.want(ids, cx));
        cx.notify();
    }

    fn heard(&mut self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let version = listened.version();
        if version != self.version {
            self.version = version;
            if self.unheard {
                return self.sort_out(cx);
            }
            return cx.notify();
        }
        let mut shown = self.shown.episodes.iter();
        if shown.any(|episode| listened.is_current(episode.id)) {
            cx.notify();
        }
    }

    fn choose(&mut self, only: Option<PodcastId>, unheard: bool, cx: &mut Context<Self>) {
        if (self.only, self.unheard) != (only, unheard) {
            (self.only, self.unheard) = (only, unheard);
            self.turned = Some(Instant::now());
            self.sort_out(cx);
        }
    }

    /// Whether the last of them is older than what counts as lately.
    fn goes_far(&self, cx: &App) -> bool {
        let mut all = self.all(cx).iter().rev();
        let last = all.find(|episode| episode.published_at > 0);
        last.is_some_and(|last| Calendar::now().days_since(last.published_at) > MONTH)
    }

    fn play_unheard(&self, cx: &mut Context<Self>) {
        let listened = services(cx).listened.read(cx);
        let left = self.shown.episodes.iter().filter(|episode| {
            !listened.is_finished(episode.id, cx) && episodes::blocked(episode, cx).is_none()
        });
        let left = Group::new(left.cloned(), self.shown.source.clone());
        if left.episodes.is_empty() {
            let nothing = Toast::new("没有没听过的节目了");
            return toast(cx, nothing.icon(IconName::Check));
        }
        left.play(0, cx);
    }

    // Drawing.

    fn header(
        &self,
        podcasts: &[PodcastSummary],
        is_whole: bool,
        cx: &mut Context<Self>,
    ) -> ListHeader {
        let mut header = ListHeader::new("header", &self.scroll, NAME);
        if is_whole {
            header = header.fact(format!("{} 个播客", podcasts.len()));
        }
        if !self.all(cx).is_empty() && !self.goes_far(cx) {
            header = header.fact("最近一个月");
        }
        header.action(
            Button::new("play-unheard", "播放没听过的")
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
        // Those with something new come first.
        let new: HashSet<_> = self.all(cx).iter().map(|it| it.podcast.id).collect();
        let (first, last): (Vec<_>, Vec<_>) = podcasts.iter().partition(|it| new.contains(&it.id));
        let ordered = first.into_iter().chain(last);
        let most = if self.shows_all { usize::MAX } else { CHIPS };
        let mut chips = vec![
            Chip::new("all", "全部")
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
                Chip::new("others", format!("还有 {hidden} 个")).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.shows_all = true;
                        cx.notify();
                    },
                )),
            );
        }
        let page = cx.entity();
        let unheard = Checkbox::new("unheard", self.unheard)
            .label("只看没听完的")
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

    /// What there is instead of rows, if there are none.
    fn nothing(&self, cx: &mut Context<Self>) -> Option<Message> {
        if !self.shown.episodes.is_empty() {
            return None;
        }
        let pieces = self.pieces.read(cx);
        if let Some(error) = pieces.error().filter(|_| self.all(cx).is_empty()) {
            let gone = Message::new(IconName::Podcast, "没有更新");
            let pieces = self.pieces.clone();
            let trouble = trouble(error, gone, move |_, cx| {
                pieces.update(cx, |pieces, cx| pieces.retry(cx));
            });
            return Some(trouble.below(px(HEADER)));
        }
        if !pieces.is_whole() && !self.goes_far(cx) {
            // There may be some further on.
            return None;
        }
        Some(if self.unheard {
            Message::new(IconName::Check, "都听完了").text(if self.only.is_some() {
                "这个播客最近一个月的更新你都听过了"
            } else {
                "最近一个月的更新你都听过了"
            })
        } else {
            Message::new(IconName::Podcast, "最近没有更新").text("有新的一期时会出现在这里")
        })
    }

    /// What stands below the rows, and gets more of them.
    fn end(&self, cx: &mut Context<Self>) -> gpui::Div {
        let is_filtered = self.unheard || self.only.is_some();
        let pieces = self.pieces.read(cx);
        // What is looked for may be rare: after a month one has to ask for it.
        if is_filtered && self.goes_far(cx) && !pieces.is_whole() && pieces.error().is_none() {
            if pieces.is_asking() {
                return div().children(end_row(&self.pieces, cx));
            }
            let pieces = self.pieces.clone();
            let more = Button::new("earlier", "找更早的")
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
        about.push(format!("第 {number} 期"));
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
            title: NAME.into(),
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
            let message = Message::new(IconName::CircleUser, "登录后才能看到")
                .text("登录后，订阅的播客和更新会同步过来")
                .page()
                .action(
                    Button::new("login", "登录")
                        .icon(IconName::User)
                        .variant(ButtonVariant::Primary)
                        .on_click(|_, _, cx| login::open(cx)),
                );
            return usage.tag(frame.child(message));
        }
        let (podcasts, is_whole) = {
            let shelf = services(cx).collection.read(cx).shelf::<PodcastSummary>();
            let items = shelf.items().value().cloned();
            (items.unwrap_or_default(), shelf.is_whole())
        };
        if is_whole && podcasts.is_empty() {
            let message = Message::new(IconName::Podcast, "还没有订阅播客")
                .text("在播客的页面里点「订阅」，新的一期会出现在这里")
                .page()
                .action(
                    Button::new("suggestions", "看看推荐")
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
