//! What is behind each style of the full page. Every one is a view of its own:
//! they move all the time, and nothing else has to be drawn for that.

use std::{
    f32::consts::TAU,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Corners, Effect, Entity, IntoElement,
    LinearMask, Pixels, Render, RenderImage, Subscription, Task, Window, canvas, div, mask_stop,
    point, prelude::*, px, with_effect,
};
use gpui_base::Easing;
use lapis_model::{Artwork, PlayState};
use lapis_store::settings::{Backdrop, PageStyle};
use lapis_ui::{
    ActiveTheme, Appearance, Coast, Cover, CoverArt, Flow, FlowStyle, Palette, Rgb, Scrim, Tone,
    motion,
};

use super::{
    bake::{Baked, STRIP_WIDTH},
    geometry::{Geometry, Rect, STRIP},
};
use crate::{
    artwork,
    now::Now,
    playback::{Playback, Turned},
    services::services,
};

const CROSS: Duration = Duration::from_millis(1400);
const PICTURE_CROSS: Duration = Duration::from_millis(760);
/// What drifts is so blurred, and so slow, that more pictures would look the
/// same.
const DRIFT_FRAME: Duration = Duration::from_millis(33);

/// The pictures made of the cover, and those of the one before for as long as
/// they fade.
pub struct Bakery {
    of: Option<(Artwork, u64)>,
    now: Option<Arc<Baked>>,
    before: Option<Arc<Baked>>,
    changed: Option<Instant>,
    baking: Task<()>,
}

impl Bakery {
    pub fn new() -> Self {
        Self {
            of: None,
            now: None,
            before: None,
            changed: None,
            baking: Task::ready(()),
        }
    }

    /// Has them made for what plays. Nothing is done while no page shows them.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let Some(now) = Now::get(cx) else {
            return;
        };
        let of = (now.artwork, now.seed);
        if self.of.as_ref() == Some(&of) {
            return;
        }
        let file = artwork::file(&of.0, 300, cx);
        let palette = Palette::from_seed(of.1);
        self.of = Some(of);
        let baked = cx.background_spawn(async move {
            let made = file.await.ok().and_then(|file| Baked::of_file(&file));
            made.or_else(|| Baked::of_palette(&palette))
        });
        self.baking = cx.spawn(async move |this, cx| {
            let baked = baked.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
                let old = std::mem::replace(&mut this.before, this.now.take());
                this.now = baked;
                this.changed = this.before.is_some().then(Instant::now);
                forget(old, cx);
                cx.notify();
            });
        });
    }

    /// The two with how much of the new one is seen, after `length` all of it.
    fn shown(&self, length: Duration, window: &mut Window, cx: &mut App) -> Shown {
        let done = self.changed.map_or(1., |changed| {
            motion::since(changed, length, Easing::EaseOut, window, cx)
        });
        Shown {
            now: self.now.clone(),
            before: self.before.clone().filter(|_| done < 1.),
            done,
        }
    }

    pub fn glow(&self, window: &mut Window, cx: &mut App) -> Shown {
        self.shown(CROSS, window, cx)
    }
}

fn forget(baked: Option<Arc<Baked>>, cx: &mut App) {
    // Whoever still draws it in this frame has it in there already.
    for image in baked.iter().flat_map(|baked| baked.images()) {
        cx.drop_image(image.clone(), None);
    }
}

pub struct Shown {
    now: Option<Arc<Baked>>,
    before: Option<Arc<Baked>>,
    done: f32,
}

impl Shown {
    /// One of the pictures, the old one under the new one.
    pub fn draw(
        &self,
        pick: impl Fn(&Baked) -> Arc<RenderImage>,
        place: Rect,
    ) -> impl Iterator<Item = AnyElement> {
        let before = self.before.as_ref().map(|baked| (pick(baked), 1.));
        // Over nothing it comes at its own strength.
        let now = self.now.as_ref().map(|baked| (pick(baked), self.done));
        before
            .into_iter()
            .chain(now)
            .map(move |(image, opacity)| picture(image, place).opacity(opacity).into_any_element())
    }
}

