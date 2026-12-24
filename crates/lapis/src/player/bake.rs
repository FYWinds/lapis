//! Blurred images made from a cover for the backgrounds of the full page. They
//! are created once and only moved or scaled afterwards.

use std::sync::Arc;

use gpui::RenderImage;
use image::{
    Rgba, RgbaImage,
    imageops::{self, FilterType},
};
use lapis_ui::Palette;

use crate::data::baking::{Baked, finished, tune};

/// Side length in pixels of the background images for the layout with the cover
/// beside the lyrics.
const DRIFT: u32 = 160;
/// Side length of the glow around the cover in that layout, and how much of it
/// extends beyond the cover on each side.
const GLOW: u32 = 128;
const AROUND: u32 = 26;
/// The cover extended beyond its left and right edges. The strip is as high as
/// the cover and five times as wide.
const STRIP: u32 = 96;
pub const STRIP_WIDTH: f32 = 5.;

pub struct Backdrops {
    /// Two layers that drift independently of each other.
    pub drifts: [Arc<RenderImage>; 2],
    pub glow: Arc<RenderImage>,
    /// For the dark and the light theme.
    pub strips: [Arc<RenderImage>; 2],
}

impl Baked for Backdrops {
    fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        self.drifts.iter().chain([&self.glow]).chain(&self.strips)
    }

    fn of_file(file: &[u8]) -> Option<Self> {
        let picture = image::load_from_memory(file).ok()?.into_rgba8();
        let side = picture.width().min(picture.height());
        let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
        let middle = imageops::crop_imm(&picture, x, y, side, side);
        Self::of(&imageops::resize(&*middle, 256, 256, FilterType::Triangle))
    }

    fn of_palette(palette: Palette) -> Option<Self> {
        let [from, to, _] = palette.main;
        let picture = RgbaImage::from_fn(64, 64, |x, y| {
            let [r, g, b] = from.mix(to, (x + y) as f32 / 126.).0;
            Rgba([r, g, b, 1.].map(|value| (value * 255.) as u8))
        });
        Self::of(&picture)
    }
}

impl Backdrops {
    fn of(cover: &RgbaImage) -> Option<Self> {
        Some(Self {
            drifts: [
                finished(drift(cover, 1.4, 0., 12., 1.5))?,
                finished(drift(cover, 1.55, 0.8 * std::f32::consts::PI, 16., 1.7))?,
            ],
            glow: finished(glow(cover))?,
            strips: [
                finished(strip(cover, 1.2, 0.8))?,
                finished(strip(cover, 1.15, 1.04))?,
            ],
        })
    }
}

/// Returns a rotated section from the middle of the cover. The whole cover is
/// `scale` times as large as the section.
fn drift(cover: &RgbaImage, scale: f32, turn: f32, blur: f32, saturation: f32) -> RgbaImage {
    let whole = (DRIFT as f32 * scale) as u32;
    let large = imageops::resize(cover, whole, whole, FilterType::Triangle);
    let mut blurred = imageops::fast_blur(&large, blur);
    tune(&mut blurred, saturation, 1.);
    let (sin, cos) = turn.sin_cos();
    let last = (whole - 1) as f32;
    RgbaImage::from_fn(DRIFT, DRIFT, |x, y| {
        let from = |at: u32| at as f32 + 0.5 - DRIFT as f32 / 2.;
        let (x, y) = (from(x), from(y));
        let place = |at: f32| (at + whole as f32 / 2. - 0.5).clamp(0., last);
        let (x, y) = (place(x * cos + y * sin), place(y * cos - x * sin));
        // The image is so blurred that the nearest pixel is good enough.
        *blurred.get_pixel(x.round() as u32, y.round() as u32)
    })
}

fn glow(cover: &RgbaImage) -> RgbaImage {
    const BLUR: f32 = 14.;
    let inner = GLOW - 2 * AROUND;
    let small = imageops::resize(cover, inner, inner, FilterType::Triangle);
    // The colors extend beyond the cover. Only the alpha channel fades out.
    let mut colors = RgbaImage::from_fn(GLOW, GLOW, |x, y| {
        let inside = |at: u32| at.saturating_sub(AROUND).min(inner - 1);
        *small.get_pixel(inside(x), inside(y))
    });
    colors = imageops::fast_blur(&colors, BLUR);
    tune(&mut colors, 1.5, 1.);
    let strength = image::GrayImage::from_fn(GLOW, GLOW, |x, y| {
        let is_inside = |at: u32| (AROUND..GLOW - AROUND).contains(&at);
        image::Luma([if is_inside(x) && is_inside(y) { 255 } else { 0 }])
    });
    let strength = imageops::fast_blur(&strength, BLUR);
    for (pixel, strength) in colors.pixels_mut().zip(strength.pixels()) {
        pixel.0[3] = strength.0[0];
    }
    colors
}

/// Returns the cover with its outer columns stretched to the left and right.
fn strip(cover: &RgbaImage, saturation: f32, brightness: f32) -> RgbaImage {
    const BLUR: f32 = 3.6;
    let small = imageops::resize(cover, STRIP, STRIP, FilterType::Triangle);
    let band = cover.width().div_ceil(20);
    let side = |left: bool| {
        let x = if left { 0 } else { cover.width() - band };
        let columns = imageops::crop_imm(cover, x, 0, band, cover.height());
        imageops::resize(&*columns, 2 * STRIP, STRIP, FilterType::Triangle)
    };
    let mut strip = RgbaImage::new(STRIP * STRIP_WIDTH as u32, STRIP);
    imageops::replace(&mut strip, &side(true), 0, 0);
    imageops::replace(&mut strip, &small, 2 * i64::from(STRIP), 0);
    imageops::replace(&mut strip, &side(false), 3 * i64::from(STRIP), 0);
    let mut strip = imageops::fast_blur(&strip, BLUR);
    tune(&mut strip, saturation, brightness);
    strip
}
