//! The logo: a mark on a rounded square. The marks are our own and do not
//! belong to the icon set.
//!
//! In a window it is a component. What the system shows is a picture, drawn
//! here for one size: a small one that is scaled down is only a blur.

use std::sync::LazyLock;

use gpui::{App, IntoElement, Pixels, RenderOnce, Window, div, prelude::*, px, svg};
use resvg::tiny_skia::{ColorU8, Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Logo");

macro_rules! marks {
    ($($variant:ident => $file:literal),+ $(,)?) => {
        /// What is on the logo.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub enum Mark {
            #[default]
            $($variant),+
        }

        impl Mark {
            pub const ALL: &[Self] = &[$(Self::$variant),+];

            fn path(self) -> &'static str {
                match self {
                    $(Self::$variant => concat!("marks/", $file, ".svg")),+
                }
            }

            fn source(self) -> &'static str {
                match self {
                    $(Self::$variant => include_str!(concat!("../assets/marks/", $file, ".svg"))),+
                }
            }
        }
    };
}

marks! {
    Repeat => "repeat",
    BassClef => "bass-clef",
    Flat => "flat",
    Rest => "rest",
}

/// The drawing at a path, for the assets of the application.
pub(crate) fn asset(path: &str) -> Option<&'static [u8]> {
    let mark = Mark::ALL.iter().find(|mark| mark.path() == path)?;
    Some(mark.source().as_bytes())
}

/// How the user wants it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LogoStyle {
    pub mark: Mark,
    /// `0xRRGGBB`. `None` for the accent colour.
    pub ground: Option<u32>,
}

/// The logo with its colours, `0xRRGGBB`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogoPaint {
    pub mark: Mark,
    pub ground: u32,
    pub ink: u32,
}

impl LogoPaint {
    pub fn new(mark: Mark, ground: u32) -> Self {
        Self {
            mark,
            ground,
            ink: ink_on(ground),
        }
    }
}

/// White, or dark where that could not be told from the ground.
fn ink_on(ground: u32) -> u32 {
    const WHITE: u32 = 0xffffff;
    const DARK: u32 = 0x18181c;
    /// What WCAG asks of the parts of a picture. Every accent colour has it
    /// with white.
    const ENOUGH: f32 = 3.;
    if contrast(WHITE, ground) >= ENOUGH {
        WHITE
    } else {
        DARK
    }
}