/// An image stretched over a place in the parent.
fn picture(image: Arc<RenderImage>, place: Rect) -> gpui::Div {
    let bounds = place.bounds();
    let drawn = canvas(
        |_, _, _| {},
        move |at: Bounds<Pixels>, _, window, _| {
            let drawn = window.paint_image(at, at, Corners::default(), image, 0, false);
            if let Err(error) = drawn {
                log::warn!("a picture could not be drawn: {error}");
            }
        },
    );
    div()
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .child(drawn.size_full())
}

fn is_playing(playback: &Playback) -> bool {
    playback.snapshot().state == PlayState::Playing
}

/// There and back again through three places, slower near each.
fn sway(time: f32, period: f32, places: [(f32, f32); 3]) -> (f32, f32) {
    let way = (time / period).rem_euclid(2.);
    let way = if way > 1. { 2. - way } else { way } * 2.;
    let (from, to, part) = if way < 1. {
        (places[0], places[1], way)
    } else {
        (places[1], places[2], way - 1.)
    };
    let part = Easing::EaseInOut.sample(part);
    (
        from.0 + (to.0 - from.0) * part,
        from.1 + (to.1 - from.1) * part,
    )
}

/// The cover, blurred beyond recognition and drifting.
pub struct SplitGround {
    bakery: Entity<Bakery>,
    playback: Entity<Playback>,
    size: (f32, f32),
    clock: Coast,
    /// The colours over it, on their way to those of the next cover.
    palette: Fade<Palette>,
    ticking: Option<Task<()>>,
    _watching: [Subscription; 3],
}

/// Something that turns into something else.
struct Fade<T> {
    from: T,
    to: T,
    since: Option<Instant>,
}

impl Fade<Palette> {
    fn new(palette: Palette) -> Self {
        Self {
            from: palette,
            to: palette,
            since: None,
        }
    }

    fn follow(&mut self, wanted: Option<Palette>, window: &mut Window, cx: &mut App) -> Palette {
        const LENGTH: Duration = Duration::from_millis(900);
        let done = self.since.map_or(1., |since| {
            motion::since(since, LENGTH, Easing::EaseOut, window, cx)
        });
        let shown = self.from.mix(self.to, done);
        if let Some(wanted) = wanted.filter(|wanted| *wanted != self.to) {
            *self = Self {
                from: shown,
                to: wanted,
                since: Some(Instant::now()),
            };
            window.request_animation_frame();
        }
        shown
    }
}

fn palette_now(cx: &App) -> Option<Palette> {
    Now::get(cx)?.palette(cx)
}

macro_rules! watching {
    ($playback:expr, $bakery:expr, $cx:expr) => {
        [
            $cx.subscribe($playback, |_, _, _: &Turned, cx| cx.notify()),
            $cx.observe($bakery, |_, _, cx| cx.notify()),
            // The colours come with the picture.
            $cx.observe(&services($cx).artwork.clone(), |_, _, cx| cx.notify()),
        ]
    };
}

impl SplitGround {
    pub fn new(bakery: Entity<Bakery>, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        Self {
            _watching: watching!(&playback, &bakery, cx),
            bakery,
            playback,
            size: (0., 0.),
            clock: Coast::new(17., 3., false),
            palette: Fade::new(palette_now(cx).unwrap_or(Palette::NEUTRAL)),
            ticking: None,
        }
    }

    pub fn set_size(&mut self, width: f32, height: f32) {
        self.size = (width, height);
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticking.get_or_insert_with(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DRIFT_FRAME).await;
                let _ = this.update(cx, |this, cx| {
                    this.ticking = None;
                    cx.notify();
                });
            })
        });
    }
}

/// The colour of the window under the page, which the play button takes.
pub fn split_tone(palette: &Palette, appearance: Appearance) -> Rgb {
    match appearance {
        Appearance::Dark => palette.main[1].mix(Rgb([0.03, 0.03, 0.05]), 0.2),
        Appearance::Light => palette.vibrant.mix(Rgb([0.98, 0.98, 0.99]), 0.8),
    }
}

