//! What a style of the full page shows of the track, and its controls. The
//! lyrics and what lies over the page are not part of it.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Context, Div, Entity, FontWeight, Hsla, IntoElement, Pixels, Render,
    RenderImage, SharedString, Subscription, TextRun, WeakEntity, Window, black, div, prelude::*,
    px, relative, white,
};
use gpui_base::{Easing, Transition};
use lapis_model::PlayState;
use lapis_store::settings::PageStyle;
use lapis_ui::{
    ActiveTheme, BarState, CoverSwap, DropdownMenu, FloatRegion, Glass, Icon, IconName, Links,
    PlayDisc, SeekBar, Swapped, TroubleLine, format, motion, swap, tipped,
};

use super::{
    PlayerPage, Sheet,
    geometry::{Column, Geometry, Rect},
    grounds::{Bakery, picture_glass, split_tone},
};
use crate::{
    artwork,
    controls::{self, Controls, Fit},
    lyrics::{Lack, lack_chip, lack_stage},
    now::{self, Now},
    playback::{Playback, Turned},
    services::services,
    track_menu, transport,
};

/// How long the parts take to their places when lyrics come or go.
const REARRANGE: Duration = Duration::from_millis(720);
const REARRANGED: Easing = Easing::CubicBezier {
    x1: 0.3,
    y1: 0.7,
    x2: 0.1,
    y2: 1.,
};
/// A cover falls back when the music stops, and springs forward with it.
const FALL: Duration = Duration::from_millis(700);
const FALLEN: f32 = 0.9;
const FALLING: Easing = Easing::CubicBezier {
    x1: 0.3,
    y1: 1.2,
    x2: 0.4,
    y2: 1.,
};
pub const DISPLAY: &str = "Segoe UI Variable Display";

/// What the page tells it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plan {
    pub geometry: Geometry,
    /// Why there are no lyrics, if there are none.
    pub lack: Option<Lack>,
    /// How much of the glass with the lyrics is there.
    pub open: f32,
    pub sheet: Option<Sheet>,
    /// The cover is on its way from or to somewhere else.
    pub is_away: bool,
}

pub struct Stage {
    style: PageStyle,
    page: WeakEntity<PlayerPage>,
    controls: Entity<Controls>,
    bakery: Entity<Bakery>,
    playback: Entity<Playback>,
    plan: Plan,
    /// Lyrics came or went at this time.
    rearranged: Option<Instant>,
    comments: Option<u64>,
    calendar: format::Calendar,
    region: FloatRegion,
    _watching: [Subscription; 7],
}

/// The words about the track, which leave before others come.
#[derive(Clone, PartialEq)]
struct Words {
    title: SharedString,
    by: std::rc::Rc<[lapis_ui::Link]>,
    from: Option<lapis_ui::Link>,
}

fn place(rect: Rect) -> Div {
    let bounds = rect.bounds();
    div()
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
}

