//! One episode: playback, introduction, and the episodes before and after it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Entity, IntoElement, Pixels, Render, Task,
    Window, canvas, div, prelude::*, px,
};
use lapis_model::{
    Episode, EpisodeId, EpisodeMark, EpisodeOrder, Error, Load, Page as Piece, Phase, Podcast,
    PodcastId, Result, Thread,
};
use lapis_store::{CacheKey, Cached};
use lapis_ui::format::{Calendar, count};
use lapis_ui::{
    ActiveTheme, BarButton, Button, ButtonVariant, ChapterLine, ComponentMeta, ComponentUse, Cover,
    DropdownMenu, FadingEnd, IconButton, IconName, LinkText, Menu, MenuItem, Message, PageFrame,
    PageHeader, PageScroll, Part, Popover, Skeleton, Tabs, component_meta, metrics, motion,
    page_width,
};

use super::super::common::{come, comments, owner, section, stale, trouble};
use super::parts;
use crate::comments::Comments;
use crate::data::artwork;
use crate::data::listened::Heard;
use crate::login;
use crate::messages::share::{self, Parcel};
use crate::playing::controls::{Controls, sleep_menu, sleep_text};
use crate::playing::introduction::Introduction;
use crate::playing::{now, transport};
use crate::services::services;
use crate::shell::account::{self, Act};
use crate::shell::navigator;
use crate::shell::navigator::{Action, HEADLINE_COVER, Headline, Page};
use crate::shell::route::Route;
use crate::text::{common, podcasts, podcasts_episode as text};
use crate::things::episodes::{self, Group};
use crate::things::song_actions::next_words;
use crate::things::{self, Thing};

static META: ComponentMeta = component_meta!("EpisodePage");

/// An introduction taller than `LONG` is folded to `FOLDED`. One that is only
/// slightly taller than `FOLDED` is shown in full.
const LONG: f32 = 520.;
const FOLDED: f32 = 440.;
const FADE: f32 = 90.;
const UNFOLD: Duration = Duration::from_millis(320);
/// From `WIDE` on, the columns are wider. At or below `NARROW`, the page has a
/// single column.
const WIDE: f32 = 1_200.;
const NARROW: f32 = 860.;
/// Width of the play button with the label "接着听" and its icon, so that the
/// button keeps its width when the label changes.
const PLAY: f32 = 89.;
/// Number of episodes in the nearby list, including this one, and how many of
/// them come before it.
const NEAR: usize = 5;
const BEFORE: usize = 2;
/// Number of episodes after which the search for this one in its podcast stops.
const FAR: usize = 1_000;