impl Render for SplitGround {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let runs = is_playing(self.playback.read(cx)) && !cx.reduce_motion();
        self.clock.run(runs);
        if !self.clock.is_still() {
            self.tick(cx);
        }
        let palette = self.palette.follow(palette_now(cx), window, cx);
        let bakery = self.bakery.clone();
        let shown = bakery.update(cx, |bakery, cx| bakery.shown(CROSS, window, cx));

        let (width, height) = self.size;
        let time = self.clock.time();
        let large = Rect::new(-0.25 * width, -0.25 * height, 1.5 * width, 1.5 * height);
        let moved = |(x, y): (f32, f32)| Rect {
            x: large.x + large.width * x / 100.,
            y: large.y + large.height * y / 100.,
            ..large
        };
        let first = moved(sway(time, 52., [(-7., -5.), (6., 2.), (-1., 7.)]));
        let second = moved(sway(time + 31., 71., [(8., 6.), (-6., -3.), (3., -8.)]));
        let breath = 0.525 - 0.175 * (time * std::f32::consts::PI / 23.).cos();

        let appearance = cx.theme().appearance;
        let bright = palette.luminance();
        let (scrim, strength) = match appearance {
            Appearance::Dark => (
                palette.main[1].mix(Rgb([0.024, 0.024, 0.04]), 0.6),
                0.48 + 0.38 * bright,
            ),
            Appearance::Light => (
                palette.vibrant.mix(Rgb([0.98, 0.98, 0.99]), 0.9),
                0.56 + 0.34 * (1. - bright),
            ),
        };
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .bg(gpui::Hsla::from(split_tone(&palette, appearance)))
            .children(shown.draw(|baked| baked.drifts[0].clone(), first))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(breath)
                    .children(shown.draw(|baked| baked.drifts[1].clone(), second)),
            )
            .child(Scrim::new(scrim, strength).grain(0.035))
    }
}

/// The colours of the cover, flowing.
pub struct VersesGround {
    playback: Entity<Playback>,
    palette: Palette,
    bar: f32,
    _watching: [Subscription; 3],
}

impl VersesGround {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        let settings = services(cx).settings.clone();
        Self {
            _watching: watching!(&playback, &settings, cx),
            playback,
            palette: palette_now(cx).unwrap_or(Palette::NEUTRAL),
            bar: 0.,
        }
    }

    pub fn set_bar(&mut self, bar: f32) {
        self.bar = bar;
    }
}

impl Render for VersesGround {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(palette) = palette_now(cx) {
            self.palette = palette;
        }
        let style = match services(cx).settings.read(cx).now_playing.backdrop {
            Backdrop::Clouds => FlowStyle::Clouds,
            Backdrop::Mesh => FlowStyle::Mesh,
        };
        let moving = is_playing(self.playback.read(cx));
        div()
            .size_full()
            .relative()
            .child(Flow::new(self.palette, style, moving).bands(px(STRIP), px(self.bar + 20.)))
    }
}

/// While the cover travels to or from its place behind the page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drive {
    pub place: Rect,
    /// How much of the picture is seen, and of what lies over it.
    pub picture: f32,
    pub over: f32,
    /// How softly the blurred part ends above and below, as a share of it.
    pub feather: f32,
}

/// The cover as high as the window, going on blurred at its sides.
pub struct PictureGround {
    bakery: Entity<Bakery>,
    playback: Entity<Playback>,
    geometry: Geometry,
    /// How much of the glass with the lyrics is there.
    open: f32,
    /// Where the title is, for the shade behind it.
    title: Rect,
    drive: Option<Drive>,
    clock: Coast,
    palette: Fade<Palette>,
    /// The sharp one, and the one before.
    art: (CoverArt, CoverArt),
    turned: Option<Instant>,
    _watching: [Subscription; 3],
}

impl PictureGround {
    pub fn new(bakery: Entity<Bakery>, geometry: Geometry, cx: &mut Context<Self>) -> Self {
        let playback = services(cx).playback.clone();
        Self {
            _watching: watching!(&playback, &bakery, cx),
            bakery,
            playback,
            geometry,
            open: 1.,
            title: Rect::default(),
            drive: None,
            clock: Coast::new(7., 4., false),
            palette: Fade::new(palette_now(cx).unwrap_or(Palette::NEUTRAL)),
            art: Default::default(),
            turned: None,
        }
    }