/// How long a line of text is.
pub fn text_width(
    text: &SharedString,
    family: &'static str,
    weight: FontWeight,
    size: f32,
    window: &Window,
    cx: &App,
) -> f32 {
    let mut font = cx.theme().font();
    if !family.is_empty() {
        font.family = family.into();
    }
    font.weight = weight;
    let run = TextRun {
        len: text.len(),
        font,
        color: cx.theme().text,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .layout_line(text, px(size), &[run], None);
    line.width.as_f32()
}

impl Stage {
    pub fn new(
        style: PageStyle,
        page: WeakEntity<PlayerPage>,
        controls: Entity<Controls>,
        bakery: Entity<Bakery>,
        plan: Plan,
        cx: &mut Context<Self>,
    ) -> Self {
        let services = services(cx);
        let (playback, library, artwork, settings, thumbs) = (
            services.playback.clone(),
            services.library.clone(),
            services.artwork.clone(),
            services.settings.clone(),
            services.thumbs.clone(),
        );
        Self {
            _watching: [
                cx.observe(&playback, |_, _, cx| cx.notify()),
                cx.subscribe(&playback, |_, _, _: &Turned, cx| cx.notify()),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&artwork, |_, _, cx| cx.notify()),
                cx.observe(&settings, |_, _, cx| cx.notify()),
                cx.observe(&thumbs, |_, _, cx| cx.notify()),
                cx.observe(&controls, |_, _, cx| cx.notify()),
            ],
            style,
            page,
            controls,
            bakery,
            playback,
            plan,
            rearranged: None,
            comments: None,
            calendar: format::Calendar::now(),
            region: FloatRegion::new(),
        }
    }

    /// Says whether anything has changed.
    pub fn follow(&mut self, plan: Plan, comments: Option<u64>, is_seen: bool) -> bool {
        if (self.plan, self.comments) == (plan, comments) {
            return false;
        }
        if self.plan.lack.is_some() != plan.lack.is_some() {
            self.rearranged = is_seen.then(Instant::now);
        }
        (self.plan, self.comments) = (plan, comments);
        true
    }

    fn is_sounding(&self, cx: &App) -> bool {
        self.playback.read(cx).snapshot().state == PlayState::Playing
    }

    fn cover_scale(&self, window: &mut Window, cx: &mut App) -> f32 {
        let scale = if self.is_sounding(cx) { 1. } else { FALLEN };
        let policy = Transition::new(motion::paced(FALL)).easing(FALLING);
        gpui_base::transition("cover-scale", scale, policy, window, cx)
    }

    fn fit(&self, button: f32, icon: f32, skip: f32, cx: &App) -> Fit {
        let theme = cx.theme();
        let mut fit = Fit::bar("page", &self.region);
        (fit.button, fit.icon) = (px(button), px(icon));
        (fit.skip, fit.skip_icon) = (px(skip), px(22.));
        fit.color = Some(theme.ink(0.68));
        fit.skip_color = Some(theme.text);
        fit
    }

    /// The heart, the comments and everything else there is about the track.
    fn about_track(&self, now: &Now, fit: &Fit, cx: &mut Context<Self>) -> Div {
        let like = if now.is_episode() {
            now.thumb_button("page-like", cx).map(|thumb| {
                thumb
                    .size(fit.button)
                    .icon_size(fit.icon)
                    .into_any_element()
            })
        } else {
            now.like_button("page-like", cx).map(|like| {
                like.size(fit.button)
                    .icon_size(fit.icon)
                    .color(cx.theme().ink(0.68))
                    .into_any_element()
            })
        };
        let count = now::comments(self.comments);
        let is_on = self.plan.sheet == Some(Sheet::Comments);
        let theme = cx.theme();
        let (hover, clear, pressed) = (theme.hover, theme.text, theme.pressed);
        let ink = if is_on { theme.accent } else { theme.ink(0.68) };
        let page = self.page.clone();
        let comments = gpui_base::Button::new("page-comments")
            .flex_none()
            .h(fit.button)
            .min_w(fit.button)
            .px(px(if count.is_empty() { 0. } else { 9. }))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(5.))
            .rounded_full()
            .text_size(theme.text_small)
            .font_features(format::tabular())
            .text_color(ink)
            .hover(move |style| style.bg(hover).text_color(clear))
            .active(move |style| style.bg(pressed))
            .on_click(move |_, _, cx| {
                let _ = page.update(cx, |page, cx| page.toggle_sheet(Sheet::Comments, cx));
            })
            .child(Icon::new(IconName::MessageCircle).size(fit.icon).color(ink))
            .when(!count.is_empty(), |button| button.child(count));
        let more = DropdownMenu::new(
            fit.id("more"),
            fit.button("more-button", IconName::Ellipsis)
                .tooltip("更多"),
            track_menu::current,
        )
        .over(&self.region);
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .children(like)
            .child(tipped("page-comments-tip", "评论", comments))
            .child(more)
    }

    fn tools(&self, now: &Now, fit: &Fit, cx: &App) -> Div {
        let page = self.page.clone();
        let own = if now.is_episode() {
            controls::sleep_button(fit, cx).into_any_element()
        } else {
            controls::lyrics_button(fit, cx).into_any_element()
        };
        let is_on = self.plan.sheet == Some(Sheet::Queue);
        div()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(own)
            .child(controls::sound_button(fit))
            .child(controls::queue_button(fit, is_on, move |_, cx| {
                let _ = page.update(cx, |page, cx| page.toggle_sheet(Sheet::Queue, cx));
            }))
    }

    fn disc(&self, size: f32, ink: Hsla, cx: &App) -> PlayDisc {
        let playback = self.playback.read(cx);
        let state = match &playback.snapshot().state {
            PlayState::Loading => BarState::Loading,
            PlayState::Failed(_) => now::trouble(cx).map_or(BarState::Sounding, BarState::Failed),
            _ => BarState::Sounding,
        };
        let toggle = |_: &mut Window, cx: &mut App| services(cx).playback.read(cx).toggle(cx);
        PlayDisc::new(
            px(size),
            ink,
            Some(playback.is_playing()),
            state,
            toggle,
            cx,
        )
    }

    fn transport(&self, disc: PlayDisc, fit: &Fit, large: &Fit, cx: &App) -> Div {
        let controls = self.controls.read(cx);
        div()
            .flex()
            .items_center()
            .child(controls.mode(fit, cx))
            .child(controls.back(large, cx))
            .child(disc)
            .child(controls::forward(large, cx))
            .child(controls.volume(fit, cx))
    }

    fn seek(&self, now: &Now, cx: &App) -> SeekBar {
        let bar = SeekBar::new("page-seek", now.progress(cx), |to, _, cx| {
            transport::seek(to, cx);
        })
        .ink(cx.theme().text);
        match self.playback.read(cx).chapters().cloned() {
            Some(chapters) => bar.naming(move |at| chapters.name_at(at)),
            None => bar,
        }
    }

    /// How far it is, and how long the whole is.
    fn times(&self, now: &Now, cx: &App) -> [Div; 2] {
        let progress = now.progress(cx);
        let theme = cx.theme();
        [progress.at, progress.length].map(|time| {
            div()
                .flex_none()
                .text_size(theme.text_small)
                .font_features(format::tabular())
                .text_color(theme.ink(0.5))
                .child(format::clock(time))
        })
    }

    /// The album; the podcast is said already, so which episode it is.
    fn from(&self, now: &Now, cx: &App) -> Option<lapis_ui::Link> {
        if !now.is_episode() {
            return now.from.clone();
        }
        let episode = self.playback.read(cx).episode()?;
        Some(lapis_ui::Link::plain(now::issue(episode, &self.calendar)))
    }

    fn words(&self, now: &Now, window: &mut Window, cx: &mut App) -> Swapped<Words> {
        let words = Words {
            title: now.title.clone(),
            by: now.by.clone(),
            from: self.from(now, cx),
        };
        swap("page-words", &words, window, cx)
    }

    /// Who it is by and what it is from, or what is wrong with it.
    fn by(&self, words: &Words, cx: &App) -> Div {
        let ink = cx.theme().ink(0.68);
        let is_large = self.style == PageStyle::Cover;
        let line = div()
            .flex()
            .min_w_0()
            .max_w_full()
            .text_color(ink)
            .when(is_large, |line| {
                line.text_color(cx.theme().text)
                    .font_weight(FontWeight::SEMIBOLD)
            });
        if let Some(trouble) = now::trouble(cx) {
            return line.child(TroubleLine(trouble));
        }
        line.child(
            div()
                .min_w_0()
                .child(Links::new("page-by", words.by.clone())),
        )
        .children(words.from.clone().map(|from| {
            div()
                .flex()
                .min_w_0()
                .text_color(ink)
                .font_weight(FontWeight::NORMAL)
                .child(div().flex_none().px(px(5.)).opacity(0.6).child("·"))
                .child(
                    div()
                        .min_w_0()
                        .child(Links::new("page-from", [from].into())),
                )
        }))
    }

    fn cover(
        &self,
        id: &'static str,
        now: &Now,
        at: Rect,
        radius: Pixels,
        window: &mut Window,
        cx: &mut App,
    ) -> Div {
        // Always decoded for its full size, while it is drawn smaller.
        let scale = self.cover_scale(window, cx);
        let art = artwork::cover(&now.artwork, now.seed, px(at.width.round()), window, cx);
        let at = at.scaled(scale);
        let theme = cx.theme();
        place(at)
            .when(self.plan.is_away, |cover| cover.invisible())
            .rounded(radius)
            .bg(theme.ink(0.1))
            .shadow(theme.shadow_cover())
            .child(CoverSwap::new(id, art, px(at.width), radius))
    }

    // The three arrangements.

    fn split(&mut self, now: &Now, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let split = self.plan.geometry.split;
        let bare = self.plan.lack.is_some();
        let turned = self.rearranged.map_or(1., |since| {
            motion::since(since, REARRANGE, Easing::Linear, window, cx)
        });
        let done = REARRANGED.sample(turned);
        let (from, to) = if bare {
            (split.beside, split.alone)
        } else {
            (split.alone, split.beside)
        };
        // Rows that are arranged anew are gone for a moment on the way.
        let seen = match turned {
            part if part < 0.16 => 1. - part / 0.16,
            part if part < 0.4 => 0.,
            part => (part - 0.4) / 0.6,
        };
        let shows_new = turned >= 0.16;
        let column = if shows_new { to } else { from };
        let is_alone = bare == shows_new;
        // Only where it begins comes from the other arrangement: a row keeps
        // its own width.
        let slid = |pick: fn(&Column) -> Rect| {
            let way = pick(&from).toward(pick(&to), done);
            let own = pick(&column);
            let (x, _) = way.middle();
            Rect {
                x: x - own.width / 2.,
                y: way.y,
                ..own
            }
        };

        let appearance = cx.theme().appearance;
        let palette = now.palette(cx).unwrap_or(lapis_ui::Palette::NEUTRAL);
        let ink = Hsla::from(split_tone(&palette, appearance));
        let cover_place = from.cover.toward(to.cover, done);
        let bright = palette.luminance();
        let is_sounding = self.is_sounding(cx);
        let glow = gpui_base::transition(
            "glow",
            if is_sounding { 1. } else { 0.45 },
            Transition::new(motion::paced(Duration::from_millis(900))).easing(Easing::EaseOut),
            window,
            cx,
        );
        let glow = glow * (1. - 0.5 * bright) * if cx.theme().is_dark() { 0.85 } else { 0.6 };
        let shown = (self.bakery.clone()).update(cx, |bakery, cx| bakery.glow(window, cx));
        let glow = div()
            .absolute()
            .inset_0()
            .when(self.plan.is_away, |glow| glow.invisible())
            .opacity(glow)
            .children(shown.draw(
                |baked| -> Arc<RenderImage> { baked.glow.clone() },
                cover_place.scaled(1.48),
            ));
        let radius = cx.theme().radius_lg;
        // Asked for in the size it will have, not in all of those on the way.
        let cover = {
            let scale = self.cover_scale(window, cx);
            let side = to.cover.width.round();
            let art = artwork::cover(&now.artwork, now.seed, px(side), window, cx);
            let at = cover_place.scaled(scale);
            let theme = cx.theme();
            place(at)
                .when(self.plan.is_away, |cover| cover.invisible())
                .rounded(radius)
                .bg(theme.ink(0.1))
                .shadow(theme.shadow_cover())
                .child(CoverSwap::new("page-cover", art, px(at.width), radius))
        };

        let words = self.words(now, window, cx);
        let font = column.font;
        let name = div()
            .id("page-title")
            .w_full()
            .text_size(px(font))
            .font_weight(FontWeight(650.))
            .line_height(relative(1.3))
            .line_clamp(if is_alone { 1 } else { 2 })
            .text_ellipsis()
            .child(words.value.title.clone());
        let title = place(slid(|column| column.title))
            .flex()
            .flex_col()
            .justify_center()
            .when(is_alone, |title| title.items_center().text_center())
            .opacity(seen * words.opacity)
            .child(
                div()
                    .relative()
                    .top(words.below)
                    .w_full()
                    .flex()
                    .flex_col()
                    .when(is_alone, |title| title.items_center())
                    .child(tipped("page-title-tip", words.value.title.clone(), name))
                    .child(
                        self.by(&words.value, cx)
                            .mt(px(4.))
                            .h(px(22.))
                            .line_height(px(22.))
                            .text_size(px(font * 0.64)),
                    ),
            );

        let status = self.plan.lack.filter(|_| is_alone).map(|lack| {
            place(split.alone.status)
                .opacity(seen)
                .flex()
                .justify_center()
                .child(lack_chip(lack, cx))
        });
        let [elapsed, length] = self.times(now, cx);
        let mark = (!now.is_episode()).then(|| now.quality_mark(None, cx));
        let seek = place(slid(|column| column.seek))
            .opacity(seen)
            .child(self.seek(now, cx))
            .child(
                div()
                    .h(px(22.))
                    .flex()
                    .items_center()
                    .child(div().flex_1().flex().child(elapsed))
                    .children(mark)
                    .child(div().flex_1().flex().justify_end().child(length)),
            );
        let small = self.fit(34., 18., 38., cx);
        let modes = self.fit(38., 18., 46., cx);
        let transport = self
            .transport(self.disc(column.play, ink, cx), &modes, &modes, cx)
            .size_full()
            .justify_between();
        div()
            .child(glow)
            .child(cover)
            .children(status)
            .child(title)
            .child(seek)
            .child(
                place(slid(|column| column.transport))
                    .opacity(seen)
                    .child(self.region.measure())
                    .child(transport),
            )
            .child(
                place(slid(|column| column.track))
                    .opacity(seen)
                    .flex()
                    .items_center()
                    .child(self.about_track(now, &small, cx)),
            )
            .child(
                place(slid(|column| column.tools))
                    .opacity(seen)
                    .flex()
                    .items_center()
                    .justify_end()
                    .child(self.tools(now, &small, cx)),
            )
    }

    fn verses(&mut self, now: &Now, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let geometry = self.plan.geometry;
        let verses = geometry.verses;
        let bare = self.plan.lack.is_some();
        let policy = Transition::new(motion::paced(Duration::from_millis(360)))
            .easing(motion::EMPHASIZED_OUT);
        let alone = gpui_base::transition("alone", if bare { 1. } else { 0. }, policy, window, cx);
        let words = self.words(now, window, cx);
        let appearance = cx.theme().appearance;
        let palette = now.palette(cx).unwrap_or(lapis_ui::Palette::NEUTRAL);
        let ink = Hsla::from(lapis_ui::Tone::Base.apply(palette.main[0], appearance));
        let radius = cx.theme().radius_md;
        let small_cover = (alone < 1.)
            .then(|| self.cover("page-cover", now, verses.small_cover, radius, window, cx));
        let hero = (alone > 0.).then(|| self.hero(now, &words, window, cx));

        let theme = cx.theme();
        let dim = theme.ink(0.5);
        let page = self.page.clone();
        let small_cover = small_cover.map(|cover| {
            let close = div()
                .id("close-page")
                .size(px(verses.small_cover.width))
                .rounded(radius)
                .bg(black().opacity(0.42))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover("small-cover", |style| style.opacity(1.))
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    let _ = page.update(cx, PlayerPage::close);
                })
                .child(
                    Icon::new(IconName::ChevronDown)
                        .size(px(20.))
                        .color(white()),
                );
            cover
                .group("small-cover")
                .child(div().absolute().inset_0().child(tipped(
                    "small-cover-tip",
                    "收起播放页",
                    close,
                )))
        });
        let [elapsed, length] = self.times(now, cx);
        let small = self.fit(34., 18., 40., cx);
        let modes = self.fit(40., 19., 40., cx);
        let mark = (!now.is_episode()).then(|| now.quality_mark(None, cx));
        let title = div()
            .min_w_0()
            .pl(px(56. + 14.))
            .flex()
            .flex_col()
            .gap(px(3.))
            .relative()
            .top(words.below)
            .opacity((1. - alone) * words.opacity)
            .when(bare, |title| title.invisible())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div().min_w_0().child(tipped(
                            "page-title-tip",
                            words.value.title.clone(),
                            div()
                                .truncate()
                                .text_size(theme.text_emphasis)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(words.value.title.clone()),
                        )),
                    )
                    .children(mark),
            )
            .child(self.by(&words.value, cx));
        let bar = Rect::new(0., geometry.height - verses.bar, geometry.width, verses.bar);
        let disc = self.disc(54., ink, cx);
        let rule = div()
            .flex_none()
            .w(px(1.))
            .h(px(18.))
            .mx(px(6.))
            .bg(theme.ink(0.14));
        let bar = place(bar)
            .px(px(verses.edge))
            .flex()
            .flex_col()
            .child(self.region.measure())
            .child(
                div()
                    .flex_none()
                    .h(px(30.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .text_color(dim)
                    .child(elapsed.min_w(px(36.)))
                    .child(div().flex_1().child(self.seek(now, cx)))
                    .child(length.min_w(px(36.)).flex().justify_end()),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pb(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(div().flex_1().min_w_0().child(title))
                    .child(self.transport(disc, &modes, &modes, cx).gap(px(8.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .justify_end()
                            .child(self.about_track(now, &small, cx))
                            .child(rule)
                            .child(self.tools(now, &small, cx)),
                    ),
            );
        div()
            .children(hero.map(|hero| {
                div()
                    .absolute()
                    .inset_0()
                    .opacity(alone)
                    .when(!bare, |hero| hero.invisible())
                    .child(hero)
            }))
            .child(bar)
            .children(small_cover.map(|cover| {
                div()
                    .absolute()
                    .size_0()
                    .opacity(1. - alone)
                    .when(bare, |cover| cover.invisible())
                    .child(cover)
            }))
    }

    /// The cover and the names, large, where the lyrics would be.
    fn hero(
        &self,
        now: &Now,
        words: &Swapped<Words>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let geometry = self.plan.geometry;
        let em = geometry.verses.font;
        let at = geometry.hero();
        let radius = cx.theme().radius_lg;
        let cover = self.cover("page-hero", now, at, radius, window, cx);
        let theme = cx.theme();
        let left = at.right() + em * 0.95;
        let text = Rect::new(
            left,
            at.y,
            geometry.width - geometry.verses.edge - left,
            at.height,
        );
        let line = |size: f32| {
            div()
                .w_full()
                .min_w_0()
                .text_size(px(size))
                .line_height(relative(1.4))
        };
        let from = words.value.from.clone();
        div().child(cover).child(
            place(text)
                .flex()
                .flex_col()
                .justify_center()
                .opacity(words.opacity)
                .child(
                    div()
                        .w_full()
                        .font_family(DISPLAY)
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(em * 1.2))
                        .line_height(relative(1.16))
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(words.value.title.clone()),
                )
                .child(
                    line(em * 0.5)
                        .mt(px(em * 0.3))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.ink(0.68))
                        .child(match now::trouble(cx) {
                            Some(trouble) => TroubleLine(trouble).into_any_element(),
                            None => {
                                Links::new("hero-by", words.value.by.clone()).into_any_element()
                            }
                        }),
                )
                .children(from.map(|from| {
                    line(em * 0.4)
                        .mt(px(4.))
                        .text_color(theme.ink(0.5))
                        .child(Links::new("hero-from", [from].into()))
                }))
                .children(
                    self.plan
                        .lack
                        .map(|lack| div().mt(px(em * 0.9)).child(lack_stage(lack, cx))),
                ),
        )
    }

    /// Where the names go on a cover that fills the page, how large the title
    /// is, and whether there are lines for a long one.
    pub fn picture_words(&self, now: &Now, window: &Window, cx: &App) -> (Rect, f32) {
        let geometry = &self.plan.geometry;
        let edge = geometry.picture.edge;
        let left = edge + 22.;
        let bare = self.plan.lack.is_some();
        // Clear of the island, which stands beside it then.
        let beside = if bare { 64. } else { 0. };
        let room = geometry.free(if bare { 0. } else { 1. }) - left - 36. - beside;
        let size = geometry.picture.title;
        let width = text_width(&now.title, DISPLAY, FontWeight::BOLD, size, window, cx);
        let (size, lines) = if width > room {
            (size * 0.76, 2.)
        } else {
            (size, 1.)
        };
        let small = (geometry.picture.title * 0.34).max(15.);
        let from = (self.from(now, cx)).map_or_else(SharedString::default, |from| from.name);
        let by: SharedString = format!("{} · {from}", now.by_text()).into();
        let by = text_width(&by, "", FontWeight::MEDIUM, small, window, cx) + 50.;
        let height = lines * size * 1.16 + 10. + small * 1.5;
        let bottom = geometry.dock(1.).y - 26.;
        let width = if lines > 1. {
            room
        } else {
            width.max(by).min(room)
        };
        (Rect::new(left, bottom - height, width, height), size)
    }

    fn picture(&mut self, now: &Now, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let geometry = self.plan.geometry;
        let open = self.plan.open;
        let (at, size) = self.picture_words(now, window, cx);
        let words = self.words(now, window, cx);
        let palette = now.palette(cx).unwrap_or(lapis_ui::Palette::NEUTRAL);
        let appearance = cx.theme().appearance;
        let (glass, strength) = picture_glass(&palette, appearance);
        let glass = Glass::large(cx.theme().radius_xl).tinted(Hsla::from(glass).opacity(strength));
        let ink = Hsla::from(lapis_ui::Tone::Scrim.apply(palette.main[0], appearance));
        let small = (geometry.picture.title * 0.34).max(15.);
        let mark = (!now.is_episode()).then(|| now.quality_mark(None, cx));
        let room = geometry.free(if self.plan.lack.is_some() { 0. } else { 1. }) - at.x - 36.;
        let names = place(Rect { width: room, ..at })
            .flex()
            .flex_col()
            .opacity(words.opacity)
            .child(
                div()
                    .relative()
                    .top(words.below * 2.)
                    .w_full()
                    .child(tipped(
                        "page-title-tip",
                        words.value.title.clone(),
                        div()
                            .w_full()
                            .font_family(DISPLAY)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(size))
                            .line_height(relative(1.16))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(words.value.title.clone()),
                    ))
                    .child(
                        div()
                            .mt(px(10.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(small))
                            .line_height(relative(1.5))
                            .child(self.by(&words.value, cx))
                            .children(mark),
                    ),
            );
        let status = self.plan.lack.map(|lack| {
            div()
                .absolute()
                .left(px(at.x))
                .top(px(at.y - 14. - 32.))
                .max_w(px(room))
                .flex()
                .child(lack_chip(lack, cx))
        });
        let panel = geometry.picture.panel;
        let slid = (1. - open) * (panel.width + geometry.picture.edge + 36.);
        let panel = (open > 0.01).then(|| {
            place(Rect {
                x: panel.x + slid,
                ..panel
            })
            .opacity((open * 1.5 - 0.3).clamp(0., 1.))
            .child(glass.pane(cx))
        });
        let [elapsed, length] = self.times(now, cx);
        let fit = self.fit(34., 18., 40., cx);
        let disc = self.disc(46., ink, cx);
        let dock = place(geometry.dock(open))
            .occlude()
            .child(glass.pane(cx))
            .child(self.region.measure())
            .child(
                div()
                    .relative()
                    .size_full()
                    .px(px(16.))
                    .py(px(10.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .h(px(22.))
                            .px(px(6.))
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(elapsed.min_w(px(38.)).flex().justify_end())
                            .child(div().flex_1().child(self.seek(now, cx)))
                            .child(length.min_w(px(38.))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(div().flex_1().flex().child(self.about_track(now, &fit, cx)))
                            .child(self.transport(disc, &fit, &fit, cx).gap(px(6.)))
                            .child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .justify_end()
                                    .child(self.tools(now, &fit, cx)),
                            ),
                    ),
            );
        div()
            .children(status)
            .child(names)
            .children(panel)
            .child(dock)
    }
}

impl Render for Stage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stage: AnyElement = match Now::get(cx) {
            Some(now) => match self.style {
                PageStyle::Split => self.split(&now, window, cx),
                PageStyle::Lyrics => self.verses(&now, window, cx),
                PageStyle::Cover => self.picture(&now, window, cx),
            }
            .absolute()
            .inset_0()
            .into_any_element(),
            None => div().into_any_element(),
        };
        let theme = cx.theme();
        div()
            .size_full()
            .relative()
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(stage)
    }
}
