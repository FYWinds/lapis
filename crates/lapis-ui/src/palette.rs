//! The colors of a cover, and how they are adjusted so that the theme can use
//! them behind text.

use gpui::{Hsla, Rgba, hsla};

use crate::Appearance;

/// An sRGB color with channels from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub [f32; 3]);

impl Rgb {
    /// Perceived brightness, from 0 to 1.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = self.0;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn chroma(self) -> f32 {
        let [r, g, b] = self.0;
        r.max(g).max(b) - r.min(g).min(b)
    }

    /// Interpolates toward another color in OKLab, so the steps look even.
    pub fn blend(self, other: Self, amount: f32) -> Self {
        let (from, to) = (oklab(self), oklab(other));
        let part = |at: usize| from[at] + (to[at] - from[at]) * amount;
        encode(from_oklab([part(0), part(1), part(2)]))
    }

    pub fn mix(self, other: Self, amount: f32) -> Self {
        let mut out = self.0;
        for (value, other) in out.iter_mut().zip(other.0) {
            *value += (other - *value) * amount;
        }
        Self(out)
    }
}

impl From<Rgb> for Hsla {
    fn from(Rgb([r, g, b]): Rgb) -> Self {
        Rgba { r, g, b, a: 1. }.into()
    }
}

impl From<Hsla> for Rgb {
    fn from(color: Hsla) -> Self {
        let Rgba { r, g, b, .. } = color.into();
        Self([r, g, b])
    }
}

/// What a color of a cover is used for. Each use has its own range of
/// lightness and a chroma limit, so that text of the theme is equally readable
/// on white, black and very colorful covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// The faint tint behind the whole window.
    Wash,
    /// The color that fades out from the top of a page.
    Header,
    /// Between the colors behind a whole page, and at the edges of the page.
    Base,
    Edge,
    /// An overlay on a picture that keeps text on it readable.
    Scrim,
    /// The tint of glass on a picture.
    Pane,
}

impl Tone {
    /// Minimum lightness, span of lightness and maximum chroma, all in OKLab.
    fn range(self, appearance: Appearance) -> [f32; 3] {
        match (self, appearance) {
            (Tone::Wash, Appearance::Dark) => [0.24, 0.24, 0.14],
            (Tone::Wash, Appearance::Light) => [0.82, 0.13, 0.08],
            (Tone::Header, Appearance::Dark) => [0.33, 0.12, 0.13],
            (Tone::Header, Appearance::Light) => [0.80, 0.08, 0.11],
            (Tone::Base, Appearance::Dark) => [0.17, 0.07, 0.05],
            (Tone::Base, Appearance::Light) => [0.93, 0.03, 0.03],
            (Tone::Edge, Appearance::Dark) => [0.12, 0.04, 0.04],
            (Tone::Edge, Appearance::Light) => [0.965, 0., 0.016],
            (Tone::Scrim, Appearance::Dark) => [0.15, 0.05, 0.05],
            (Tone::Scrim, Appearance::Light) => [0.95, 0.02, 0.035],
            (Tone::Pane, Appearance::Dark) => [0.19, 0.05, 0.05],
            (Tone::Pane, Appearance::Light) => [0.965, 0.015, 0.03],
        }
    }

    /// Brings lightness and chroma of `color` into range and keeps its hue.
    pub fn apply(self, color: Rgb, appearance: Appearance) -> Rgb {
        self.place(color, oklab(color)[0], appearance)
    }

    /// Applies the tone to several colors of one cover. Their lightness is
    /// spread over the range, so that even a cover with nearly uniform tones
    /// gives lighter and darker colors.
    pub fn apply_all<const N: usize>(self, colors: [Rgb; N], appearance: Appearance) -> [Rgb; N] {
        let lightness = colors.map(|color| oklab(color)[0]);
        let (low, high) = (lightness.into_iter()).fold((1_f32, 0_f32), |(low, high), it| {
            (low.min(it), high.max(it))
        });
        std::array::from_fn(|at| {
            let own = lightness[at];
            let within = if high - low > 0.04 {
                (own - low) / (high - low)
            } else {
                own
            };
            self.place(colors[at], 0.3 * own + 0.7 * within, appearance)
        })
    }

