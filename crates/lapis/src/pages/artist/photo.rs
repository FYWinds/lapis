//! The photo behind the top of an artist's page. It melts into the page to the
//! left, downwards and where the words stand, and gives way to the buttons of
//! the window. All of that is worked out once for a size, away from the
//! interface; while the size changes the last one is stretched.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Context, Hsla, ImageFrame, ImageSource, IntoElement, ObjectFit, Pixels,
    RenderImage, Rgba, Task, Window, div, img, prelude::*,
};
use gpui_base::Easing;
use image::imageops::{self, FilterType};
use image::{Rgba as Pixel, RgbaImage};
use lapis_model::{Artwork, Error, ErrorKind};
use lapis_ui::motion;

use crate::data::artwork;

/// No photo is drawn larger, so no more of it is kept.
const WIDEST: u32 = 2_000;
/// How long a size has to stay before the photo is made anew for it.
const SETTLED: Duration = Duration::from_millis(140);
const COME: Duration = Duration::from_millis(320);
/// Where the middle of what is shown of a tall photo is: faces are in the
/// upper half.
const FACE: f32 = 0.32;

/// What decides how the photo looks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub width: Pixels,
    pub height: Pixels,
    /// The name reaches far into it.
    pub is_wide: bool,
    /// A panel beside the page ends it in the middle of the window.
    pub is_cut: bool,
    pub is_dark: bool,
    /// The colour of the window.
    pub ground: Hsla,
}

pub struct Photo {
    /// As large as it is ever needed.
    source: Option<Arc<RgbaImage>>,
    drawn: Option<(Shape, Arc<RenderImage>)>,
    /// What it is being made for.
    making: Option<(Shape, Task<()>)>,
    came: Option<Instant>,
    _loading: Task<()>,
}

impl Photo {
    pub fn new(photo: &Artwork, cx: &mut Context<Self>) -> Self {
        let file = artwork::whole(photo, cx);
        let loading = cx.spawn(async move |this, cx| {
            let source = cx.background_spawn(async move {
                let nonsense = |_| Error::new(ErrorKind::Protocol, "not a picture");
                let photo = image::load_from_memory(&file.await?).map_err(nonsense)?;
                let photo = if photo.width() > WIDEST {
                    photo.resize(WIDEST, u32::MAX, FilterType::Triangle)
                } else {
                    photo
                };
                Ok::<_, Error>(Arc::new(photo.into_rgba8()))
            });
            match source.await {
                Ok(source) => {
                    let _ = this.update(cx, |this, cx| {
                        this.source = Some(source);
                        cx.notify();
                    });
                }
                Err(error) => log::debug!("the photo of an artist: {error}"),
            }
        });
        cx.on_release(|this, cx| {
            if let Some((_, picture)) = this.drawn.take() {
                cx.drop_image(picture, None);
            }
        })
        .detach();
        Self {
            source: None,
            drawn: None,
            making: None,
            came: None,
            _loading: loading,
        }
    }

    /// Has it made for this shape, if it is not.
    fn make(&mut self, shape: Shape, scale: f32, cx: &mut Context<Self>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        let is_for = |other: Option<Shape>| other == Some(shape);
        if is_for(self.making.as_ref().map(|it| it.0))
            || (self.making.is_none() && is_for(self.drawn.as_ref().map(|it| it.0)))
        {
            return;
        }
        let is_first = self.drawn.is_none();
        let task = cx.spawn(async move |this, cx| {
            if !is_first {
                cx.background_executor().timer(SETTLED).await;
            }
            let picture = cx.background_spawn(async move { melt(&source, shape, scale) });
            let picture = picture.await;
            let _ = this.update(cx, |this, cx| {
                // This one, which must not be dropped while it runs.
                if let Some((_, task)) = this.making.take() {
                    task.detach();
                }
                this.came.get_or_insert_with(Instant::now);
                if let Some(picture) = picture
                    && let Some((_, old)) = this.drawn.replace((shape, picture))
                {
                    cx.drop_image(old, None);
                }
                cx.notify();
            });
        });
        self.making = Some((shape, task));
    }

    /// As far as it is there.
    pub fn draw(
        &mut self,
        shape: Shape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        // Made in the size it is drawn in, or its pixels would be mixed.
        let shape = Shape {
            width: window.box_length(shape.width),
            height: window.box_length(shape.height),
            ..shape
        };
        self.make(shape, window.scale_factor(), cx);
        let (_, picture) = self.drawn.as_ref()?;
        let shown = self.came.map_or(1., |at| {
            motion::since(at, COME, Easing::EaseOut, window, cx)
        });
        Some(
            div().w(shape.width).h(shape.height).opacity(shown).child(
                img(ImageSource::Render(picture.clone()))
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            ),
        )
    }
}

