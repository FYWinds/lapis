//! The colours of a cover, and how they are brought into a range the theme
//! can stand behind text.

use gpui::{Hsla, Rgba, hsla};

use crate::Appearance;

/// sRGB, from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgb(pub [f32; 3]);

impl Rgb {
    /// How bright it looks, from 0 to 1.
    pub fn luminance(self) -> f32 {
        let [r, g, b] = self.0;
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    fn chroma(self) -> f32 {
        let [r, g, b] = self.0;
        r.max(g).max(b) - r.min(g).min(b)
    }

    /// Part of the way to another colour, as the eye sees it.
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

/// What a colour of a cover is used for. Each use has its own range of
/// lightness and a limit on how colourful it may be, which is what keeps
/// white, black and loud covers equally readable under the theme's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// The faint light behind the whole window.
    Wash,
    /// The colour that fades out from the top of a page.
    Header,
    /// Between the colours behind a whole page, and at its edges.
    Base,
    Edge,
    /// What lies over a picture so that text can stand on it.
    Scrim,
    /// The same as glass.
    Pane,
}

impl Tone {
    /// Lowest lightness, span of lightness, most chroma, all in OKLab.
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

    /// `color` with its hue kept and everything else brought into range.
    pub fn apply(self, color: Rgb, appearance: Appearance) -> Rgb {
        self.place(color, oklab(color)[0], appearance)
    }

    /// Several colours of one cover. One of nearly the same tones all over still
    /// gives lighter and darker ones.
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

    /// `lightness` says where in the range it goes, from 0 to 1.
    fn place(self, color: Rgb, lightness: f32, appearance: Appearance) -> Rgb {
        let [lowest, span, most] = self.range(appearance);
        let [_, a, b] = oklab(color);
        let hue = b.atan2(a);
        within_srgb(lowest + span * lightness, a.hypot(b).min(most), hue)
    }
}

/// The colour of this lightness and hue, as colourful as sRGB lets it be up to
/// `chroma`.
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

/// The colours that stand for a cover.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    /// Its three heaviest colours, heaviest first.
    pub main: [Rgb; 3],
    /// All of them with their shares of the picture, heaviest first; the rest,
    /// if there are fewer, have none.
    pub colors: [(Rgb, f32); COLORS],
    /// The one people would name: colourful and neither very dark nor very
    /// light. A grey cover gives a grey.
    pub vibrant: Rgb,
    /// The cover as [`MESH`] by [`MESH_ROWS`] large pixels, row by row: enough
    /// to draw it blurred beyond recognition.
    pub mesh: [Rgb; MESH * MESH_ROWS],
}

/// How many colours across, and down, a [`Palette::mesh`] has.
pub(crate) const MESH: usize = 5;
pub(crate) const MESH_ROWS: usize = 3;

/// Colours the pixels are sorted into.
const COLORS: usize = 8;
/// How many of them count for the light behind a page.
const FIELD: usize = 6;

struct Swatch {
    color: Rgb,
    /// Share of the pixels.
    weight: f32,
}

impl Palette {
    /// For what has no picture and no colour of its own.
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

    /// From the BGRA pixels of a square picture. A few thousand say as much as a
    /// million: shrink the picture first.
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

    /// How bright the whole picture is, from 0 to 1.
    pub fn luminance(&self) -> f32 {
        let sum: f32 = self.mesh.iter().map(|color| color.luminance()).sum();
        sum / self.mesh.len() as f32
    }

    /// A dark ground in the hue of the cover, whatever that is like.
    pub fn deep(&self) -> Rgb {
        let Hsla { h, s, .. } = self.vibrant.into();
        hsla(h, s.min(0.45), 0.15, 1.).into()
    }

    /// Part of the way from `self` to `other`.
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