/// From 1 to 21, as WCAG defines it.
fn contrast(one: u32, other: u32) -> f32 {
    let luminance = |color: u32| {
        let [_, r, g, b] = color.to_be_bytes().map(|part| {
            let part = f32::from(part) / 255.;
            if part <= 0.04045 {
                part / 12.92
            } else {
                ((part + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    };
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}

/// The radius of the corners, as a part of the side.
const CORNER: f32 = 0.27;
/// The side of the grid the marks are drawn on.
const GRID: f32 = 64.;
/// From this many pixels on the mark has the size it is drawn in.
const LARGE: f32 = 48.;
/// How many times larger it is on small logos, from 16 pixels to [`LARGE`].
const GROWN: [f32; 2] = [1.25, 1.15];

fn growth(pixels: f32) -> f32 {
    if pixels >= LARGE {
        return 1.;
    }
    let along = ((pixels - 16.) / (LARGE - 16.)).max(0.);
    GROWN[0] + (GROWN[1] - GROWN[0]) * along
}

/// The logo the user has chosen, or another mark in the same colours.
#[derive(IntoElement)]
pub struct Logo {
    side: Pixels,
    mark: Option<Mark>,
    usage: ComponentUse,
}

impl Logo {
    #[track_caller]
    pub fn new(side: Pixels) -> Self {
        Self {
            side,
            mark: None,
            usage: ComponentUse::new(&META),
        }
    }

    pub fn mark(mut self, mark: Mark) -> Self {
        self.mark = Some(mark);
        self
    }
}

impl RenderOnce for Logo {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let mark = self.mark.unwrap_or(theme.logo_style.mark);
        let scale = window.scale_factor();
        let pixels = (window.box_length(self.side).as_f32() * scale).round();
        // As far from both edges, in whole pixels.
        let around = ((pixels - pixels * growth(pixels)) / 2.).round() / scale;
        let logo = div()
            .relative()
            .flex_none()
            .size(self.side)
            .rounded(self.side * CORNER)
            .bg(theme.logo)
            .child(
                svg()
                    .path(mark.path())
                    .absolute()
                    .inset(px(around))
                    .text_color(theme.on_logo),
            );
        self.usage.props(|| format!("mark={mark:?}")).tag(logo)
    }
}

/// The logo in a number of pixels.
pub struct LogoPicture(Pixmap);

impl LogoPicture {
    /// `None` only without any pixels.
    pub fn new(paint: LogoPaint, side: u32) -> Option<Self> {
        static SQUARE: LazyLock<Tree> = LazyLock::new(|| {
            parsed(&format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {GRID} {GRID}"><rect width="{GRID}" height="{GRID}" rx="{}"/></svg>"#,
                GRID * CORNER,
            ))
        });
        let mark = parsed(paint.mark.source());
        let mark = coverage(&mark, side, place(&mark, side)?)?;
        let mut picture = coverage(&SQUARE, side, Placed::plain(side))?;
        let [_, ground @ ..] = paint.ground.to_be_bytes();
        let [_, ink @ ..] = paint.ink.to_be_bytes();
        for (pixel, mark) in picture.pixels_mut().iter_mut().zip(mark.pixels()) {
            let part = f32::from(mark.alpha()) / 255.;
            let mix = |at: usize| {
                let (from, to) = (f32::from(ground[at]), f32::from(ink[at]));
                (from + (to - from) * part).round() as u8
            };
            let color = ColorU8::from_rgba(mix(0), mix(1), mix(2), pixel.alpha());
            *pixel = color.premultiply();
        }
        Some(Self(picture))
    }

    /// Row by row, the colours not multiplied by the opacity: as the system
    /// wants it.
    pub fn bgra(&self) -> impl ExactSizeIterator<Item = [u8; 4]> {
        self.0.pixels().iter().map(|pixel| {
            let color = pixel.demultiply();
            [color.blue(), color.green(), color.red(), color.alpha()]
        })
    }

    pub fn png(&self) -> Vec<u8> {
        self.0
            .encode_png()
            .expect("pixels in memory become a file in memory")
    }
}

fn parsed(source: &str) -> Tree {
    Tree::from_str(source, &Options::default(), &Resolvers::default())
        .expect("the drawings are part of the program")
}

/// Where a drawing goes: how many pixels one unit of its grid has, and where
/// the middle of the grid is.
#[derive(Debug, Clone, Copy)]
struct Placed {
    scale: f32,
    middle: [f32; 2],
}

impl Placed {
    fn plain(side: u32) -> Self {
        let side = side as f32;
        Self {
            scale: side / GRID,
            middle: [side / 2.; 2],
        }
    }
}

/// The drawing in black; only the opacity counts.
fn coverage(drawing: &Tree, side: u32, placed: Placed) -> Option<Pixmap> {
    let Placed {
        scale,
        middle: [x, y],
    } = placed;
    let mut picture = Pixmap::new(side, side)?;
    let to_corner = GRID / 2. * scale;
    let transform = Transform::from_row(scale, 0., 0., scale, x - to_corner, y - to_corner);
    resvg::render(drawing, transform, &mut picture.as_mut());
    Some(picture)
}

/// Where a mark is clearest. On a small picture its edges should be those of
/// pixels, so a few sizes are tried. It hardly leaves the middle for that: a
/// pixel more on one side is seen at once.
fn place(mark: &Tree, side: u32) -> Option<Placed> {
    /// To either side, in sixteenths of a pixel.
    const SHIFTS: i8 = 2;
    /// To either side, in hundredths of the size it has on the grid.
    const SIZES: i8 = 8;
    let plain = Placed::plain(side);
    if side as f32 >= LARGE {
        return Some(plain);
    }
    let mut best = (f32::MIN, plain);
    for step in -SIZES..=SIZES {
        let mut placed = Placed {
            scale: plain.scale * (growth(side as f32) + f32::from(step) * 0.01),
            ..plain
        };
        // How clear the upright edges are does not depend on the height, so
        // one direction can be found after the other.
        for axis in 0..2 {
            let from = placed;
            let mut clearest = f32::MIN;
            for shift in -SHIFTS..=SHIFTS {
                let mut tried = from;
                tried.middle[axis] += f32::from(shift) / 16.;
                // A larger one has longer edges, which are no clearer for that.
                let clear = clearness(&coverage(mark, side, tried)?) / tried.scale;
                if clear > clearest {
                    (clearest, placed) = (clear, tried);
                }
            }
            if clearest > best.0 {
                best = (clearest, placed);
            }
        }
    }
    Some(best.1)
}

/// How hard the edges are. The upright ones count more: they are what the
/// marks are made of.
fn clearness(picture: &Pixmap) -> f32 {
    const UPRIGHT: f32 = 2.;
    let side = picture.width() as usize;
    let pixels = picture.pixels();
    let steps = |by: usize| {
        let pairs = pixels.iter().zip(&pixels[by..]);
        pairs
            .map(|(one, next)| (f32::from(one.alpha()) - f32::from(next.alpha())).powi(2))
            .sum::<f32>()
    };
    UPRIGHT * steps(1) + steps(side)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ColorScheme;

    #[test]
    fn a_light_ground_gets_a_dark_mark() {
        let ink = |ground| LogoPaint::new(Mark::Repeat, ground).ink;
        for scheme in ColorScheme::ALL {
            assert_eq!(ink(scheme.accent), 0xffffff, "{}", scheme.id);
        }
        assert_eq!(ink(0x000000), 0xffffff);
        for light in [0xffffff, 0xffe04a, 0xa8e6cf, 0xb0b0b0] {
            let dark = ink(light);
            assert_ne!(dark, 0xffffff, "{light:06x}");
            assert!(contrast(dark, light) > 4.5, "{light:06x}");
        }
    }

    #[test]
    fn every_mark_can_be_told_in_every_size() {
        for &mark in Mark::ALL {
            for side in [16, 20, 24, 32, 48] {
                let paint = LogoPaint::new(mark, 0xf0556a);
                let picture = LogoPicture::new(paint, side).unwrap();
                let pixels: Vec<_> = picture.bgra().collect();
                assert_eq!(pixels.len(), (side * side) as usize);
                let count = |wanted: [u8; 4]| pixels.iter().filter(|it| **it == wanted).count();
                let (ink, ground) = (count([0xff; 4]), count([0x6a, 0x55, 0xf0, 0xff]));
                let part = |count: usize| count as f32 / pixels.len() as f32;
                assert!(part(ink) > 0.04, "{mark:?} {side}: {ink}");
                assert!(part(ground) > 0.4, "{mark:?} {side}: {ground}");
                assert_eq!(pixels[0][3], 0, "the corners are round");
            }
        }
    }

    #[test]
    fn there_is_no_picture_without_pixels() {
        assert!(LogoPicture::new(LogoPaint::new(Mark::Rest, 0), 0).is_none());
    }
}
