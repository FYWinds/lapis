//! Replaces the lyrics while an episode plays. Shows its introduction and the
//! songs in it, or on the full page its chapters, in the size of lyrics.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FontWeight, Hsla, Pixels, Render, ScrollHandle, Subscription,
    Window, div, point, prelude::*, px, relative,
};
use gpui_base::transition;
use lapis_model::Track;
use lapis_store::settings::LyricAlignment;
use lapis_ui::{
    ActiveTheme, Button, FadingEnd, Ground, Grounded, IconName, Message, Skeleton, format, motion,
};

use crate::lyrics::Metrics;
use crate::playing::introduction::Introduction;
use crate::playing::playback::Playback;
use crate::services::services;
use crate::text::{common, playing as text};

/// How long automatic scrolling pauses after the user scrolls or clicks.
const HANDS_OFF: Duration = Duration::from_secs(6);
const ROLL: Duration = Duration::from_millis(400);
const ENTER: Duration = Duration::from_millis(360);
/// Where the current chapter is placed, as a fraction of the view height.
const ANCHOR: f32 = 0.4;
/// The maximum width of normal-size text.
const WIDEST: f32 = 620.;

/// Where the view is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    Panel,
    Full,
}

pub struct EpisodeView {
    surface: Surface,
    metrics: Metrics,
    playback: Entity<Playback>,
    introduction: Option<Introduction>,
    /// When the introduction was set, for the fade-in.
    arrived: Instant,
    /// When the user last scrolled or clicked in the view.
    touched: Option<Instant>,
    /// The chapter it last scrolled to.
    followed: Option<usize>,
    /// The content or the size has changed, and there is no new layout yet.
    is_new: bool,
    /// The scroll animation: start offset, end offset and start time.
    rolling: Option<(Pixels, Pixels, Instant)>,
    scroll: ScrollHandle,
    _watching: [Subscription; 3],
}