    /// `lightness` is the position within the lightness range, from 0 to 1.
    fn place(self, color: Rgb, lightness: f32, appearance: Appearance) -> Rgb {
        let [lowest, span, most] = self.range(appearance);
        let [_, a, b] = oklab(color);
        let hue = b.atan2(a);
        within_srgb(lowest + span * lightness, a.hypot(b).min(most), hue)
    }
}

/// Returns a color of this lightness and hue, reducing `chroma` until it fits
/// into sRGB.
fn within_srgb(lightness: f32, mut chroma: f32, hue: f32) -> Rgb {
    for _ in 0..12 {
        let linear = from_oklab([lightness, chroma * hue.cos(), chroma * hue.sin()]);
        if chroma < 0.002 || linear.iter().all(|v| (-0.001..=1.001).contains(v)) {
            return encode(linear);
        }
        chroma *= 0.85;
    }
    encode(from_oklab([lightness, 0., 0.]))
}

/// The representative colors of a cover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// The three colors with the largest shares of the picture, largest first.
    pub main: [Rgb; 3],
    /// All colors with their shares of the picture, largest first. If there
    /// are fewer, the remaining entries have a share of 0.
    pub colors: [(Rgb, f32); COLORS],
    /// The most striking color: colorful and neither very dark nor very
    /// light. Gray for a gray cover.
    pub vibrant: Rgb,
    /// The cover scaled down to [`MESH`] by [`MESH_ROWS`] pixels, row by row,
    /// for drawing it blurred beyond recognition.
    pub mesh: [Rgb; MESH * MESH_ROWS],
}

/// Number of columns and rows in a [`Palette::mesh`].
pub(crate) const MESH: usize = 5;
pub(crate) const MESH_ROWS: usize = 3;

/// Maximum number of colors the pixels are grouped into.
const COLORS: usize = 8;
/// How many of them are used for the light behind a page.
const FIELD: usize = 6;

struct Swatch {
    color: Rgb,
    /// Share of the pixels.
    weight: f32,
}

impl Palette {
    /// For items without a picture or a color of their own.
    pub const NEUTRAL: Self = Self {
        main: [
            Rgb([0.36, 0.36, 0.39]),
            Rgb([0.16, 0.16, 0.18]),
            Rgb([0.36, 0.36, 0.39]),
        ],
        colors: {
            let mut colors = [(Rgb([0.36, 0.36, 0.39]), 0.); COLORS];
            colors[0].1 = 0.7;
            colors[1] = (Rgb([0.16, 0.16, 0.18]), 0.3);
            colors
        },
        vibrant: Rgb([0.47, 0.47, 0.52]),
        mesh: [Rgb([0.36, 0.36, 0.39]); MESH * MESH_ROWS],
    };

