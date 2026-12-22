//! Pictures for the examples: a sun, a sky, three ranges of hills. The first
//! start has no covers to show yet.

use std::sync::Arc;
use std::time::Duration;

use gpui::{ImageFrame, RenderImage, Rgba, hsla, rgb};
use image::imageops;
use image::{Rgb, RgbImage};

/// How many there are. The first two are large somewhere.
const COUNT: usize = 29;
const SMALL: u32 = 192;
const LARGE: [u32; 2] = [640, 448];

/// The sky from top to bottom, the sun, the hills from far to near.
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

/// What the examples are drawn with.
pub struct Pictures {
    small: Vec<Arc<RenderImage>>,
    large: Vec<Arc<RenderImage>>,
    /// The first one out of focus, in the shape of the frame.
    pub blurred: Arc<RenderImage>,
    /// Soft colours on a dark and on a light ground.
    fields: [Arc<RenderImage>; 2],
}

impl Pictures {
    /// Takes a while.
    pub fn draw() -> Self {
        Self {
            small: (0..COUNT).map(|at| finish(&scene(at, SMALL))).collect(),
            large: (0..)
                .zip(LARGE)
                .map(|(at, side)| finish(&scene(at, side)))
                .collect(),
            blurred: finish(&blurred()),
            fields: [finish(&field(true)), finish(&field(false))],
        }
    }

    /// The one that looks best when it is drawn so many pixels wide.
    pub fn at(&self, index: usize, pixels: f32) -> Arc<RenderImage> {
        match self.large.get(index) {
            Some(large) if pixels > SMALL as f32 => large.clone(),
            _ => self.small[index].clone(),
        }
    }

    pub fn field(&self, dark: bool) -> Arc<RenderImage> {
        self.fields[usize::from(!dark)].clone()
    }

    /// All of them, for giving them up.
    pub fn into_all(self) -> impl Iterator<Item = Arc<RenderImage>> {
        let Self {
            small,
            large,
            blurred,
            fields,
        } = self;
        small
            .into_iter()
            .chain(large)
            .chain([blurred])
            .chain(fields)
    }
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

/// Mulberry32: the same numbers for the same seed, everywhere.
struct Numbers(u32);

impl Numbers {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        (t ^ (t >> 14)) as f32 / u32::MAX as f32
    }

    /// Around zero, `width` from the lowest to the highest.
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

/// How high the top of a range of hills is, for every column. All lengths are
/// in hundredths of the side.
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
    // From hundredths to how much of a pixel is covered.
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

/// The part of the first one behind a page that it fills with some to spare, so
/// that its soft edges are outside.
fn blurred() -> RgbImage {
    let soft = imageops::blur(&scene(0, SMALL), 9.);
    let mut part = imageops::crop_imm(&soft, 19, 48, 154, 96).to_image();
    for pixel in part.pixels_mut() {
        let [r, g, b] = pixel.0.map(f32::from);
        let grey = 0.213 * r + 0.715 * g + 0.072 * b;
        // As vivid as it was before.
        pixel.0 = [r, g, b].map(|part| (grey + 1.2 * (part - grey)) as u8);
    }
    part
}

/// Three lights on a ground. It is stretched to where it is drawn.
fn field(dark: bool) -> RgbImage {
    let color = |hue: f32, saturation: f32, lightness: f32| {
        let Rgba { r, g, b, .. } = hsla(hue / 360., saturation, lightness, 1.).into();
        [r, g, b]
    };
    let (lights, ground) = if dark {
        (
            [
                color(248., 0.46, 0.40),
                color(12., 0.52, 0.46),
                color(312., 0.32, 0.34),
            ],
            color(250., 0.36, 0.20),
        )
    } else {
        (
            [
                color(248., 0.60, 0.86),
                color(18., 0.88, 0.84),
                color(324., 0.54, 0.88),
            ],
            color(250., 0.40, 0.94),
        )
    };
    // The middle of each light and how far it reaches.
    let places = [
        (0.14, 0.2, 0.55, 0.7),
        (0.88, 0.12, 0.6, 0.7),
        (0.7, 1., 0.7, 0.7),
    ];
    let (width, height) = (160, 100);
    let mut picture = RgbImage::new(width, height);
    for (x, y, pixel) in picture.enumerate_pixels_mut() {
        let (x, y) = (
            (x as f32 + 0.5) / width as f32,
            (y as f32 + 0.5) / height as f32,
        );
        let mut color = ground;
        // The first one is in front.
        for (light, (at_x, at_y, wide, high)) in lights.into_iter().zip(places).rev() {
            let far = ((x - at_x) / wide).hypot((y - at_y) / high);
            color = mix(color, light, (1. - far).max(0.));
        }
        *pixel = bytes(color);
    }
    picture
}