    /// Four colours for the light under a whole page: what lies under the
    /// others, the brightest one, which stands where there are no words, and
    /// two more. Text of the theme can be read on all of them.
    pub fn field(&self, appearance: Appearance) -> [Rgb; 4] {
        let is_light = appearance == Appearance::Light;
        // The lightest shares are noise.
        let heavy: [_; FIELD] = std::array::from_fn(|at| self.colors[at]);
        let mut colors = heavy.map(|(color, share)| {
            let [lightness, a, b] = oklab(color);
            let (chroma, hue) = (a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.));
            // Yellow made dark looks like mud, so it turns towards amber.
            let mud = if is_light {
                0.
            } else {
                (1. - (hue - 95.).abs() / 45.).clamp(0., 1.)
            };
            // The colourful ones count for more than there is of them.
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
            // Without a colour of its own a cover leaves the page clean: nearly
            // white, or nearly black.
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

/// The two colours of the placeholder for a seed; the same seed always gives
/// the same pair.
pub(crate) fn seed_colors(seed: u64) -> (Hsla, Hsla) {
    // The golden angle spreads consecutive seeds around the colour wheel.
    let hue = (seed as f64 * 137.508).rem_euclid(360.) as f32 / 360.;
    (
        hsla(hue, 0.46, 0.52, 1.),
        hsla((hue + 0.10).fract(), 0.52, 0.26, 1.),
    )
}

/// The average of each part of a square picture.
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

/// Sorts pixels into at most [`COLORS`] groups by halving the most varied one
/// again and again; gives the mean of each, heaviest first.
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
        // Between two different values, so that a flat area is not torn apart.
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

/// How different two colours look.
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

/// To linear RGB, which may be out of range.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bgra(pixels: &[([u8; 3], usize)]) -> Vec<u8> {
        pixels
            .iter()
            .flat_map(|&([r, g, b], count)| std::iter::repeat_n([b, g, r, 255], count))
            .flatten()
            .collect()
    }

    #[test]
    fn a_small_lively_patch_beats_a_large_grey_one() {
        let palette = Palette::from_bgra(&bgra(&[
            ([230, 230, 230], 3000),
            ([20, 20, 22], 800),
            ([220, 60, 80], 296),
        ]));
        assert!(palette.vibrant.chroma() > 0.5, "{:?}", palette.vibrant);
        // The heaviest colour is still the grey.
        assert!(palette.main[0].0[0] > 0.85 && palette.main[0].chroma() < 0.05);
    }

    #[test]
    fn flat_and_empty_pictures_have_a_palette() {
        let flat = Palette::from_bgra(&bgra(&[([255, 255, 255], 4096)]));
        assert_eq!(flat.main, [Rgb([1.; 3]); 3]);
        assert_eq!(Palette::from_bgra(&[]), Palette::NEUTRAL);
    }

    #[test]
    fn the_mesh_keeps_what_is_where() {
        // Red above, blue below.
        let side = 30;
        let pixels: Vec<u8> = (0..side * side)
            .flat_map(|index| {
                if index / side < side / 2 {
                    [0, 0, 255, 255]
                } else {
                    [255, 0, 0, 255]
                }
            })
            .collect();
        let mesh = Palette::from_bgra(&pixels).mesh;
        assert_eq!(mesh[0], Rgb([1., 0., 0.]));
        assert_eq!(mesh[MESH * MESH_ROWS - 1], Rgb([0., 0., 1.]));
        assert_eq!(mesh[MESH], Rgb([0.5, 0., 0.5]));
    }

    #[test]
    fn every_cover_ends_up_in_the_range_of_the_theme() {
        let covers = [
            [0., 0., 0.],
            [1., 1., 1.],
            [1., 0., 0.],
            [0., 0., 1.],
            [1., 1., 0.],
            [0.5, 0.5, 0.5],
        ];
        for appearance in [Appearance::Dark, Appearance::Light] {
            for tone in [
                Tone::Wash,
                Tone::Header,
                Tone::Base,
                Tone::Edge,
                Tone::Scrim,
                Tone::Pane,
            ] {
                let [lowest, span, most] = tone.range(appearance);
                for cover in covers {
                    let [lightness, a, b] = oklab(tone.apply(Rgb(cover), appearance));
                    let range = lowest - 0.01..=lowest + span + 0.01;
                    assert!(
                        range.contains(&lightness) && a.hypot(b) <= most + 0.005,
                        "{cover:?} as {tone:?} on {appearance:?}: {lightness} {}",
                        a.hypot(b)
                    );
                }
            }
        }
    }

    #[test]
    fn colours_blend_as_they_look() {
        let grey = Rgb([1.; 3]).blend(Rgb([0.; 3]), 0.34);
        // Two thirds of the lightness, which is less than two thirds of 255.
        assert!((grey.0[0] - 0.573).abs() < 0.005 && grey.chroma() < 0.001);
        let red = Rgb([0.9, 0.2, 0.3]);
        assert!((red.blend(Rgb([1.; 3]), 0.).0[1] - 0.2).abs() < 0.001);
    }

    #[test]
    fn a_grey_cover_stays_grey() {
        let tone = Tone::Header.apply(Rgb([0.8; 3]), Appearance::Dark);
        assert!(tone.chroma() < 0.01, "{tone:?}");
    }
}