impl EpisodeView {
    pub fn new(surface: Surface, metrics: Metrics, cx: &mut Context<Self>) -> Self {
        let (playback, settings, songs) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.settings.clone(),
                services.songs.clone(),
            )
        };
        let mut this = Self {
            surface,
            metrics,
            introduction: None,
            arrived: Instant::now(),
            touched: None,
            followed: None,
            is_new: true,
            rolling: None,
            scroll: ScrollHandle::new(),
            _watching: [
                cx.observe(&playback, |this, _, cx| {
                    this.take_over(cx);
                    cx.notify();
                }),
                cx.observe(&settings, |this, _, cx| {
                    this.is_new = true;
                    cx.notify();
                }),
                cx.observe(&songs, |_, _, cx| cx.notify()),
            ],
            playback,
        };
        this.take_over(cx);
        this
    }

    /// Sets the text size and margins. Used by the full page, where they grow
    /// with the window.
    pub fn set_metrics(&mut self, metrics: Metrics, cx: &mut Context<Self>) {
        if self.metrics != metrics {
            self.metrics = metrics;
            self.is_new = true;
            cx.notify();
        }
    }

    /// Switches to the current episode once its details are known.
    fn take_over(&mut self, cx: &mut Context<Self>) {
        let playback = self.playback.read(cx);
        let track = playback.track();
        let episode = playback
            .episode()
            .filter(|episode| track == Some(Track::Episode(episode.id)));
        let shown = self.introduction.as_ref().map(Introduction::episode);
        let is_same = match (shown, episode) {
            (Some(shown), Some(episode)) => Arc::ptr_eq(shown, episode),
            (None, None) => true,
            _ => false,
        };
        if is_same {
            return;
        }
        self.introduction = episode.cloned().map(Introduction::new);
        self.arrived = Instant::now();
        self.touched = None;
        self.followed = None;
        self.rolling = None;
        self.is_new = true;
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    fn is_large(&self) -> bool {
        let introduction = self.introduction.as_ref();
        self.surface == Surface::Full && introduction.is_some_and(|it| it.chapters().is_cut())
    }

    /// The scroll offset for a chapter, by its index among the visible rows.
    fn target(&self, row: usize) -> Option<Pixels> {
        let page = self.scroll.bounds();
        let row = self.scroll.bounds_for_item(row)?;
        // The bounds of an item do not include the scroll offset.
        let top = row.top() - page.top();
        let most = self.scroll.max_offset().y;
        Some(-(top - page.size.height * ANCHOR).clamp(px(0.), most))
    }

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_large() {
            return;
        }
        let Some(introduction) = &self.introduction else {
            return;
        };
        let Some(now) = introduction.current(cx) else {
            return;
        };
        // Chapters without a name have no row.
        let chapters = &introduction.chapters()[..=now];
        let row = chapters.iter().filter(|it| !it.name.is_empty()).count();
        let row = row.saturating_sub(1);
        if std::mem::take(&mut self.is_new) {
            self.followed = Some(now);
            // The position of the row is only known after layout.
            cx.on_next_frame(window, move |this, _, cx| {
                if this.is_held() {
                    return;
                }
                if let Some(to) = this.target(row) {
                    this.rolling = None;
                    this.scroll.set_offset(point(px(0.), to));
                    cx.notify();
                }
            });
        } else if self.followed != Some(now) {
            self.followed = Some(now);
            if !self.is_held()
                && let Some(to) = self.target(row)
            {
                self.rolling = Some((self.scroll.offset().y, to, Instant::now()));
            }
        }
        if let Some((from, to, since)) = self.rolling {
            let done = motion::since(since, ROLL, motion::EMPHASIZED_OUT, window, cx);
            let at = from + (to - from) * done;
            self.scroll.set_offset(point(px(0.), at));
            if done >= 1. {
                self.rolling = None;
            }
        }
    }

    /// Whether the user has scrolled or clicked recently.
    fn is_held(&self) -> bool {
        self.touched.is_some_and(|at| at.elapsed() < HANDS_OFF)
    }

    fn touch(&mut self) {
        self.touched = Some(Instant::now());
        self.rolling = None;
    }

    /// One row for each chapter with a name.
    fn times(
        &self,
        introduction: &Introduction,
        em: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let current = introduction.current(cx);
        let at = self.playback.read(cx).position(cx).at;
        let chapters = introduction.chapters();
        (chapters.iter().enumerate())
            .filter(|(_, chapter)| !chapter.name.is_empty())
            .map(|(index, chapter)| {
                let heard = (current == Some(index)).then(|| {
                    let length = (chapter.end - chapter.start).as_secs_f32().max(1.);
                    (at.saturating_sub(chapter.start).as_secs_f32() / length).min(1.)
                });
                self.time(introduction, index, heard, em, window, cx)
                    .into_any_element()
            })
            .collect()
    }

    fn time(
        &self,
        introduction: &Introduction,
        index: usize,
        heard: Option<f32>,
        em: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let chapter = &introduction.chapters()[index];
        let is_now = heard.is_some();
        let theme = cx.theme();
        let ink = if is_now { theme.text } else { theme.ink(0.45) };
        let ink: Hsla = transition(
            gpui::ElementId::from(("time-ink", index)),
            ink,
            motion::enter(),
            window,
            cx,
        );
        let theme = cx.theme();
        let (hover, clear) = (theme.ink(0.07), theme.ink(0.7));
        let group = format!("time-{index}");
        let (among, at) = introduction.among().clone();
        let start = chapter.start;
        let pad = px(self.metrics.pad);
        div()
            .id(("time", index))
            .flex_none()
            .w_full()
            .px(pad)
            .py(px(em * 0.36))
            .flex()
            .items_baseline()
            .gap(px(em * 0.6))
            .ground(
                Ground::new(theme.radius_lg)
                    .group(group.clone())
                    .hover(hover),
            )
            .cursor_pointer()
            .on_click(move |_, _, cx| among.play_from(at, start, cx))
            .child(
                div()
                    .flex_none()
                    .min_w(px(em * 2.))
                    .text_size(px((em * 0.5).max(12.)))
                    .font_weight(FontWeight::MEDIUM)
                    .font_features(format::tabular())
                    .text_color(theme.ink(if is_now { 0.8 } else { 0.5 }))
                    .child(format::clock(start)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(em * 0.82))
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.3))
                    .text_color(ink)
                    .when(!is_now, |name| {
                        name.group_hover(group, move |style| style.text_color(clear))
                    })
                    .child(chapter.name.clone()),
            )
            .children(heard.map(|heard| {
                div()
                    .absolute()
                    .left(pad)
                    .right(pad)
                    .bottom(Ground::INSET)
                    .h(px(2.))
                    .rounded(px(1.))
                    .overflow_hidden()
                    .bg(theme.ink(0.14))
                    .child(div().h_full().w(relative(heard)).bg(theme.text))
            }))
    }

    /// The placeholder shown while the introduction loads.
    fn pending(&self) -> AnyElement {
        const BARS: [f32; 6] = [0.94, 0.86, 0.9, 0.42, 0.8, 0.64];
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .pt(px(6.))
            .children(BARS.map(|width| {
                Skeleton::new()
                    .h(px(12.))
                    .w(relative(width))
                    .rounded(px(6.))
            }))
            .into_any_element()
    }
}