    /// Calculates the palette from the BGRA pixels of a square picture. Shrink
    /// the picture first: a few thousand pixels are as good as a million.
    pub fn from_bgra(pixels: &[u8]) -> Self {
        let mut colors: Vec<[u8; 3]> = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| [pixel[2], pixel[1], pixel[0]])
            .collect();
        let swatches = median_cut(&mut colors);
        let Some(heaviest) = swatches.first() else {
            return Self::NEUTRAL;
        };
        let at = |index: usize| swatches.get(index).unwrap_or(heaviest).color;
        let vibrant = swatches
            .iter()
            .max_by(|a, b| liveliness(a).total_cmp(&liveliness(b)))
            .unwrap_or(heaviest)
            .color;
        Self {
            main: [at(0), at(1), at(2)],
            colors: std::array::from_fn(|index| {
                let swatch = swatches.get(index);
                swatch.map_or((heaviest.color, 0.), |it| (it.color, it.weight))
            }),
            vibrant,
            mesh: mesh(pixels),
        }
    }

    /// The palette of the placeholder drawn for `seed`.
    pub fn from_seed(seed: u64) -> Self {
        let (from, to) = seed_colors(seed);
        let (from, to) = (Rgb::from(from), Rgb::from(to));
        Self {
            main: [from, to, from.mix(to, 0.5)],
            colors: std::array::from_fn(|index| match index {
                0 => (from, 0.4),
                1 => (to, 0.4),
                2 => (from.mix(to, 0.5), 0.2),
                _ => (from, 0.),
            }),
            vibrant: from,
            mesh: std::array::from_fn(|index| {
                let (x, y) = (index % MESH, index / MESH);
                from.mix(to, (x + 2 * y) as f32 / (MESH + 2 * MESH_ROWS - 3) as f32)
            }),
        }
    }

    /// Average brightness of the picture, from 0 to 1.
    pub fn luminance(&self) -> f32 {
        let sum: f32 = self.mesh.iter().map(|color| color.luminance()).sum();
        sum / self.mesh.len() as f32
    }

    /// A dark background color in the hue of the cover, however bright that is.
    pub fn deep(&self) -> Rgb {
        let Hsla { h, s, .. } = self.vibrant.into();
        hsla(h, s.min(0.45), 0.15, 1.).into()
    }

    /// Interpolates from `self` to `other`.
    pub fn mix(self, other: Self, amount: f32) -> Self {
        let mut main = self.main;
        for (color, other) in main.iter_mut().zip(other.main) {
            *color = color.mix(other, amount);
        }
        let mut colors = self.colors;
        for ((color, share), (other, its)) in colors.iter_mut().zip(other.colors) {
            *color = color.mix(other, amount);
            *share += (its - *share) * amount;
        }
        let mut mesh = self.mesh;
        for (color, other) in mesh.iter_mut().zip(other.mesh) {
            *color = color.mix(other, amount);
        }
        Self {
            main,
            colors,
            vibrant: self.vibrant.mix(other.vibrant, amount),
            mesh,
        }
    }

    /// Returns four colors for the light behind a whole page: the base below
    /// the others, the brightest one for areas without text, and two more. The
    /// theme's text is readable on all of them.
    pub fn field(&self, appearance: Appearance) -> [Rgb; 4] {
        let is_light = appearance == Appearance::Light;
        // The smallest shares are noise.
        let heavy: [_; FIELD] = std::array::from_fn(|at| self.colors[at]);
        let mut colors = heavy.map(|(color, share)| {
            let [lightness, a, b] = oklab(color);
            let (chroma, hue) = (a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.));
            // Dark yellow looks muddy, so it is shifted toward amber.
            let mud = if is_light {
                0.
            } else {
                (1. - (hue - 95.).abs() / 45.).clamp(0., 1.)
            };
            // Colorful swatches count for more than their share.
            let weight = share * (0.15 + chroma * 4.) * (1. - 0.35 * mud);
            (
                [lightness, chroma * (1. - 0.2 * mud), hue - 38. * mud],
                weight,
            )
        });
        colors.sort_by(|(_, a), (_, b)| b.total_cmp(a));
        let last = colors.iter().rposition(|(_, weight)| *weight > 0.);
        let last = last.unwrap_or(0);
        let tone = |index: usize, lift: f32| {
            let [lightness, chroma, hue] = colors[index.min(last)].0;
            // A cover without color gives a neutral page: nearly white or
            // nearly black.
            let grey = 1. - (chroma / 0.05).clamp(0., 1.);
            let (lightness, chroma) = if is_light {
                let lightness = 0.895 + 0.04 * lightness + lift + 0.045 * grey;
                (lightness, (chroma * 0.55).min(0.062))
            } else {
                let lightness = 0.255 + 0.09 * lightness + lift - 0.035 * grey;
                (lightness, (chroma * 0.85).min(0.115))
            };
            within_srgb(lightness.min(0.985), chroma, hue.to_radians())
        };
        let lifts = if is_light {
            [0., 0.01, 0., 0.03]
        } else {
            [0., 0.12, 0.02, -0.01]
        };
        std::array::from_fn(|index| tone(index, lifts[index]))
    }
}

/// The two placeholder colors for a seed; the same seed always gives the same
/// pair.
pub(crate) fn seed_colors(seed: u64) -> (Hsla, Hsla) {
    // The golden angle spreads consecutive seeds around the color wheel.
    let hue = (seed as f64 * 137.508).rem_euclid(360.) as f32 / 360.;
    (
        hsla(hue, 0.46, 0.52, 1.),
        hsla((hue + 0.10).fract(), 0.52, 0.26, 1.),
    )
}