    pub fn set(
        &mut self,
        geometry: Geometry,
        open: f32,
        title: Rect,
        drive: Option<Drive>,
    ) -> bool {
        let is_new =
            (self.geometry, self.open, self.title, self.drive) != (geometry, open, title, drive);
        (self.geometry, self.open, self.title, self.drive) = (geometry, open, title, drive);
        is_new
    }

    /// Where the cover is at this moment, closer and farther by turns.
    pub fn place(&self) -> Rect {
        let time = self.clock.time();
        let wave = |period: f32, from: f32| (time * TAU / period + from).sin();
        let height = self.geometry.height;
        let side = height * (1.05 + 0.02 * wave(41., 0.));
        let x = self.geometry.free(self.open) / 2. + height * 0.014 * wave(57., 1.3);
        let y = height / 2. + height * 0.009 * wave(49., 0.);
        Rect::new(x - side / 2., y - side / 2., side, side)
    }
}

/// How much the colours of a cover are against text in the theme's colour.
fn risk(palette: &Palette, appearance: Appearance) -> f32 {
    let smooth = |from: f32, to: f32, at: f32| {
        let part = ((at - from) / (to - from)).clamp(0., 1.);
        part * part * (3. - 2. * part)
    };
    let against = |color: Rgb| match appearance {
        Appearance::Dark => smooth(0.42, 0.85, color.luminance()),
        Appearance::Light => smooth(0.5, 0.15, color.luminance()),
    };
    let sum = palette.colors.iter();
    sum.map(|(color, share)| share * against(*color)).sum()
}

/// The glass on the page: its colour, and how much of that lies on it.
pub fn picture_glass(palette: &Palette, appearance: Appearance) -> (Rgb, f32) {
    let risk = risk(palette, appearance);
    let (least, most) = match appearance {
        Appearance::Dark => (0.44, 0.84),
        Appearance::Light => (0.54, 0.86),
    };
    let color = Tone::Pane.apply(palette.main[0], appearance);
    (color, (least + 0.5 * risk).min(most))
}

impl Render for PictureGround {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let playing = is_playing(self.playback.read(cx));
        self.clock.run(playing && !cx.reduce_motion());
        if !self.clock.is_still() {
            window.request_animation_frame();
        }
        let palette = self.palette.follow(palette_now(cx), window, cx);
        let bakery = self.bakery.clone();
        let strips = bakery.update(cx, |bakery, cx| bakery.shown(PICTURE_CROSS, window, cx));

        let geometry = self.geometry;
        let height = geometry.height;
        if let Some(now) = Now::get(cx) {
            let art = artwork::cover(&now.artwork, now.seed, px(height * 1.06), window, cx);
            let is_new = match (&art, &self.art.0) {
                (CoverArt::Loading, _) => false,
                (CoverArt::Seed(one), CoverArt::Seed(other)) => one != other,
                (CoverArt::Picture(one), CoverArt::Picture(other)) => !Arc::ptr_eq(one, other),
                _ => true,
            };
            if is_new {
                self.art.1 = std::mem::replace(&mut self.art.0, art);
                self.turned = Some(Instant::now());
            }
        }
        let come = self.turned.map_or(1., |turned| {
            motion::since(turned, PICTURE_CROSS, motion::EMPHASIZED_OUT, window, cx)
        });
        // The new one settles from a little closer.
        let close = self.turned.map_or(0., |turned| {
            let done = motion::since(turned, CROSS, Easing::Linear, window, cx);
            0.05 * (1. - done).powi(3)
        });
        let paused = gpui_base::transition(
            "veil",
            if playing { 0. } else { 1. },
            gpui_base::Transition::new(motion::paced(Duration::from_millis(900)))
                .easing(motion::EMPHASIZED_OUT),
            window,
            cx,
        );