/// How much is left at a place, from what is left at a few of them.
fn ramp(at: f32, stops: &[(f32, f32)]) -> f32 {
    let mut before = stops[0];
    for &stop in stops {
        if at <= stop.0 {
            let run = stop.0 - before.0;
            let part = if run > 0. { (at - before.0) / run } else { 1. };
            return before.1 + (stop.1 - before.1) * part;
        }
        before = stop;
    }
    before.1
}

// Eased by hand: one sees where a straight ramp begins.
const FROM_LEFT: [(f32, f32); 5] = [(0., 0.), (0.14, 0.08), (0.32, 0.36), (0.5, 0.8), (0.66, 1.)];
const BETWEEN: [(f32, f32); 7] = [
    (0., 0.),
    (0.14, 0.08),
    (0.3, 0.36),
    (0.46, 0.8),
    (0.6, 1.),
    (0.78, 1.),
    (1., 0.),
];
const FROM_BELOW: [(f32, f32); 4] = [(0., 0.), (0.12, 0.12), (0.4, 0.75), (0.58, 1.)];
const AROUND_WORDS: [(f32, f32); 4] = [(0.55, 0.08), (0.7, 0.24), (0.87, 0.62), (1.06, 1.)];
const AROUND_LONG_WORDS: [(f32, f32); 4] = [(0.62, 0.08), (0.75, 0.24), (0.9, 0.62), (1.08, 1.)];
const AT_BUTTONS: [(f32, f32); 5] = [(0.3, 1.), (0.42, 0.8), (0.6, 0.42), (0.8, 0.12), (1., 0.)];
/// The corner with the buttons of the window.
const BUTTONS: (f32, f32) = (600., 210.);

