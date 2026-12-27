//! Rendering of the mini player card.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, BoxShadow, Context, Corners, Div, Effect, FontWeight, Hsla, IntoElement,
    LinearMask, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent,
    ObjectFit, Pixels, Render, RenderImage, Window, black, canvas, div, linear_color_stop,
    linear_gradient, mask_stop, point, prelude::*, px, white, with_effect,
};
use gpui_base::{Easing, Spring, Transition, spring, transition};
use lapis_model::PlayState;
use lapis_store::settings::MiniView;
use lapis_ui::{
    ActiveTheme, Appearance, BarButton, BarState, ContextMenu, CoverArt, CoverSwap, DropdownMenu,
    FadingEnd, FloatLayer, Icon, IconName, PlayDisc, SeekBar, SeekEdge, SeekLine, Theme, Tone,
    Toned, Trouble, Wording, metrics, motion, swapped, tipped, with_theme,
};

use super::{
    COME, GO, Mini, Said,
    frame::{FOOT, Frame, HEAD, LYRICS_TOP, Layout, ROOM, Shape, Size, Slot, Square},
    ground::{Paper, TURN},
    has_queue, menu,
};
use crate::app::keys::{self, Like, ToggleQueue};
use crate::data::artwork;
use crate::lyrics::{Metrics, lack_tag};
use crate::playing::{
    controls::{self, Fit},
    now::{self, Now},
    transport,
};
use crate::seams;
use crate::services::services;
use crate::text::{common, desktop, desktop_mini as text};

/// The old content fades out faster than the new content fades in.
const OUT: Duration = Duration::from_millis(200);
const IN: Duration = Duration::from_millis(360);
const LATE: Duration = Duration::from_millis(80);
/// From this width on, the strip has room for the title beside its buttons.
const WIDE: f32 = 470.;
/// How far the resize handles extend on either side of the card's edge.
const HOLD: f32 = 5.;
const CORNER: f32 = 14.;
/// Height of the seek line and the buttons on the cover.
const MORE: f32 = 87.;
/// Height of the title and artist on the cover, with the space below them.
const WORDS: f32 = 58.;

/// The state of the current track for one frame.
struct About {
    now: Option<Now>,
    title: Wording,
    by: Wording,
    trouble: Option<Trouble>,
    /// `None` if there is no current track.
    playing: Option<bool>,
    is_loading: bool,
}

impl About {
    fn get(cx: &App) -> Self {
        let now = Now::get(cx);
        let playback = services(cx).playback.read(cx);
        let is_there = playback.track().is_some();
        let (title, by) = match &now {
            Some(now) => (now.title.clone(), now.by_text()),
            None if is_there => ("".into(), "".into()),
            None => (
                desktop::nothing_playing().into(),
                text::choose_song().into(),
            ),
        };
        Self {
            title,
            by,
            trouble: now::trouble(cx),
            playing: is_there.then(|| playback.is_playing()),
            is_loading: playback.snapshot().state == PlayState::Loading,
            now,
        }
    }
}

/// Stops a mouse press on `child` from starting a drag of the card.
fn kept(child: impl IntoElement) -> Div {
    div()
        .flex_none()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(child)
}