        let drive = self.drive;
        let place = match drive {
            Some(drive) => drive.place,
            None => self.place().scaled(1. + close),
        };
        let (x, _) = place.middle();
        let wide = place.width * STRIP_WIDTH;
        let band = Rect::new(x - wide / 2., place.y, wide, place.height);
        let dark = cx.theme().is_dark();
        let strip = move |baked: &Baked| baked.strips[usize::from(!dark)].clone();
        let feather = drive.map_or(0., |drive| drive.feather);
        let strips: Vec<_> = strips.draw(strip, band).collect();
        let strips = div().absolute().inset_0().children(strips);
        let strips = if feather > 0.002 {
            let mask = LinearMask::new(
                point(px(0.), px(place.y)),
                point(px(0.), px(place.bottom())),
                &[
                    mask_stop(0., 0.),
                    mask_stop(feather, 1.),
                    mask_stop(1. - feather, 1.),
                    mask_stop(1., 0.),
                ],
            );
            with_effect(strips, Effect::new().mask(mask)).into_any_element()
        } else {
            strips.into_any_element()
        };

        // The layer is always as large, and the effect moves and scales it: a
        // picture alone would jump from pixel to pixel.
        let sharp = |art: CoverArt, opacity: f32| {
            let (x, y) = place.middle();
            let left = ((geometry.width - height) / 2.).round();
            let ends = |at: f32| point(px(at), px(0.));
            let mask = LinearMask::new(
                ends(0.),
                ends(height),
                &[
                    mask_stop(0., 0.),
                    mask_stop(0.11, 1.),
                    mask_stop(0.89, 1.),
                    mask_stop(1., 0.),
                ],
            );
            let effect = Effect::new()
                .scale(place.width / height)
                .translate(point(px(x - left - height / 2.), px(y - height / 2.)))
                .mask(mask)
                .opacity(opacity);
            div()
                .absolute()
                .left(px(left))
                .top_0()
                .size(px(height))
                .child(with_effect(
                    div()
                        .size_full()
                        .child(Cover::new(art, px(height)).radius(px(0.))),
                    effect,
                ))
        };
        let is_there = !matches!(self.art.0, CoverArt::Loading);
        let had_one = !matches!(self.art.1, CoverArt::Loading);
        let before = (come < 1. && had_one).then(|| sharp(self.art.1.clone(), 1.));
        let now = is_there.then(|| sharp(self.art.0.clone(), come));

        let appearance = cx.theme().appearance;
        let risk = risk(&palette, appearance);
        let shade = |least: f32, by: f32, most: f32| (least + by * risk).min(most);
        let below = shade(0.5, 0.75, 0.9);
        let mut scrim = Scrim::new(
            Tone::Scrim.apply(palette.main[0], appearance),
            0.38 * paused,
        )
        .top(px(132.), shade(0.3, 0.5, 0.66))
        .bottom([(px(height * 0.64), below), (px(height * 0.34), below)])
        .grain(0.05);
        if self.title.width > 0. {
            scrim = scrim.around(self.title.bounds(), shade(0.3, 1.2, 0.8));
        }
        let (seen, over) = drive.map_or((1., 1.), |drive| (drive.picture, drive.over));
        div()
            .size_full()
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(seen)
                    .child(strips)
                    .children(before)
                    .children(now),
            )
            .child(div().absolute().inset_0().opacity(over).child(scrim))
    }
}

/// The three of them.
pub struct Grounds {
    pub bakery: Entity<Bakery>,
    pub split: Entity<SplitGround>,
    pub verses: Entity<VersesGround>,
    pub picture: Entity<PictureGround>,
}

impl Grounds {
    pub fn new(geometry: Geometry, cx: &mut App) -> Self {
        let bakery = cx.new(|_| Bakery::new());
        Self {
            split: cx.new(|cx| SplitGround::new(bakery.clone(), cx)),
            verses: cx.new(VersesGround::new),
            picture: cx.new(|cx| PictureGround::new(bakery.clone(), geometry, cx)),
            bakery,
        }
    }

    pub fn view(&self, style: PageStyle) -> gpui::AnyView {
        match style {
            PageStyle::Split => self.split.clone().into(),
            PageStyle::Lyrics => self.verses.clone().into(),
            PageStyle::Cover => self.picture.clone().into(),
        }
    }
}