/// The part of the photo that is shown, melted into the page.
fn melt(source: &RgbaImage, shape: Shape, scale: f32) -> Option<Arc<RenderImage>> {
    let pixels = |length: Pixels| (length.as_f32() * scale).round().max(1.) as u32;
    let (width, height) = (pixels(shape.width), pixels(shape.height));
    let mut picture = fill(source, width, height);
    let ground = Rgba::from(shape.ground);
    let ground = [ground.r, ground.g, ground.b].map(|value| value * 255.);
    let corner = (!shape.is_cut).then(|| blurred_corner(&picture, scale));

    // A white photo must not glare in the dark, nor a black one tear a hole
    // into a light page, which shows sooner.
    let opacity = if shape.is_dark { 0.95 } else { 0.82 };
    let across: &[(f32, f32)] = if shape.is_cut { &BETWEEN } else { &FROM_LEFT };
    let (words, (reach, rise)): (&[(f32, f32)], _) = if shape.is_wide {
        (&AROUND_LONG_WORDS, (1.18, 0.82))
    } else {
        (&AROUND_WORDS, (0.8, 0.76))
    };
    let (w, h) = (width as f32, height as f32);
    let columns: Vec<f32> = (0..width)
        .map(|x| ramp((x as f32 + 0.5) / w, across))
        .collect();
    for (y, row) in picture.enumerate_rows_mut() {
        let from_below = (h - y as f32 - 0.5) / h;
        let down = ramp(from_below, &FROM_BELOW) * opacity;
        let veil = 0.4 * (1. - (y as f32 / scale) / 140.).max(0.);
        for (x, y, Pixel(pixel)) in row {
            let along = (x as f32 + 0.5) / w;
            let mut color = [pixel[0], pixel[1], pixel[2]].map(f32::from);
            let mut toward = |to: [f32; 3], part: f32| {
                for (value, to) in color.iter_mut().zip(to) {
                    *value += (to - *value) * part;
                }
            };
            if veil > 0. {
                toward(ground, veil);
            }
            if let Some(corner) = &corner {
                let from_right = (w - x as f32) / scale / BUTTONS.0;
                let from_top = y as f32 / scale / BUTTONS.1;
                let part = ramp(from_right.hypot(from_top), &AT_BUTTONS);
                if part > 0. {
                    let soft = corner.at(w - x as f32, y as f32);
                    let quiet = [0, 1, 2].map(|at| soft[at] * 0.2 + ground[at] * 0.8);
                    toward(quiet, part);
                }
            }
            let around = ramp((along / reach).hypot(from_below / rise), words);
            // Between two steps of opacity some pixels take the next one, or
            // one would see where each step begins.
            let grain = ((x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77)) >> 24) as f32;
            let left = 255. * columns[x as usize] * down * around + grain / 256.;
            // The window takes blue first.
            *pixel = [color[2] as u8, color[1] as u8, color[0] as u8, left as u8];
        }
    }
    let frame = ImageFrame::from_bgra(width, height, picture.into_raw(), Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// So much of a photo that it fills the room, with the face in it.
fn fill(source: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    let (from_w, from_h) = (source.width() as f32, source.height() as f32);
    let scale = (width as f32 / from_w).max(height as f32 / from_h);
    let (part_w, part_h) = (width as f32 / scale, height as f32 / scale);
    let x = (from_w - part_w) / 2.;
    let y = (from_h - part_h) * FACE;
    let part = imageops::crop_imm(
        source,
        x.max(0.) as u32,
        y.max(0.) as u32,
        (part_w as u32).max(1),
        (part_h as u32).max(1),
    );
    imageops::resize(&*part, width, height, FilterType::CatmullRom)
}

/// The corner at the window's buttons, out of focus. It is kept much smaller
/// than it is drawn, which one cannot see.
struct Soft {
    picture: RgbaImage,
    /// How many pixels of the photo one of these stands for.
    step: f32,
}

fn blurred_corner(picture: &RgbaImage, scale: f32) -> Soft {
    let step = 8. * scale;
    // More than the corner, so its edge knows what is beyond.
    let width = ((BUTTONS.0 + 60.) * scale).min(picture.width() as f32) as u32;
    let height = ((BUTTONS.1 + 60.) * scale).min(picture.height() as f32) as u32;
    let corner = imageops::crop_imm(picture, picture.width() - width, 0, width, height);
    let small = |length: u32| ((length as f32 / step) as u32).max(1);
    let small = imageops::resize(&*corner, small(width), small(height), FilterType::Triangle);
    Soft {
        picture: imageops::blur(&small, 2.),
        step,
    }
}

impl Soft {
    /// The colour so far from the right edge and from the top.
    fn at(&self, from_right: f32, from_top: f32) -> [f32; 3] {
        let (width, height) = (self.picture.width(), self.picture.height());
        let x = (width as f32 - from_right / self.step - 0.5).clamp(0., width as f32 - 1.);
        let y = (from_top / self.step - 0.5).clamp(0., height as f32 - 1.);
        let (left, top) = (x as u32, y as u32);
        let (right, below) = ((left + 1).min(width - 1), (top + 1).min(height - 1));
        let (over_x, over_y) = (x.fract(), y.fract());
        let pixel = |x, y| self.picture.get_pixel(x, y).0;
        let (a, b) = (pixel(left, top), pixel(right, top));
        let (c, d) = (pixel(left, below), pixel(right, below));
        [0, 1, 2].map(|at| {
            let mix = |one: u8, other: u8, part: f32| {
                f32::from(one) + (f32::from(other) - f32::from(one)) * part
            };
            let (upper, lower) = (mix(a[at], b[at], over_x), mix(c[at], d[at], over_x));
            upper + (lower - upper) * over_y
        })
    }
}

/// How much of the width of a page a photo takes.
pub fn width(page: Pixels) -> Pixels {
    (page * 0.7).min(gpui::px(920.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ramp_goes_through_its_stops_and_stays_at_its_ends() {
        let stops = [(0.2, 0.), (0.4, 0.5), (0.8, 1.)];
        assert_eq!(ramp(0.1, &stops), 0.);
        assert_eq!(ramp(0.4, &stops), 0.5);
        assert!((ramp(0.6, &stops) - 0.75).abs() < 1e-6);
        assert_eq!(ramp(2., &stops), 1.);
    }

    #[test]
    fn a_photo_melts_away_where_the_words_are_and_stays_beside_them() {
        let source = RgbaImage::from_pixel(300, 200, Pixel([250, 250, 250, 255]));
        let shape = Shape {
            width: gpui::px(200.),
            height: gpui::px(100.),
            is_wide: false,
            is_cut: false,
            is_dark: true,
            ground: gpui::black(),
        };
        let picture = melt(&source, shape, 1.).expect("it is a picture");
        let bytes = picture.as_bytes(0).expect("it has a frame");
        let left = |x: usize, y: usize| bytes[(y * 200 + x) * 4 + 3];
        assert!(left(0, 99) <= 1 && left(0, 0) <= 1);
        assert!(left(150, 10) > 230);
        assert!(left(20, 90) < 20);
    }
}