fn shade(offset: f32, blur: f32, spread: f32, opacity: f32) -> BoxShadow {
    BoxShadow {
        color: black().opacity(opacity),
        offset: point(px(0.), px(offset)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }
}

impl Mini {
    /// The theme for a shape. On the cover, text is white in both themes.
    fn tone(&self, shape: Shape, cx: &App) -> Theme {
        match shape {
            Shape::Cover => cx.theme().on_picture(),
            Shape::Bar | Shape::Tall => cx.theme().on_artwork(),
        }
    }

    /// Fills its parent with the picture and crops what does not fit.
    fn picture(picture: &Arc<RenderImage>, radius: f32) -> impl IntoElement + use<> {
        let picture = picture.clone();
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let all = ObjectFit::Cover.get_bounds(bounds, picture.size(0));
                let corners = Corners::all(px(radius));
                // Painting only fails when there is no room left for the image.
                let _ = window.paint_image(bounds, all, corners, picture, 0, false);
            },
        )
        .absolute()
        .inset_0()
    }

    /// The blurred cover with a tint over it that depends on the theme.
    fn ground(&self, frame: &Frame, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let radius = frame.radius;
        let done = {
            let ground = self.ground.read(cx);
            ground.leaving().map(|(_, since)| since)
        };
        let done = done.map_or(1., |since| {
            motion::since(since, TURN, Easing::EaseOut, window, cx)
        });
        if done >= 1. {
            (self.ground).update(cx, |ground, cx| ground.forget(cx));
        }
        let ground = self.ground.read(cx);
        let appearance = cx.theme().appearance;
        let palette = match ground.leaving() {
            Some((before, _)) => before.palette.mix(ground.palette(), done),
            None => ground.palette(),
        };
        let light = palette.luminance();
        // Under white text, a light cover needs a stronger tint; under black
        // text, a dark one does.
        let strength = match appearance {
            Appearance::Dark => 0.5 + 0.28 * light,
            Appearance::Light => 0.8 - 0.22 * light,
        };
        let tint = Hsla::from(Tone::Scrim.apply(palette.vibrant, appearance));
        let layer = || div().absolute().inset_0();
        let paper = |paper: &Paper| Self::picture(&paper.ground, radius);
        layer()
            .rounded(px(radius))
            .bg(tint)
            .children(
                ground
                    .leaving()
                    .map(|(before, _)| layer().child(paper(before))),
            )
            .children(
                ground
                    .now()
                    .map(|now| layer().opacity(done).child(paper(now))),
            )
            .child(layer().rounded(px(radius)).bg(tint.opacity(strength)))
            .into_any_element()
    }

    /// The cover, which moves and scales when the card changes its shape.
    fn cover(
        &mut self,
        about: &About,
        square: Square,
        layout: Layout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let placement = self.placement.read(cx);
        let is_changing = placement.morph.is_some();
        // Request the cover at its final size, not at every size in between.
        let full = placement.frame.cover.side;
        let wanted = match placement.morph {
            Some(morph) => morph.from.cover.side.max(full),
            None if placement.is_stretched() && self.picture > 0. => self.picture,
            None => full,
        };
        self.picture = wanted;
        let art = match &about.now {
            Some(now) => artwork::cover(&now.artwork, now.seed, px(wanted), window, cx),
            None if about.playing.is_some() => CoverArt::Loading,
            None => CoverArt::Seed(0),
        };
        let rests = layout.is_large && about.playing == Some(false);
        let calm = Spring::new(motion::paced(Duration::from_millis(700))).with_damping(0.8);
        let scale = spring("mini-rest", if rests { 0.93 } else { 1. }, calm, window, cx);
        let Square {
            left,
            top,
            side,
            radius,
        } = square;
        let small = side * scale;
        let inset = metrics::centering(px(side), px(small), window);
        let is_small = layout.shape != Shape::Cover && !layout.is_large;
        let shadow = match layout.shape {
            Shape::Cover => Vec::new(),
            _ if layout.is_large => vec![shade(22., 44., -18., 0.6)],
            _ => vec![shade(8., 20., -8., 0.5)],
        };
        let cover = div()
            .absolute()
            .left(px(left) + inset)
            .top(px(top) + inset)
            .size(px(small))
            .rounded(px(radius))
            .shadow(shadow)
            .child(CoverSwap::new("mini-cover", art, px(small), px(radius)));
        // No button during the animation, because it would move away from under
        // the pointer.
        if !is_small || is_changing {
            return cover.into_any_element();
        }
        let open = div()
            .id("mini-open")
            .group("mini-open")
            .size(px(small))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.go_to_main(window, cx)))
            .child(
                div()
                    .size_full()
                    .rounded(px(radius))
                    .bg(black().opacity(0.46))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(0.)
                    .group_hover("mini-open", |style| style.opacity(1.))
                    .child(Icon::new(IconName::Maximize).size(px(17.)).color(white())),
            );
        cover
            .child(
                kept(tipped("mini-open-tip", text::to_main(), open))
                    .absolute()
                    .inset_0(),
            )
            .into_any_element()
    }

    // --------------------------------------------------------------- parts

    /// The title, with the artist or the playback error below it.
    fn words(
        &self,
        about: &About,
        size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = cx.theme();
        let (small, quiet, bad) = (theme.text_small, theme.text_secondary, theme.danger);
        let second = match &about.trouble {
            Some(trouble) => (trouble.text.clone().into(), Some(trouble.icon)),
            None => (about.by.clone(), None),
        };
        let value = (about.title.clone(), second);
        swapped(
            "mini-words",
            &value,
            window,
            cx,
            move |(title, (by, icon))| {
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .max_w_full()
                            .truncate()
                            .text_size(size)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .max_w_full()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(small)
                            .text_color(quiet)
                            .children(icon.map(|icon| Icon::new(icon).size(px(13.)).color(bad)))
                            .child(div().min_w_0().truncate().child(by)),
                    )
            },
        )
    }

    fn retry(&self, about: &About, height: f32, cx: &App) -> Option<Div> {
        let retry = about.trouble.as_ref()?.retry.clone();
        let theme = cx.theme();
        let (ground, hover) = (theme.ink(0.12), theme.ink(0.18));
        let button = div()
            .id("mini-retry")
            .h(px(height))
            .px(px(12.))
            .flex()
            .items_center()
            .rounded_full()
            .cursor_pointer()
            .bg(ground)
            .hover(move |style| style.bg(hover))
            .text_size(theme.text_small)
            .font_weight(FontWeight::MEDIUM)
            .on_click(move |_, window, cx| retry(window, cx))
            .child(common::retry());
        Some(kept(button))
    }

    fn play(&self, id: &'static str, about: &About, size: f32, icon: f32, cx: &App) -> Div {
        let theme = cx.theme();
        // The disc has the light color of the text, so the icon on it uses a
        // dark tone of the cover.
        let ink = if theme.is_dark() {
            Tone::Base
                .apply(self.ground.read(cx).palette().vibrant, Appearance::Dark)
                .into()
        } else {
            white()
        };
        let state = match &about.trouble {
            Some(trouble) => BarState::Failed(trouble.clone()),
            None if about.is_loading => BarState::Loading,
            None => BarState::Sounding,
        };
        let toggle = |_: &mut Window, cx: &mut App| services(cx).playback.read(cx).toggle(cx);
        let button = PlayDisc::new(px(size), ink, about.playing, state, toggle, cx);
        kept(
            div()
                .id(id)
                .rounded_full()
                .shadow(vec![shade(6., 16., -8., 0.5)])
                .child(button.icon_size(px(icon))),
        )
    }

    fn like(&self, id: &'static str, about: &About, size: f32, icon: f32, cx: &App) -> Div {
        let now = about.now.as_ref();
        let heart = now.and_then(|now| now.like_button(id, cx));
        let heart = heart.map(|heart| heart.size(px(size)).icon_size(px(icon)));
        let thumb = now.and_then(|now| now.thumb_button(id, cx));
        let thumb = thumb.map(|thumb| thumb.size(px(size)).icon_size(px(icon)));
        kept(div().size(px(size)).children(heart).children(thumb))
    }

    fn sizes(&self, id: &'static str, button: BarButton, cx: &Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        kept(DropdownMenu::new(id, button, move |_, cx| {
            menu::sizes(&this, cx)
        }))
    }

    fn close_button(&self, id: &'static str, size: f32, cx: &Context<Self>) -> Div {
        let this = cx.entity().downgrade();
        kept(
            BarButton::new(id, IconName::X)
                .size(px(size))
                .icon_size(px(15.))
                .tooltip(common::close())
                .act(move |window, cx| {
                    let _ = this.update(cx, |this, cx| this.close(window, cx));
                    None
                }),
        )
    }

    fn seek_bar(&self, id: &'static str, now: &Now, cx: &App) -> SeekBar {
        let bar = SeekBar::new(id, now.progress(cx), |to, _, cx| transport::seek(to, cx));
        bar.ink(cx.theme().text)
    }

    /// The playback buttons, spread over the full width.
    fn transport(
        &self,
        place: &'static str,
        first: AnyElement,
        about: &About,
        cx: &mut Context<Self>,
    ) -> Div {
        let fit = Fit {
            icon: px(17.),
            skip: px(40.),
            skip_icon: px(21.),
            ..Fit::bar(place, &self.row)
        };
        let controls = self.controls.read(cx);
        let is_idle = about.playing.is_none();
        div()
            .relative()
            .flex()
            .items_center()
            .justify_between()
            .child(self.row.measure())
            .child(kept(first))
            .child(still(is_idle, controls.back(&fit, cx)))
            .child(self.play("mini-play", about, 48., 22., cx))
            .child(still(is_idle, controls::forward(&fit, cx)))
            .child(kept(controls.volume(&fit)))
    }

    // --------------------------------------------------------------- shapes

    fn strip(
        &mut self,
        about: &About,
        (width, _): Size,
        awake: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let is_wide = width >= WIDE;
        let fit = Fit {
            button: px(30.),
            icon: px(17.),
            skip: px(34.),
            skip_icon: px(19.),
            ..Fit::bar("mini-strip", &self.whole)
        };
        let is_idle = about.playing.is_none();
        let words = self.words(about, cx.theme().text_body, window, cx);
        let rest = div()
            .absolute()
            .inset_0()
            .pl(px(64.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                words
                    .flex_1()
                    .when(is_wide, |words| words.mr(px(250. * awake))),
            )
            .when(!is_wide, |rest| rest.opacity(1. - awake))
            .children(
                self.retry(about, 28., cx)
                    .filter(|_| awake < 1.)
                    .map(|retry| retry.opacity(1. - awake)),
            )
            .children((awake < 1.).then(|| {
                self.play("mini-rest-play", about, 36., 17., cx)
                    .opacity(1. - awake)
            }));
        let rule = div()
            .flex_none()
            .w(px(1.))
            .h(px(16.))
            .bg(cx.theme().ink(0.16));
        let sizes = BarButton::new("strip-sizes-button", IconName::PictureInPicture)
            .size(px(30.))
            .icon_size(px(15.))
            .tooltip(text::resize());
        let buttons = (awake > 0.).then(|| {
            let controls = self.controls.read(cx);
            let row = div()
                .absolute()
                .top_0()
                .bottom_0()
                .right(px(10.))
                .flex()
                .items_center()
                .justify_between()
                .opacity(awake)
                .child(self.like("strip-like", about, 30., 17., cx))
                .child(still(is_idle, controls.back(&fit, cx)))
                .child(self.play("strip-play", about, 36., 17., cx))
                .child(still(is_idle, controls::forward(&fit, cx)))
                .child(kept(controls.volume(&fit)))
                .child(rule)
                .child(self.sizes("strip-sizes", sizes, cx))
                .child(self.close_button("strip-close", 30., cx));
            if is_wide {
                row.w(px(290.))
            } else {
                row.left(px(60.))
            }
        });
        let edge = about.now.as_ref().map(|now| {
            let bar = self.seek_bar("strip-seek", now, cx);
            SeekEdge::new(bar, px(Shape::Bar.radius()))
        });
        div()
            .size_full()
            .relative()
            .children((is_wide || awake < 1.).then_some(rest))
            .children(buttons)
            .children(edge)
    }

    fn on_cover(
        &mut self,
        about: &About,
        (width, height): Size,
        awake: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // Where the fog starts, as a fraction of the height. On a small card
        // the text reaches further up, so the fog has to start higher.
        let is_awake = self.is_awake(window, cx);
        let has_failed = about.trouble.is_some();
        let from = match (is_awake, has_failed) {
            (true, _) => 0.18,
            (false, true) => 0.38,
            (false, false) => 0.58,
        };
        let words = WORDS + MORE * f32::from(is_awake) + 36. * f32::from(has_failed);
        let from = (1. - words / height - 0.22).clamp(0., from);
        let rise = Transition::new(motion::paced(Duration::from_millis(300)))
            .easing(motion::EMPHASIZED_OUT);
        let from = transition("mini-fog", from, rise.clone(), window, cx);
        let ground = self.ground.read(cx);
        let depth = 0.5 + 0.3 * ground.palette().luminance();
        let mask = LinearMask::new(
            point(px(0.), px(0.)),
            point(px(0.), px(height)),
            &[mask_stop(from, 0.), mask_stop(from + 0.26, 1.)],
        );
        let radius = Shape::Cover.radius();
        // Rises together with the fog, to keep the text readable.
        let dark = linear_gradient(
            180.,
            linear_color_stop(black().opacity(0.), (0.75 * from - 0.135).max(0.)),
            linear_color_stop(black().opacity(depth), 0.7 * from + 0.374),
        );
        let fog = ground.now().map(|paper| {
            let fog = div()
                .size_full()
                .child(Self::picture(&paper.fog, 0.))
                .child(div().absolute().inset_0().bg(dark));
            with_effect(
                div().absolute().inset_0().child(fog),
                Effect::new().mask(mask).clip(Corners::all(px(radius))),
            )
        });
        let words = self.words(about, cx.theme().text_emphasis, window, cx);
        let risen = transition("mini-more", f32::from(is_awake), rise, window, cx);
        let more = (risen > 0.).then(|| {
            let first = self.like("cover-like", about, 32., 18., cx);
            let transport = self.transport("mini-cover", first.into_any_element(), about, cx);
            let line = about.now.as_ref().map(|now| {
                SeekLine::new(self.seek_bar("cover-seek", now, cx)).ink(cx.theme().text_tertiary)
            });
            div()
                .h(px(MORE * risen))
                .overflow_hidden()
                .mx(px(-8.))
                .px(px(8.))
                .opacity(awake)
                .child(div().mt(px(10.)).h(px(16.)).children(line))
                .child(transport.mt(px(8.)).mx(px(-6.)))
        });
        let low = div()
            .absolute()
            .left(px(18.))
            .right(px(18.))
            .bottom(px(14.))
            .flex()
            .flex_col()
            .child(words)
            .children(
                self.retry(about, 28., cx)
                    .map(|it| it.mt(px(8.)).self_start()),
            )
            .children(more);
        div()
            .relative()
            .w(px(width))
            .h(px(height))
            .children(fog)
            .child(low)
    }

    /// Shows where the current track is playing from.
    fn source(&self, awake: f32, cx: &App) -> Div {
        let queue = &services(cx).playback.read(cx).snapshot().queue;
        let theme = cx.theme();
        let line = div()
            .absolute()
            .left(px(18.))
            .right(px(18. + 118. * awake))
            .top_0()
            .h(px(44.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(theme.text_small)
            .text_color(theme.text_tertiary)
            .whitespace_nowrap()
            .overflow_hidden();
        if queue.is_from_line() {
            return line.child(common::from_queue());
        }
        match now::source(queue, cx) {
            Some(("", name)) => line.child(name),
            Some((kind, name)) => line.child(common::from_kind(kind)).child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(name),
            ),
            None => line,
        }
    }

    fn lyrics(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let metrics = Metrics {
            size: (width * 0.056).clamp(16., 24.),
            pad: 8.,
            gutter: 12.,
            left: 18.,
            right: 16.,
            widest: f32::INFINITY,
            top: 6.,
            zone: 38.,
            anchor: 0.3,
        };
        self.verses
            .update(cx, |verses, _| verses.set_metrics(metrics));
        div()
            .size_full()
            // Double-clicking a lyric line must not open the main window.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.is_quiet = true),
            )
            .child(self.verses.clone())
            .child(
                kept(self.island.clone())
                    .absolute()
                    .right(px(14.))
                    .bottom(px(4.)),
            )
            .into_any_element()
    }

    fn tall(
        &mut self,
        about: &About,
        layout: Layout,
        (width, height): Size,
        awake: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let Square { top, side, .. } = Frame::new(layout, (width, height)).cover;
        let is_large = layout.is_large;
        let below = top + side;
        let on_queue = Self::seen(self.view, cx) == MiniView::Queue;
        let words = self.words(about, px(if is_large { 16. } else { 14. }), window, cx);
        let head = div()
            .absolute()
            .flex()
            .flex_col()
            .map(|head| {
                if is_large {
                    head.left(px(56.))
                        .right(px(56.))
                        .top(px(below + 14.))
                        .items_center()
                        .text_center()
                } else {
                    head.left(px(84.))
                        .right(px(84.))
                        .top(px(HEAD))
                        .h(px(56.))
                        .justify_center()
                        .items_start()
                }
            })
            .child(words.w_full().when(is_large, |words| words.items_center()))
            .children(
                self.retry(about, if is_large { 28. } else { 22. }, cx)
                    .map(|it| it.mt(px(if is_large { 10. } else { 4. }))),
            );
        let queue = has_queue(cx).then(|| {
            let fit = Fit {
                icon: px(18.),
                ..Fit::bar("mini-tall", &self.row)
            };
            let this = cx.entity().downgrade();
            let button = controls::queue_button(&fit, on_queue, move |window, cx| {
                let _ = this.update(cx, |this, cx| {
                    let next = if on_queue {
                        MiniView::Lyrics
                    } else {
                        MiniView::Queue
                    };
                    this.choose(next, window, cx);
                });
            });
            kept(button.tooltip(if on_queue {
                text::back_to_lyrics()
            } else {
                common::queue()
            }))
        });
        let side_buttons = div()
            .absolute()
            .flex()
            .map(|row| {
                if is_large {
                    row.left(px(14.))
                        .right(px(14.))
                        .top(px(below + 18.))
                        .justify_between()
                } else {
                    row.right(px(12.)).top(px(60.))
                }
            })
            .child(self.like("tall-like", about, 32., 18., cx))
            .children(queue);
        let lack = services(cx).lyrics.read(cx).lack();
        // An error message with a retry button takes priority over the tag.
        let tag = lack.filter(|_| is_large && about.trouble.is_none());
        let tag = tag.map(|lack| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(below + 70.))
                .flex()
                .justify_center()
                .child(lack_tag(lack, cx))
        });
        let middle = (!is_large).then(|| {
            let queued = transition(
                "mini-queue",
                f32::from(on_queue),
                motion::fade(),
                window,
                cx,
            );
            let area = |opacity: f32| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(LYRICS_TOP))
                    .bottom(px(FOOT))
                    .opacity(opacity)
            };
            div()
                .absolute()
                .inset_0()
                .children((queued < 1.).then(|| area(1. - queued).child(self.lyrics(width, cx))))
                .children((queued > 0.).then(|| {
                    let list = FadingEnd::new(px(28.), self.queue.clone());
                    area(queued).child(kept(list).size_full())
                }))
        });
        let mode = {
            let fit = Fit {
                icon: px(17.),
                ..Fit::bar("mini-tall", &self.row)
            };
            let mode = self.controls.read(cx).mode(&fit, cx);
            still(about.playing.is_none(), mode).into_any_element()
        };
        let line = about.now.as_ref().map(|now| {
            SeekLine::new(self.seek_bar("tall-seek", now, cx)).ink(cx.theme().text_tertiary)
        });
        let foot = div()
            .absolute()
            .left(px(18.))
            .right(px(18.))
            .bottom_0()
            .h(px(112.))
            .pt(px(14.))
            .child(div().h(px(16.)).children(line))
            .child(
                self.transport("mini-tall", mode, about, cx)
                    .mt(px(14.))
                    .mx(px(-6.)),
            );
        div()
            .relative()
            .w(px(width))
            .h(px(height))
            .child(self.source(awake, cx))
            .child(head)
            .child(side_buttons)
            .children(tag)
            .children(middle)
            .child(foot)
    }

    /// The buttons for the main window, the size, the menu and closing.
    fn window_buttons(&self, shape: Shape, awake: f32, cx: &mut Context<Self>) -> Option<Div> {
        if shape == Shape::Bar || awake <= 0. {
            return None;
        }
        let button = |id: &'static str, icon: IconName, tip: &'static str| {
            BarButton::new(id, icon)
                .size(px(28.))
                .icon_size(px(15.))
                .tooltip(tip)
        };
        let this = cx.entity().downgrade();
        let of_menu = this.clone();
        let main =
            button("top-main", IconName::Maximize, text::to_main()).act(move |window, cx| {
                let _ = this.update(cx, |this, cx| this.go_to_main(window, cx));
                None
            });
        let more = DropdownMenu::new(
            "top-menu",
            button("top-menu-button", IconName::Ellipsis, common::more()),
            move |_, cx| menu::all(&of_menu, cx),
        );
        let sizes = button(
            "top-sizes-button",
            IconName::PictureInPicture,
            text::resize(),
        );
        Some(
            div()
                .absolute()
                .top(px(6.))
                .right(px(8.))
                .p(px(2.))
                .flex()
                .gap(px(2.))
                .rounded_full()
                .opacity(awake)
                .when(shape == Shape::Cover, |row| row.bg(black().opacity(0.42)))
                .child(kept(main))
                .child(self.sizes("top-sizes", sizes, cx))
                .child(kept(more))
                .child(self.close_button("top-close", 28., cx)),
        )
    }

    /// The message about the last action, along the lower edge.
    fn said(&mut self, shape: Shape, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let Said {
            icon,
            text,
            since,
            is_over,
        } = self.said.as_ref()?;
        let part = motion::since(*since, OUT, Easing::EaseOut, window, cx);
        let (icon, text, is_over) = (*icon, text.clone(), *is_over);
        if is_over && part >= 1. {
            self.said = None;
            return None;
        }
        let shown = if is_over { 1. - part } else { part };
        let theme = cx.theme();
        let line = div()
            .max_w_full()
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded_full()
            .bg(theme.floating)
            .border_1()
            .border_color(theme.border_strong)
            .shadow(theme.shadow_raised())
            .text_size(theme.text_small)
            .text_color(theme.text)
            .child(Icon::new(icon).size(px(14.)).color(theme.text_secondary))
            .child(div().min_w_0().truncate().child(text));
        Some(
            div()
                .absolute()
                .left(px(10.))
                .right(px(10.))
                .bottom(px(if shape == Shape::Bar { 14. } else { 12. }))
                .flex()
                .justify_center()
                .opacity(shown)
                .child(line),
        )
    }

    // --------------------------------------------------------------- the card

    /// The content of the card, laid out at a fixed size so that it does not
    /// move while the card is being resized around it.
    fn layer(
        &mut self,
        about: &About,
        layout: Layout,
        size: Size,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut theme = self.tone(layout.shape, cx);
        let awake = transition(
            "mini-awake",
            f32::from(self.is_awake(window, cx)),
            motion::fade(),
            window,
            cx,
        );
        // The elements already read theme colors while they are being built.
        let (content, buttons) = with_theme(&mut theme, cx, |cx| {
            let content = match layout.shape {
                Shape::Bar => self.strip(about, size, awake, window, cx),
                Shape::Cover => self.on_cover(about, size, awake, window, cx),
                Shape::Tall => self.tall(about, layout, size, awake, window, cx),
            };
            (content, self.window_buttons(layout.shape, awake, cx))
        });
        let content = div()
            .size_full()
            .text_color(theme.text)
            .child(content)
            .children(buttons);
        Toned::new(theme, content).into_any_element()
    }

    /// The card in one of the corners of the window. It can be drawn twice; only
    /// the visible one handles pointer events.
    fn card(
        &mut self,
        about: &About,
        frame: Frame,
        slot: Slot,
        is_seen: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let placement = self.placement.read(cx);
        let (layout, full) = (placement.layout, placement.frame.size);
        let since = placement
            .morph
            .map(|morph| (morph.since, morph.before, morph.from.size));
        let ground = self.ground(&frame, window, cx);
        let cover = self.cover(about, frame.cover, layout, window, cx);
        let gone = since.map_or(1., |(since, ..)| {
            motion::since(since, OUT, Easing::EaseIn, window, cx)
        });
        let there = since.map_or(1., |(since, ..)| {
            let part = motion::since(since, IN + LATE, Easing::Linear, window, cx);
            let late = LATE.as_secs_f32() / (IN + LATE).as_secs_f32();
            motion::EMPHASIZED_OUT.sample(((part - late) / (1. - late)).max(0.))
        });
        let hung = |id: Layout, size: Size, opacity: f32, child: AnyElement| {
            let number = id.shape as usize * 2 + usize::from(id.is_large);
            div()
                .id(("mini-layer", number))
                .absolute()
                .w(px(size.0))
                .h(px(size.1))
                .map(|it| {
                    if slot.right {
                        it.right_0()
                    } else {
                        it.left_0()
                    }
                })
                .map(|it| {
                    if slot.bottom {
                        it.bottom_0()
                    } else {
                        it.top_0()
                    }
                })
                .opacity(opacity)
                .child(child)
        };
        let mut layers = Vec::new();
        if let Some((_, before, size)) = since.filter(|_| gone < 1.) {
            let old = window.with_global_id(("mini-old", 0_usize).into(), |_, window| {
                self.layer(about, before, size, window, cx)
            });
            layers.push(hung(before, size, 1. - gone, old));
        }
        let new = self.layer(about, layout, full, window, cx);
        layers.push(hung(layout, full, there, new));
        let said = self.said(layout.shape, window, cx);

        let is_dark = cx.theme().is_dark() || layout.shape == Shape::Cover;
        let line = if is_dark {
            white().opacity(0.12)
        } else {
            black().opacity(0.08)
        };
        // Has to fade out within `frame::MARGIN`, where the window ends. A shadow
        // reaches about three times its blur radius.
        let shadow = if cx.theme().is_dark() {
            vec![shade(8., 14., -4., 0.5), shade(2., 6., 0., 0.18)]
        } else {
            vec![shade(8., 14., -4., 0.34), shade(2., 5., 0., 0.1)]
        };
        let (left, top) = slot.card(frame.size);
        let radius = px(frame.radius);
        let inside = div()
            .absolute()
            .inset_0()
            .overflow_hidden()
            .rounded(radius)
            .child(ground)
            .child(cover)
            .children(layers)
            .children(said)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .border_1()
                    .border_color(line),
            );
        let card = div()
            .id(if is_seen { "mini-card" } else { "mini-second" })
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(frame.size.0))
            .h(px(frame.size.1))
            .rounded(radius)
            .shadow(shadow)
            .child(inside);
        if !is_seen {
            return card.into_any_element();
        }
        let this = cx.entity().downgrade();
        let card = card
            .child(self.whole.measure())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.grab(event.position, event.click_count, window, cx);
                }),
            )
            .children(self.edges(cx));
        let menu = ContextMenu::new("mini-menu", div().size_full().relative().child(card), {
            move |_, cx| menu::all(&this, cx)
        });
        menu.into_any_element()
    }

    /// The resize handles around the card.
    fn edges(&self, cx: &Context<Self>) -> Vec<Div> {
        use super::Edges;
        let edges = |left: bool, top: bool, right: bool, bottom: bool| Edges {
            left,
            top,
            right,
            bottom,
        };
        let sides = [
            edges(true, false, false, false),
            edges(false, false, true, false),
        ];
        let rest = [
            edges(false, true, false, false),
            edges(false, false, false, true),
            edges(true, true, false, false),
            edges(false, true, true, false),
            edges(true, false, false, true),
            edges(false, false, true, true),
        ];
        let is_bar = self.placement.read(cx).layout.shape == Shape::Bar;
        let rest = (!is_bar).then_some(rest);
        sides
            .into_iter()
            .chain(rest.into_iter().flatten())
            .map(|held| {
                let is_corner = (held.left || held.right) && (held.top || held.bottom);
                let thick = px(if is_corner { CORNER } else { 2. * HOLD });
                let out = px(-HOLD);
                div()
                    .absolute()
                    .map(|it| match (held.left, held.right) {
                        (true, _) => it.left(out).w(thick),
                        (_, true) => it.right(out).w(thick),
                        _ => it.left(px(CORNER)).right(px(CORNER)),
                    })
                    .map(|it| match (held.top, held.bottom) {
                        (true, _) => it.top(out).h(thick),
                        (_, true) => it.bottom(out).h(thick),
                        _ => it.top(px(CORNER)).bottom(px(CORNER)),
                    })
                    .cursor(held.cursor())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let scale = window.scale_factor();
                            this.placement
                                .update(cx, |it, cx| it.stretch(held, event.position, scale, cx));
                        }),
                    )
            })
            .collect()
    }

    /// Handles pointer movement before the elements on the card do, and the
    /// release of the left button after them.
    fn watch(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let this = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                // Layout is done at this point, so the open popups have bounds.
                let _ = this.update(cx, |this, cx| {
                    let (open, scale) = (this.room.taken(), window.scale_factor());
                    (this.placement).update(cx, |it, cx| it.limit(open, scale, cx));
                });
                let (moved, left) = (this.clone(), this.clone());
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase.capture() {
                        let _ = moved.update(cx, |this, cx| this.pointer_moved(event, window, cx));
                    }
                });
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase.capture() {
                        let _ = left.update(cx, |this, cx| this.set_over(false, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    if phase.bubble() && event.button == MouseButton::Left {
                        let _ = this.update(cx, |this, cx| this.button_up(event, window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    /// Redraws when the progress along the edge has advanced by a pixel.
    fn tick(&mut self, about: &About, window: &Window, cx: &mut Context<Self>) {
        self.ticking = gpui::Task::ready(());
        let placement = self.placement.read(cx);
        let is_bar = placement.layout.shape == Shape::Bar;
        let Some(now) = about.now.as_ref().filter(|_| is_bar) else {
            return;
        };
        let progress = now.progress(cx);
        let length = progress.length.as_secs_f32();
        if progress.speed <= 0. || length <= 0. {
            return;
        }
        let pixels = placement.frame.size.0 * window.scale_factor() / length;
        let at = progress.at.as_secs_f32() * pixels;
        let rest = (1. - at.fract()) / (pixels * progress.speed);
        // Slower progress is covered by the playback updates every second.
        if rest < 1. {
            let rest = Duration::from_secs_f32(rest.max(0.1));
            self.ticking = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(rest).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            });
        }
    }

    /// Shows the result as a message, because the like button may be hidden.
    fn give_heart(&mut self, cx: &mut Context<Self>) {
        let Some(now) = Now::get(cx) else {
            return;
        };
        if let Some(said) = now::like(&now, cx) {
            let icon = if now.is_episode() {
                IconName::ThumbsUp
            } else {
                IconName::Heart
            };
            self.say(icon, said, cx);
        }
    }
}

/// Disables a button while there is no current track.
fn still(is_idle: bool, button: impl IntoElement) -> Div {
    let button = kept(button);
    if is_idle {
        button
            .relative()
            .opacity(0.35)
            .child(div().absolute().inset_0().occlude())
    } else {
        button
    }
}

impl Render for Mini {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        seams::count_frame(window, cx);
        if (self.placement).update(cx, |placement, cx| placement.moves(IN + LATE, cx)) {
            window.request_animation_frame();
        }
        let about = About::get(cx);
        self.tick(&about, window, cx);
        let placement = self.placement.read(cx);
        self.room
            .set_area(placement.on_screen(window.scale_factor()));
        let ((frame, slot), second) = (placement.current(cx), placement.second);
        let second = second.map(|slot| self.card(&about, frame, slot, false, window, cx));
        let card = self.card(&about, frame, slot, true, window, cx);
        // The card scales up as it opens, and only fades out as it closes.
        let come = self.came.map_or(0., |since| {
            motion::since(since, COME, motion::EMPHASIZED_OUT, window, cx)
        });
        let gone = self.going.as_ref().map_or(0., |&(since, _)| {
            motion::since(since, GO, Easing::EaseIn, window, cx)
        });
        let whole = div().absolute().inset_0().child(card);
        let whole = if come < 1. || gone > 0. {
            let (left, top) = slot.card(frame.size);
            let middle = point(px(left + frame.size.0 / 2.), px(top + frame.size.1 / 2.));
            let effect = Effect::new()
                .opacity(come * (1. - gone))
                .scale(0.94 + 0.06 * come)
                .origin(middle.x, middle.y);
            with_effect(whole, effect).into_any_element()
        } else {
            whole.into_any_element()
        };
        let theme = cx.theme();
        transport::on_keys(div())
            .id("mini")
            .relative()
            .w(px(ROOM.0))
            .h(px(ROOM.1))
            .track_focus(&self.focus)
            .key_context(keys::SHELL)
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .on_action(cx.listener(|this, _: &Like, _, cx| this.give_heart(cx)))
            .on_action(cx.listener(|this, _: &ToggleQueue, window, cx| {
                let next = match this.view {
                    MiniView::Queue => MiniView::Lyrics,
                    _ => MiniView::Queue,
                };
                this.choose(next, window, cx);
            }))
            .children(second)
            .child(whole)
            .child(FloatLayer::new().within(&self.room))
            .child(self.watch(cx))
    }
}
