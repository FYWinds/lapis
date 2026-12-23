//! Generated covers for the example: a sun, a sky and three ranges of hills. On
//! the first start the user has no covers of their own yet.

use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use gpui::{ImageFrame, RenderImage, Rgba, rgb};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{Rgb, RgbImage};

use super::example;

/// Number of covers in the list on the phone.
const LISTED: usize = 6;
const SMALL: u32 = 256;
/// Pictures that are shown larger somewhere, with their side in pixels.
const LARGE: [(usize, u32); 4] = [(0, 640), (1, 640), (6, 448), (23, 448)];

/// Colors: three for the sky from top to bottom, the sun, and three for the
/// hills from far to near.
const SKIES: [[u32; 7]; 7] = [
    [
        0x3a3a78, 0xc9667a, 0xf2a57c, 0xffe1b0, 0x9c4a68, 0x57305c, 0x2a1d40,
    ],
    [
        0x1d2a5e, 0x4a6fb5, 0xa9cdea, 0xf6f3e4, 0x5c83b4, 0x31507f, 0x182a4a,
    ],
    [
        0x20424f, 0x5e9a98, 0xd7dcb4, 0xfff2cc, 0x4c8078, 0x2b5653, 0x153035,
    ],
    [
        0x5a2b52, 0xd9705c, 0xf6c37a, 0xfff0c4, 0xb04e54, 0x6c2f4a, 0x361a33,
    ],
    [
        0x22264a, 0x6d5fa3, 0xdcaac4, 0xfbe6ea, 0x7d6299, 0x483d70, 0x221f40,
    ],
    [
        0x35527a, 0x93b3cd, 0xeadfd0, 0xffffff, 0x7f98ad, 0x4c667f, 0x273a50,
    ],
    [
        0x141a3c, 0x27407f, 0x4f7fc0, 0xf4e9b8, 0x27447c, 0x182b56, 0x0c1531,
    ],
];

/// The covers in the list on the phone.
pub struct Pictures(Vec<Arc<RenderImage>>);

impl Pictures {
    pub fn at(&self, index: usize) -> Arc<RenderImage> {
        self.0[index].clone()
    }

    /// All covers, for dropping them.
    pub fn into_all(self) -> impl Iterator<Item = Arc<RenderImage>> {
        self.0.into_iter()
    }
}

/// Draws the covers for the phone and the image files for the whole example.
/// Slow, so call it in the background.
pub fn draw() -> (Pictures, Vec<Bytes>) {
    let pictures = (0..LISTED).map(|at| finish(&scene(at, 96)));
    let files = (0..example::PICTURES).map(|at| {
        let large = LARGE.iter().find(|(index, _)| *index == at);
        file(&scene(at, large.map_or(SMALL, |(_, side)| *side)))
    });
    (Pictures(pictures.collect()), files.collect())
}

fn file(picture: &RgbImage) -> Bytes {
    let mut file = Cursor::new(Vec::new());
    let png = PngEncoder::new_with_quality(&mut file, CompressionType::Fast, FilterType::Adaptive);
    picture
        .write_with_encoder(png)
        .expect("writing to memory cannot fail");
    file.into_inner().into()
}

fn finish(picture: &RgbImage) -> Arc<RenderImage> {
    let pixels = picture
        .pixels()
        .flat_map(|Rgb([r, g, b])| [*b, *g, *r, 0xff]);
    let (width, height) = picture.dimensions();
    let frame = ImageFrame::from_bgra(width, height, pixels.collect(), Duration::ZERO)
        .expect("there are four bytes for every pixel");
    Arc::new(RenderImage::from_frames([frame]))
}

/// Mulberry32: the same seed gives the same numbers on every machine.
struct Numbers(u32);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f32 / u32::MAX as f32
    }

    /// A number around zero, in a range of `width`.
    fn around(&mut self, width: f32) -> f32 {
        (self.next() - 0.5) * width
    }
}

fn color(color: u32) -> [f32; 3] {
    let Rgba { r, g, b, .. } = rgb(color);
    [r, g, b]
}

fn mix(from: [f32; 3], to: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|part| from[part] + (to[part] - from[part]) * amount)
}

fn bytes(color: [f32; 3]) -> Rgb<u8> {
    Rgb(color.map(|part| (part * 255.).round() as u8))
}

/// Height of a range of hills for every pixel column. All lengths are in
/// hundredths of the picture's side.
fn hills(numbers: &mut Numbers, top: f32, swing: f32, side: u32) -> Vec<f32> {
    let mut from = top;
    let waves: [_; 4] = std::array::from_fn(|_| {
        let (bend, rise) = (numbers.around(swing), numbers.around(swing) / 2.);
        let wave = (from, bend, rise);
        from += rise;
        wave
    });
    let heights = (0..side).map(|x| {
        let at = (x as f32 + 0.5) / side as f32 * 4.;
        let (from, bend, rise) = waves[(at as usize).min(3)];
        let t = at.fract();
        from + 2. * t * (1. - t) * bend + t * t * rise
    });
    heights.collect()
}

fn scene(index: usize, side: u32) -> RgbImage {
    let numbers = &mut Numbers(index as u32 * 97 + 5);
    let [top, middle, low, sun, far, near, last] = SKIES[index % SKIES.len()].map(color);
    let (sun_x, sun_y) = (26. + numbers.next() * 48., 24. + numbers.next() * 22.);
    let ranges = [(60., 26., far), (72., 22., near), (86., 16., last)]
        .map(|(top, swing, color)| (hills(numbers, top, swing, side), color));
    // Converts hundredths to pixels, for antialiased edges.
    let sharp = side as f32 / 100.;
    let mut picture = RgbImage::new(side, side);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let (across, down) = ((x as f32 + 0.5) / sharp, (y as f32 + 0.5) / sharp);
        let mut color = if down < 45. {
            mix(top, middle, down / 45.)
        } else {
            mix(middle, low, ((down - 45.) / 35.).min(1.))
        };
        let into_sun = 9. - (across - sun_x).hypot(down - sun_y);
        color = mix(color, sun, (into_sun * sharp + 0.5).clamp(0., 1.));
        for (heights, hill) in &ranges {
            let into_hill = down - heights[x as usize];
            color = mix(color, *hill, (into_hill * sharp + 0.5).clamp(0., 1.));
        }
        *pixel = bytes(color);
    }
    picture
}