/// The tab values say whether the tab shows the comments.
fn tabs() -> [(bool, &'static str); 2] {
    [(false, text::introduction()), (true, common::comments())]
}

pub struct EpisodePage {
    id: EpisodeId,
    episode: Load<Introduction>,
    parts: Rc<[Part]>,
    podcast: Option<Podcast>,
    /// The podcast of the episode, known even if the episode itself is gone.
    podcast_id: Option<PodcastId>,
    /// Consecutive episodes of the podcast, latest first, and the index of this
    /// one among them.
    around: Option<(Group, usize)>,
    asking: Task<()>,
    looking: Option<Task<()>>,
    comments: Option<Entity<Comments>>,
    shows_comments: bool,
    /// When the tab was last switched.
    turned: Option<Instant>,
    /// Full height of the introduction, measured when it is first drawn.
    height: Rc<Cell<Pixels>>,
    is_open: bool,
    /// When the introduction was last folded or unfolded.
    folded: Option<Instant>,
    had_timer: bool,
    controls: Entity<Controls>,
    scroll: PageScroll,
}

impl EpisodePage {
    pub fn new(id: EpisodeId, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let services = services(cx);
        let (playback, settings) = (services.playback.clone(), services.settings.clone());
        let (listened, thumbs) = (services.listened.clone(), services.thumbs.clone());
        let known = services.episodes.read(cx).item(id).cloned();
        let (collection, library) = (services.collection.clone(), services.library.clone());
        cx.observe(&playback, |this, _, cx| this.played(cx))
            .detach();
        cx.subscribe(&listened, |this, _, heard, cx| match heard {
            Heard::Further { episode, .. } if *episode != this.id => {}
            _ => cx.notify(),
        })
        .detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();
        cx.observe(&thumbs, |_, _, cx| cx.notify()).detach();
        cx.observe(&collection, |_, _, cx| cx.notify()).detach();
        cx.observe(&library, |_, _, cx| cx.notify()).detach();
        listened.update(cx, |listened, cx| listened.want([id], cx));
        thumbs.update(cx, |thumbs, cx| thumbs.want(id, cx));
        let controls = cx.new(|cx| Controls::new(window, cx));
        cx.observe(&controls, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            id,
            episode: Load::default(),
            parts: Rc::new([]),
            podcast: None,
            podcast_id: None,
            around: None,
            asking: Task::ready(()),
            looking: None,
            comments: None,
            shows_comments: false,
            turned: None,
            height: Rc::default(),
            is_open: false,
            folded: None,
            had_timer: false,
            controls,
            scroll: PageScroll::new(),
        };
        if let Some(known) = known {
            this.show((*known).clone(), cx);
        }
        this.load(true, cx);
        this
    }

    // Loading.

    /// Shows the cached episode until the service responds.
    fn load(&mut self, is_first: bool, cx: &mut Context<Self>) {
        self.episode.begin();
        cx.notify();
        let id = self.id;
        let answer = services(cx).ask(|it| it.episode(id));
        let kept = is_first.then(|| services(cx).engine.profile().cached_episodes(vec![id]));
        self.asking = cx.spawn(async move |this, cx| {
            if let Some(kept) = kept
                && let Some(episode) = kept.await.ok().and_then(|kept| kept.into_iter().next())
            {
                let _ = this.update(cx, |this, cx| {
                    this.show(episode.value, cx);
                    this.episode.begin();
                });
            }
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| this.loaded(answer, cx));
        });
    }

    fn loaded(&mut self, answer: Result<Episode>, cx: &mut Context<Self>) {
        match answer {
            Ok(episode) => {
                let profile = services(cx).engine.profile();
                drop(profile.cache_episodes(vec![episode.clone()]));
                self.show(episode, cx);
            }
            Err(error) => {
                if error.is_gone() {
                    // The cached episode is not usable either.
                    self.episode.clear();
                } else if self.episode.value().is_some() {
                    stale(&error, cx);
                }
                self.episode.finish(Err(error));
            }
        }
        cx.notify();
    }

    fn show(&mut self, episode: Episode, cx: &mut Context<Self>) {
        let podcast = episodes::podcast_of(&episode);
        let listened = services(cx).listened.clone();
        listened.update(cx, |listened, cx| listened.want_rights(&episode, cx));
        let mut introduction = Introduction::new(Arc::new(episode));
        if let Some((group, at)) = self.around.clone() {
            introduction.set_among(group, at);
        }
        let chapters = introduction.chapters();
        self.parts = (chapters.iter())
            .map(|chapter| Part {
                at: chapter.start,
                name: if chapters.is_cut() {
                    chapter.name.clone()
                } else {
                    "".into()
                },
            })
            .collect();
        self.episode = Load::ready(introduction);
        self.podcast_id = podcast;
        if let Some(podcast) = podcast.filter(|_| self.looking.is_none()) {
            self.look_around(podcast, cx);
        }
        cx.notify();
    }

    /// Loads the podcast and the episodes around this one.
    fn look_around(&mut self, podcast: PodcastId, cx: &mut Context<Self>) {
        let (id, number) = (self.id, self.episode().and_then(|it| it.number));
        self.looking = Some(cx.spawn(async move |this, cx| {
            let (profile, answer) = cx.update(|cx| {
                let profile = services(cx).engine.profile();
                (profile, services(cx).ask(|it| it.podcast(podcast)))
            });
            let kept = profile.cached(CacheKey::podcast(podcast));
            let first = profile.cached(CacheKey::podcast_episodes(podcast));
            if let Ok(Some(Cached { value, .. })) = kept.await {
                let _ = this.update(cx, |this, cx| this.of(value, cx));
            }
            if let Ok(Some(Cached { value, .. })) = first.await {
                let _ = this.update(cx, |this, cx| this.stand_in(value.items, cx));
            }
            let mut total = 0;
            if let Ok(answer) = answer.await {
                total = answer.summary.episode_count;
                drop(profile.cache(CacheKey::podcast(podcast), answer.clone()));
                let _ = this.update(cx, |this, cx| this.of(answer, cx));
            }
            // Start from the end that is closer to the episode.
            let order = match number {
                Some(number) if number * 2 < total => EpisodeOrder::Earliest,
                _ => EpisodeOrder::Latest,
            };
            let (mut all, mut from) = (Vec::new(), None);
            loop {
                let piece = cx
                    .update(|cx| services(cx).ask(|it| it.podcast_episodes(podcast, order, from)));
                let Piece { items, next, .. } = match piece.await {
                    Ok(piece) => {
                        if order == EpisodeOrder::Latest && all.is_empty() {
                            let key = CacheKey::podcast_episodes(podcast);
                            drop(profile.cache(key, piece.clone()));
                        }
                        piece
                    }
                    Err(error) => {
                        log::warn!("failed to load the neighboring episodes: {error}");
                        let _ = this.update(cx, |this, _| {
                            // `looking` holds this task, which is about to
                            // finish. Clearing it allows another attempt with
                            // the next response for the episode.
                            this.looking.take().into_iter().for_each(Task::detach);
                        });
                        return;
                    }
                };
                all.extend(items);
                let place = all.iter().position(|episode| episode.id == id);
                let is_enough = place.is_some_and(|at| at + NEAR <= all.len());
                if is_enough || next.is_none() || all.len() >= FAR {
                    break;
                }
                from = next;
            }
            if order == EpisodeOrder::Earliest {
                all.reverse();
            }
            let _ = this.update(cx, |this, cx| this.stand_in(all, cx));
        }));
    }

    fn of(&mut self, podcast: Podcast, cx: &mut Context<Self>) {
        self.podcast = Some(podcast);
        cx.notify();
    }

    fn stand_in(&mut self, episodes: Vec<Episode>, cx: &mut Context<Self>) {
        let Some(at) = episodes.iter().position(|episode| episode.id == self.id) else {
            return;
        };
        let source = episodes::source(episodes[at].podcast.id, &episodes[at].podcast.title);
        let group = Group::new(episodes.into_iter().map(Arc::new), source);
        if let Some(introduction) = self.episode.value_mut() {
            introduction.set_among(group.clone(), at);
        }
        self.around = Some((group, at));
        cx.notify();
    }

    fn episode(&self) -> Option<&Arc<Episode>> {
        self.episode.value().map(Introduction::episode)
    }

    // Playback.

    /// Redraws the remaining time of the sleep timer.
    fn played(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let has_timer = playback.snapshot().timer.is_some();
        if has_timer || self.had_timer {
            self.had_timer = has_timer;
            cx.notify();
        }
    }

    fn play(&self, cx: &mut App) {
        if let Some(introduction) = self.episode.value() {
            let (group, at) = introduction.among().clone();
            group.play(at, cx);
        }
    }

    fn play_at(&self, moment: Duration, cx: &mut App) {
        if let Some(introduction) = self.episode.value() {
            let (group, at) = introduction.among().clone();
            group.play_from(at, moment, cx);
        }
    }

    /// The playback position, or the position where the user stopped.
    fn at(&self, episode: &Episode, cx: &App) -> Duration {
        let services = services(cx);
        if episodes::playing(self.id, cx).is_some() {
            return services.playback.read(cx).position(cx).at;
        }
        match services.listened.read(cx).of(self.id, cx) {
            Some(progress) if progress.finished => episode.duration,
            Some(progress) => progress.position,
            None => Duration::ZERO,
        }
    }

    // User actions.

    fn turn_to(&mut self, comments: bool, cx: &mut Context<Self>) {
        if self.shows_comments != comments {
            self.shows_comments = comments;
            self.turned = Some(Instant::now());
            cx.notify();
        }
    }

    fn fold(&mut self, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        self.folded = Some(Instant::now());
        cx.notify();
    }

    // Rendering.

    fn header(
        &self,
        episode: &Arc<Episode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PageHeader {
        let size = PageHeader::cover_size(window, cx);
        let calendar = Calendar::now();
        let mut header = PageHeader::new("header", &self.scroll, episode.title.clone())
            .cover(episodes::art(episodes::picture(episode), size, window, cx))
            .kind(match episode.number {
                Some(number) => common::episode_number(number),
                None => common::episode().to_owned(),
            });
        if let Some(podcast) = episodes::podcast_of(episode)
            && !episode.podcast.title.is_empty()
        {
            header = header.part_of(episode.podcast.title.clone(), move |_, cx| {
                navigator::go(Route::Podcast(podcast), cx);
            });
        }
        let plays = episode.play_count;
        let facts = [
            episodes::date(episode, &calendar),
            episodes::time(episode),
            (plays > 0).then(|| common::plays(count(plays))),
        ];
        for fact in facts.into_iter().flatten() {
            header = header.fact(fact);
        }
        if let Some(host) = episode.host.as_ref().filter(|host| !host.name.is_empty()) {
            header = owner(header, host, window, cx);
        }
        if episodes::blocked(episode, cx).is_some() {
            return header;
        }
        if let Some(badge) = episodes::badge(episode) {
            header = header.badge(badge);
        }
        // The buttons do not fit into one row on a narrow page.
        header.action(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .children(self.buttons(episode, cx)),
        )
    }

    fn buttons(&self, episode: &Arc<Episode>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let (is_begun, is_finished) = {
            let listened = services(cx).listened.read(cx);
            (
                listened.is_begun(self.id, cx),
                listened.is_finished(self.id, cx),
            )
        };
        let (icon, label) = match episodes::playing(self.id, cx) {
            Some(true) => (IconName::PauseFilled, common::pause()),
            _ if is_begun => (IconName::PlayFilled, podcasts::resume()),
            _ if is_finished => (IconName::PlayFilled, text::play_again()),
            _ => (IconName::PlayFilled, common::play()),
        };
        let play = Button::new("play", label)
            .icon(icon)
            .variant(ButtonVariant::Primary)
            .min_width(px(PLAY))
            .on_click(cx.listener(|this, _, _, cx| this.play(cx)));

        let (is_liked, likes) = match services(cx).thumbs.read(cx).of(self.id) {
            Some(known) => (known.liked, count(known.like_count)),
            None => (false, String::new()),
        };
        let id = self.id;
        let thumb = Button::new("thumb", likes)
            .icon(IconName::ThumbsUp)
            .variant(ButtonVariant::Ghost)
            .round()
            .lit(is_liked)
            .tooltip(if is_liked {
                common::thumb_undo()
            } else {
                common::thumb_up()
            })
            .locked(account::locked(Act::Thumb, cx))
            .on_click(move |_, _, cx| {
                let thumbs = services(cx).thumbs.clone();
                thumbs.update(cx, |thumbs, cx| thumbs.set(id, !is_liked, cx));
            });

        let to_load = episode.clone();
        let load = IconButton::new("download", IconName::Download)
            .tooltip(common::download())
            .on_click(move |_, _, cx| episodes::download(std::slice::from_ref(&to_load), cx));
        let for_menu = episode.clone();
        let more = DropdownMenu::new(
            "more",
            IconButton::new("more-button", IconName::Ellipsis).tooltip(common::more()),
            move |_, cx| more(&for_menu, cx),
        );
        vec![
            play.into_any_element(),
            self.leap(true, cx).into_any_element(),
            self.leap(false, cx).into_any_element(),
            self.speed(cx).into_any_element(),
            sleep(cx).into_any_element(),
            div().w(px(4.)).into_any_element(),
            thumb.into_any_element(),
            load.into_any_element(),
            more.into_any_element(),
        ]
    }

    /// Skips 15 seconds back or forward. Only enabled for the current episode.
    fn leap(&self, back: bool, cx: &App) -> BarButton {
        let (id, tip) = if back {
            ("back", common::leap_back())
        } else {
            ("on", common::leap_on())
        };
        BarButton::leap(id, back)
            .size(px(34.))
            .icon_size(px(24.))
            .color(cx.theme().text)
            .tooltip(tip)
            .disabled(episodes::playing(self.id, cx).is_none())
            .act(move |_, cx| {
                transport::leap(back, cx);
                None
            })
    }

    fn speed(&self, cx: &App) -> Popover {
        let speed = services(cx).settings.read(cx).remembered.podcast_speed;
        let button = Button::new("speed-button", now::speed_name(speed))
            .round()
            .min_width(px(52.))
            .lit((speed - 1.).abs() > 0.001)
            .tooltip(common::speed());
        self.controls.read(cx).speed_popover("speed", button)
    }

    fn line(&self, episode: &Episode, cx: &mut Context<Self>) -> AnyElement {
        if let Some(why) = episodes::blocked(episode, cx) {
            return div()
                .px(px(metrics::GUTTER))
                .pb(px(14.))
                .child(unpaid(episode, why, cx).line())
                .into_any_element();
        }
        if episode.duration.is_zero() {
            // The duration arrives with the full episode.
            return div().into_any_element();
        }
        let services = services(cx);
        let is_current = episodes::playing(self.id, cx).is_some();
        let speed = services.settings.read(cx).remembered.podcast_speed;
        let is_finished = services.listened.read(cx).is_finished(self.id, cx);
        let page = cx.entity().downgrade();
        let line = ChapterLine::new(
            "line",
            self.at(episode, cx),
            episode.duration,
            self.parts.clone(),
            move |to, _, cx| {
                let page = page.clone();
                // Deferred because the player reads the page.
                cx.defer(move |cx| {
                    let _ = page.update(cx, |page, cx| page.play_at(to, cx));
                });
            },
        )
        .speed(if is_current { speed } else { 1. })
        .finished(is_finished && !is_current);
        div()
            .px(px(metrics::GUTTER))
            .pb(px(14.))
            .child(line)
            .into_any_element()
    }

    fn tab_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity();
        let row = Tabs::new("tabs", self.shows_comments)
            .items(tabs())
            .on_change(move |comments, _, cx| {
                this.update(cx, |this, cx| this.turn_to(comments, cx));
            });
        // Once loaded, the comments have the more accurate count.
        let known = services(cx).thumbs.read(cx).of(self.id);
        let comments = (self.comments.as_ref())
            .and_then(|comments| comments.read(cx).count())
            .or(known.map(|it| it.comment_count));
        let row = match comments.filter(|count| *count > 0) {
            Some(comments) => row.count(true, count(comments)),
            None => row,
        };
        section().child(row.divider(true))
    }

    fn about(
        &self,
        introduction: &Introduction,
        most: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let height = self.height.get();
        let is_long = height > px(LONG);
        let measured = self.height.clone();
        let text = div()
            .relative()
            .flex_none()
            .pt(px(8.))
            .px(px(metrics::GUTTER))
            .line_height(gpui::relative(1.75))
            .text_color(cx.theme().text_secondary)
            .child(introduction.text(window, cx))
            .child(
                canvas(
                    move |bounds: Bounds<Pixels>, window, _| {
                        if measured.replace(bounds.size.height) != bounds.size.height {
                            // Redraw requests made while drawing are dropped.
                            window.on_next_frame(|window, _| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        let come = self.folded.map_or(1., |at| {
            motion::since(at, UNFOLD, motion::EMPHASIZED_OUT, window, cx)
        });
        let open = if self.is_open { come } else { 1. - come };
        let text = if is_long && open < 1. {
            let shown = px(FOLDED) + (height - px(FOLDED)) * open;
            div()
                .h(shown)
                .overflow_hidden()
                .child(FadingEnd::new(px(FADE * (1. - open)), text))
        } else {
            // Limit the height until it is measured, so that a long
            // introduction does not make the page jump when it folds.
            div()
                .when(height == px(0.), |text| text.max_h(px(LONG)))
                .overflow_hidden()
                .child(text)
        };
        let (label, icon) = if self.is_open {
            (common::collapse(), IconName::ChevronUp)
        } else {
            (text::expand(), IconName::ChevronDown)
        };
        let unfold = is_long.then(|| {
            div().flex().pt(px(8.)).px(px(metrics::GUTTER)).child(
                Button::new("unfold", label)
                    .icon_after(icon)
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.fold(cx))),
            )
        });
        let songs = introduction.songs(window, cx);
        div()
            .max_w(most)
            .child(text)
            .children(unfold)
            .children(songs.map(|songs| {
                div()
                    .px(px(metrics::GUTTER))
                    .pt(px(6.))
                    .pb(px(20.))
                    .child(songs)
            }))
    }

    fn beside(&self, is_below: bool, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let podcast = self.podcast.as_ref().map(|it| card(it, window, cx));
        let near = self.around.as_ref().map(|(group, at)| {
            let count = group.episodes.len();
            let from = (at.saturating_sub(BEFORE)).min(count.saturating_sub(NEAR));
            let calendar = Calendar::now();
            let rows: Vec<_> = (from..count.min(from + NEAR))
                .map(|row| {
                    let episode = &group.episodes[row];
                    let number = episode.number.map(common::episode_number);
                    let words = [
                        number,
                        episodes::day(episode, &calendar),
                        episodes::time(episode),
                    ];
                    let words: Vec<_> = words.into_iter().flatten().collect();
                    let words = words.join(" · ");
                    let heard = services(cx).listened.read(cx).mark(episode.id, cx);
                    group
                        .bare_row(row, window, cx)
                        .height(px(54.))
                        .padding(px(10.))
                        .line(LinkText::new("line").text(words))
                        .heard(heard.map(|heard| heard.width(px(28.)).wordless()))
                        .here(row == *at)
                })
                .collect();
            div()
                .pt(px(20.))
                .child(
                    div()
                        .pb(px(8.))
                        .when(!is_below, |title| title.px(px(10.)))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(text::nearby()),
                )
                .child(
                    div()
                        .when(is_below, |rows| rows.mx(px(-10.)))
                        .children(rows),
                )
        });
        div().children(podcast).children(near)
    }

    fn content(
        &mut self,
        episode: &Arc<Episode>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let room = page_width(window, cx);
        let is_below = room <= px(NARROW);
        let (side, most) = if room >= px(WIDE) {
            (px(380.), px(800.))
        } else {
            (px(300.), px(680.))
        };
        let main = if is_below { room } else { room - side - px(8.) };
        let body = if self.shows_comments {
            let thread = Thread::Episode(self.id);
            comments(&mut self.comments, thread, main, window, cx)
        } else {
            match self.episode.value() {
                Some(introduction) => self.about(introduction, most, window, cx),
                None => div(),
            }
        };
        let main =
            div()
                .min_w_0()
                .child(self.tab_row(cx))
                .child(come(body, self.turned, window, cx));
        let beside = self.beside(is_below, window, cx);
        let content = if is_below {
            div()
                .child(main)
                .child(beside.px(px(metrics::GUTTER)).pt(px(8.)).pb(px(20.)))
        } else {
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(main.flex_1())
                .child(
                    beside
                        .flex_none()
                        .w(side)
                        .pt(px(14.))
                        .pr(px(20.))
                        .pb(px(20.)),
                )
        };
        div().child(self.line(episode, cx)).child(content)
    }

    fn gone(&self) -> Message {
        let message = Message::new(IconName::Podcast, text::gone()).text(text::gone_hint());
        match self.podcast_id {
            Some(podcast) => message.action(
                Button::new("others", text::gone_same_podcast())
                    .on_click(move |_, _, cx| navigator::go(Route::Podcast(podcast), cx)),
            ),
            None => message.action(
                Button::new("others", text::gone_other_podcasts())
                    .on_click(|_, _, cx| navigator::go(Route::Podcasts, cx)),
            ),
        }
    }
}

fn sleep(cx: &App) -> DropdownMenu {
    let rest = sleep_text(cx);
    let is_set = rest.is_some();
    let button = Button::new("sleep-button", rest.unwrap_or_else(|| text::timer().into()))
        .icon(IconName::Timer)
        .round()
        .lit(is_set)
        .tooltip(common::sleep_timer());
    DropdownMenu::new("sleep", button, |_, cx| sleep_menu(cx))
}

fn more(episode: &Arc<Episode>, cx: &mut App) -> Menu {
    let (icon, label) = next_words(cx);
    let source = episodes::source(episode.podcast.id, &episode.podcast.title);
    let next = episode.clone();
    Menu::new()
        .item(episodes::marking(std::slice::from_ref(episode), cx))
        .item(
            MenuItem::new(label)
                .icon(icon)
                .disabled(episodes::playing(episode.id, cx).is_some())
                .on_select(move |_, cx| {
                    episodes::play_next(std::slice::from_ref(&next), source.clone(), cx);
                }),
        )
        .separator()
        .item(episodes::open_podcast(episode.podcast.id))
        .item(share::item(Parcel::episode(episode), cx))
        .item(episodes::share(episode))
}

/// The message shown instead of the playback controls.
fn unpaid(episode: &Episode, why: &'static str, cx: &App) -> Message {
    let podcast = episode.podcast.id;
    let is_for_members = episode.mark == Some(EpisodeMark::Members);
    let message = if is_for_members {
        Message::new(IconName::Lock, why)
    } else {
        Message::new(IconName::Lock, text::unpaid()).text(text::unpaid_hint())
    };
    let message = if account::is_signed_in(cx) {
        message
    } else {
        let sign_in = Button::new("login", common::sign_in());
        message.action(sign_in.on_click(|_, _, cx| login::open(cx)))
    };
    if is_for_members {
        return message;
    }
    message.action(
        Button::new("free", text::unpaid_free())
            .on_click(move |_, _, cx| navigator::go(Route::FreeEpisodes(podcast), cx)),
    )
}

/// The podcast the episode belongs to.
fn card(podcast: &Podcast, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let summary = &podcast.summary;
    let id = summary.id;
    let art = episodes::art(&summary.artwork, px(48.), window, cx);
    let thing = Thing::from(summary);
    let theme = cx.theme();
    let (rest, hover) = (theme.ink(0.04), theme.ink(0.07));
    let words = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .truncate()
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(gpui::SharedString::from(summary.title.clone())),
        )
        .child(
            div()
                .truncate()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(format!(
                    "{} · {}",
                    common::episodes(summary.episode_count),
                    podcasts::subscribers(count(summary.subscriber_count))
                )),
        );
    let card = div()
        .id("podcast")
        .p(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .rounded(theme.radius_lg)
        .bg(rest)
        .hover(move |style| style.bg(hover))
        .cursor_pointer()
        .child(Cover::new(art, px(48.)).radius(theme.radius_sm))
        .child(words)
        .child(parts::subscribe_within(
            parts::subscribe(summary, podcast.subscribed, cx).small(),
        ))
        .on_click(move |_, _, cx| navigator::go(Route::Podcast(id), cx));
    lapis_ui::ContextMenu::new("podcast-menu", card, move |_, cx| things::menu(&thing, cx))
}

impl Page for EpisodePage {
    fn scroll(&self) -> &PageScroll {
        &self.scroll
    }

    fn headline(this: &Entity<Self>, window: &mut Window, cx: &mut App) -> Option<Headline> {
        let episode = this.read(cx).episode()?.clone();
        let cover = episodes::art(episodes::picture(&episode), px(HEADLINE_COVER), window, cx);
        let can_play = episodes::blocked(&episode, cx).is_none();
        let page = this.clone();
        Some(Headline {
            title: episode.title.clone().into(),
            cover,
            playing: episodes::playing(episode.id, cx) == Some(true),
            play: can_play.then(|| {
                let play: Action = Rc::new(move |_, cx| {
                    // Deferred because the player reads the page.
                    let page = page.clone();
                    cx.defer(move |cx| page.update(cx, |page, cx| page.play(cx)));
                });
                play
            }),
        })
    }
}

/// Placeholders for the progress line and the introduction.
fn pending() -> impl IntoElement {
    let bar = |part: f32| {
        let bar = Skeleton::new().h(px(12.)).rounded(px(4.));
        bar.w(gpui::relative(part))
    };
    let line = Skeleton::new().w_full().h(px(4.)).mt(px(8.));
    div()
        .child(div().h(px(52.)).px(px(metrics::GUTTER)).child(line))
        .child(section().child(Tabs::new("tabs", false).divider(true).items(tabs())))
        .child(
            div()
                .max_w(px(680.))
                .pt(px(12.))
                .px(px(metrics::GUTTER))
                .flex()
                .flex_col()
                .gap(px(14.))
                .children([0.92, 0.84, 0.9, 0.4, 0.88, 0.95, 0.7, 0.86, 0.5].map(bar)),
        )
}

impl Render for EpisodePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = PageFrame::new(("episode", self.id.0), &self.scroll);
        let failed: Option<Error> = match self.episode.phase() {
            Phase::Failed(error) => Some(error.clone()),
            _ => None,
        };
        let page = match (self.episode().cloned(), failed) {
            (Some(episode), _) => {
                let tint = artwork::tint(episodes::picture(&episode), 0, cx);
                let header = self.header(&episode, window, cx);
                frame
                    .tint(tint)
                    .child(header)
                    .child(self.content(&episode, window, cx))
            }
            (None, Some(error)) if error.is_gone() => frame.child(self.gone().page()),
            (None, Some(error)) => {
                let this = cx.entity().downgrade();
                frame.child(trouble(&error, self.gone(), move |_, cx| {
                    let _ = this.update(cx, |this, cx| this.load(false, cx));
                }))
            }
            _ => frame
                .child(PageHeader::loading(window, cx))
                .child(pending()),
        };
        ComponentUse::new(&META).tag(page)
    }
}
