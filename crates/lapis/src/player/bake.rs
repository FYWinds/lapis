//! Pictures made of a cover once for each song: blurred so much that they can
//! be small, and only be moved about afterwards.

use std::{sync::Arc, time::Duration};

use gpui::{ImageFrame, RenderImage};
use image::{
    Rgba, RgbaImage,
    imageops::{self, FilterType},
};
use lapis_ui::Palette;

/// Behind the page with the cover beside the lyrics.
const DRIFT: u32 = 160;
/// The light around the cover there; this much of it on each side is around.
const GLOW: u32 = 128;
const AROUND: u32 = 26;
/// The cover going on beyond its edges: as high as the cover, and five times as
/// wide.
const STRIP: u32 = 96;
pub const STRIP_WIDTH: f32 = 5.;

pub struct Baked {
    /// Two layers that drift against each other.
    pub drifts: [Arc<RenderImage>; 2],
    pub glow: Arc<RenderImage>,
    /// For the dark theme and for the light one.
    pub strips: [Arc<RenderImage>; 2],
}

impl Baked {
    pub fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        self.drifts.iter().chain([&self.glow]).chain(&self.strips)
    }

    /// From the file of a cover.
    pub fn of_file(file: &[u8]) -> Option<Self> {
        let picture = image::load_from_memory(file).ok()?.into_rgba8();
        let side = picture.width().min(picture.height());
        let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
        let middle = imageops::crop_imm(&picture, x, y, side, side);
        Self::of(&imageops::resize(&*middle, 256, 256, FilterType::Triangle))
    }

    /// For what has no cover: from the colours that stand in for one.
    pub fn of_palette(palette: &Palette) -> Option<Self> {
        let [from, to, _] = palette.main;
        let picture = RgbaImage::from_fn(64, 64, |x, y| {
            let [r, g, b] = from.mix(to, (x + y) as f32 / 126.).0;
            Rgba([r, g, b, 1.].map(|value| (value * 255.) as u8))
        });
        Self::of(&picture)
    }

    fn of(cover: &RgbaImage) -> Option<Self> {
        Some(Self {
            drifts: [
                finish(drift(cover, 1.4, 0., 12., 1.5))?,
                finish(drift(cover, 1.55, 0.8 * std::f32::consts::PI, 16., 1.7))?,
            ],
            glow: finish(glow(cover))?,
            strips: [
                finish(strip(cover, 1.2, 0.8))?,
                finish(strip(cover, 1.15, 1.04))?,
            ],
        })
    }
}

fn finish(picture: RgbaImage) -> Option<Arc<RenderImage>> {
    let (width, height) = picture.dimensions();
    let mut pixels = picture.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = ImageFrame::from_bgra(width, height, pixels, Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

/// More or less colourful, and lighter or darker.
fn tune(picture: &mut RgbaImage, saturation: f32, brightness: f32) {
    for pixel in picture.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let color = [r, g, b].map(f32::from);
        let grey = 0.2126 * color[0] + 0.7152 * color[1] + 0.0722 * color[2];
        let [r, g, b] =
            color.map(|value| ((grey + (value - grey) * saturation) * brightness) as u8);
        *pixel = Rgba([r, g, b, a]);
    }
}

/// The middle of the cover, `scale` times as large as what is seen of it, and
/// turned.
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
        // So smooth that the nearest one is right.
        *blurred.get_pixel(x.round() as u32, y.round() as u32)
    })
}

fn glow(cover: &RgbaImage) -> RgbaImage {
    const BLUR: f32 = 14.;
    let inner = GLOW - 2 * AROUND;
    let small = imageops::resize(cover, inner, inner, FilterType::Triangle);
    // The colours go on beyond the cover, and only the strength ends there.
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

/// The outer columns of the cover stretched sideways, with the cover itself in
/// the middle.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_cover_stays_plain_out_to_the_edges() {
        let cover = RgbaImage::from_pixel(64, 64, Rgba([120, 80, 40, 255]));
        for picture in [drift(&cover, 1.5, 2., 16., 1.), strip(&cover, 1., 1.)] {
            for pixel in picture.pixels() {
                let close = pixel.0.iter().zip([120, 80, 40, 255]);
                assert!(
                    close.into_iter().all(|(a, b)| a.abs_diff(b) <= 3),
                    "{pixel:?}"
                );
            }
        }
    }

    #[test]
    fn the_glow_ends_before_its_picture_does() {
        let cover = RgbaImage::from_pixel(64, 64, Rgba([255; 4]));
        let glow = glow(&cover);
        assert!(glow.get_pixel(0, 0).0[3] < 12);
        assert!(glow.get_pixel(GLOW / 2, GLOW / 2).0[3] > 240);
    }
}