/// Averages the pixels in each cell of the mesh, for a square picture.
fn mesh(pixels: &[u8]) -> [Rgb; MESH * MESH_ROWS] {
    let pixels = pixels.as_chunks::<4>().0;
    let side = pixels.len().isqrt();
    let mut sums = [([0_u32; 3], 0_u32); MESH * MESH_ROWS];
    for (index, &[b, g, r, _]) in pixels.iter().enumerate().take(side * side) {
        let (x, y) = (index % side * MESH / side, index / side * MESH_ROWS / side);
        let (sum, count) = &mut sums[y * MESH + x];
        for (sum, value) in sum.iter_mut().zip([r, g, b]) {
            *sum += u32::from(value);
        }
        *count += 1;
    }
    sums.map(|(sum, count)| Rgb(sum.map(|value| value as f32 / count.max(1) as f32 / 255.)))
}

fn liveliness(swatch: &Swatch) -> f32 {
    let [r, g, b] = swatch.color.0;
    let lightness = (r.max(g).max(b) + r.min(g).min(b)) / 2.;
    let middling = 1. - (lightness - 0.55).abs() * 1.6;
    swatch.color.chroma() * middling.max(0.05) * (0.35 + swatch.weight)
}

/// Groups pixels into at most [`COLORS`] swatches by repeatedly splitting the
/// most varied group. Returns the mean color of each, largest first.
fn median_cut(pixels: &mut [[u8; 3]]) -> Vec<Swatch> {
    if pixels.is_empty() {
        return Vec::new();
    }
    let total = pixels.len() as f32;
    let widest = |group: &[[u8; 3]]| -> (usize, u8) {
        (0..3)
            .map(|channel| {
                let (low, high) = group.iter().fold((u8::MAX, 0), |(low, high), pixel| {
                    (low.min(pixel[channel]), high.max(pixel[channel]))
                });
                (channel, high - low)
            })
            .max_by_key(|&(_, range)| range)
            .unwrap_or((0, 0))
    };
    let mut groups: Vec<&mut [[u8; 3]]> = vec![pixels];
    while groups.len() < COLORS {
        let (index, channel, range) = groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                let (channel, range) = widest(group);
                (index, channel, range as usize * group.len())
            })
            .max_by_key(|&(_, _, score)| score)
            .unwrap_or((0, 0, 0));
        if range == 0 {
            break;
        }
        let group = groups.swap_remove(index);
        group.sort_unstable_by_key(|pixel| pixel[channel]);
        // Cut between two different values, so that a flat area is not split.
        let middle = group[group.len() / 2][channel];
        let mut cut = group.partition_point(|pixel| pixel[channel] < middle);
        if cut == 0 {
            cut = group.partition_point(|pixel| pixel[channel] <= middle);
        }
        let (low, high) = group.split_at_mut(cut);
        groups.extend([low, high]);
    }
    let mut swatches: Vec<Swatch> = groups
        .iter()
        .filter(|group| !group.is_empty())
        .map(|group| {
            let mut sum = [0_u64; 3];
            for pixel in group.iter() {
                for (sum, &value) in sum.iter_mut().zip(pixel) {
                    *sum += u64::from(value);
                }
            }
            Swatch {
                color: Rgb(sum.map(|sum| sum as f32 / group.len() as f32 / 255.)),
                weight: group.len() as f32 / total,
            }
        })
        .collect();
    swatches.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    swatches
}

/// Perceived difference between two colors: their distance in OKLab.
pub(crate) fn distance(one: Rgb, other: Rgb) -> f32 {
    let (one, other) = (oklab(one), oklab(other));
    let square = |at: usize| (one[at] - other[at]).powi(2);
    (square(0) + square(1) + square(2)).sqrt()
}

fn oklab(color: Rgb) -> [f32; 3] {
    let [r, g, b] = color.0.map(|channel| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

/// Converts to linear RGB, which may be out of range.
fn from_oklab([lightness, a, b]: [f32; 3]) -> [f32; 3] {
    let l = (lightness + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (lightness - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (lightness - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
        -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
        -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
    ]
}

fn encode(linear: [f32; 3]) -> Rgb {
    Rgb(linear.map(|value| {
        let value = value.clamp(0., 1.);
        if value <= 0.003_130_8 {
            12.92 * value
        } else {
            1.055 * value.powf(1. / 2.4) - 0.055
        }
    }))
}