impl Render for EpisodeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow(window, cx);
        let is_large = self.is_large();
        let metrics = self.metrics;
        let lyrics = services(cx).settings.read(cx).lyrics.clone();
        let em = metrics.em(lyrics.size);
        let entered = motion::since(self.arrived, ENTER, motion::EMPHASIZED_OUT, window, cx);
        let content = match &self.introduction {
            Some(introduction) if is_large => self.times(introduction, em, window, cx),
            Some(introduction) => {
                let text = introduction.text(window, cx);
                // Song rows have the same text size everywhere.
                let songs = introduction
                    .songs(window, cx)
                    .map(|songs| div().text_size(cx.theme().text_body).child(songs));
                vec![div().child(text).children(songs).into_any_element()]
            }
            None if self.playback.read(cx).has_lost_episode() => {
                let again = Button::new("again", common::retry()).on_click(|_, _, cx| {
                    let playback = services(cx).playback.clone();
                    playback.update(cx, Playback::look_up);
                });
                let message = Message::new(IconName::CircleAlert, text::episode_not_loaded())
                    .action(again)
                    .into_any_element();
                vec![div().my_auto().child(message).into_any_element()]
            }
            None => vec![self.pending()],
        };
        let theme = cx.theme();
        let pad = if is_large { metrics.pad } else { 0. };
        // Chapter and song rows extend past the text and must not be clipped.
        let scroll = div()
            .id("episode-about")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _, _, _| this.touch()))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, _| this.touch()),
            )
            .pt(px(metrics.top + 26.))
            .pb(px(if is_large { 72. } else { 40. }))
            .pl(px(metrics.left - pad))
            .pr(px(metrics.right - pad))
            .flex()
            .flex_col()
            .opacity(entered);
        let scroll = match lyrics.alignment {
            _ if !metrics.widest.is_finite() => scroll,
            LyricAlignment::Left => scroll.items_start(),
            LyricAlignment::Center => scroll.items_center(),
            LyricAlignment::Right => scroll.items_end(),
        };
        let widest = if is_large {
            em * metrics.widest + 2. * pad
        } else {
            WIDEST
        };
        let is_full = self.surface == Surface::Full;
        let last = content.len() - 1;
        let scroll = scroll.children(content.into_iter().enumerate().map(|(row, part)| {
            let part = div()
                .relative()
                .top(px(8. * (1. - entered)))
                .flex_none()
                .w_full()
                .child(part);
            // Centered if there is enough room, otherwise aligned to the top.
            part.when(is_large && row == 0, |part| part.mt_auto())
                .when(is_large && row == last, |part| part.mb_auto())
                .when(is_full && widest.is_finite(), |part| part.max_w(px(widest)))
        }));
        let scroll = if is_large {
            scroll
        } else {
            scroll
                .line_height(relative(1.75))
                .text_color(theme.ink(0.7))
                .when(is_full, |text| text.text_size(px(em * 0.58)))
        };
        FadingEnd::new(px(40.), scroll).start(px(metrics.top), px(24.))
    }
}
