//! The logo: a mark on a rounded square. The marks are our own and not part of
//! the icon set.
//!
//! Inside a window it is a component. The system needs bitmaps, which are
//! rendered here for each size, because a large one looks blurry when scaled
//! down.

use std::sync::LazyLock;

use gpui::{App, IntoElement, Pixels, RenderOnce, Window, div, prelude::*, px, svg};
use resvg::tiny_skia::{ColorU8, Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

use crate::{ActiveTheme, ComponentMeta, ComponentUse, component_meta};

static META: ComponentMeta = component_meta!("Logo");

macro_rules! marks {
    ($($variant:ident => $file:literal),+ $(,)?) => {
        /// The mark on the logo.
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

/// The SVG at a path, for the application's asset source.
pub(crate) fn asset(path: &str) -> Option<&'static [u8]> {
    let mark = Mark::ALL.iter().find(|mark| mark.path() == path)?;
    Some(mark.source().as_bytes())
}

/// The logo settings chosen by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LogoStyle {
    pub mark: Mark,
    /// `0xRRGGBB`, or `None` for the accent color.
    pub ground: Option<u32>,
}

/// A mark with its colors as `0xRRGGBB`.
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

/// White, or dark if white does not have enough contrast with the ground.
fn ink_on(ground: u32) -> u32 {
    const WHITE: u32 = 0xffffff;
    const DARK: u32 = 0x18181c;
    /// Minimum contrast that WCAG requires for graphics. White meets it on every
    /// accent color.
    const ENOUGH: f32 = 3.;
    if contrast(WHITE, ground) >= ENOUGH {
        WHITE
    } else {
        DARK
    }
}

/// The contrast ratio from 1 to 21, as defined by WCAG.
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

/// Corner radius as a fraction of the side length.
const CORNER: f32 = 0.27;
/// Side length of the grid the marks are drawn on.
const GRID: f32 = 64.;
/// From this size in pixels, the mark is not enlarged.
const LARGE: f32 = 48.;
/// How much the mark is enlarged on small logos, from 16 pixels to [`LARGE`].
const GROWN: [f32; 2] = [1.25, 1.15];

fn growth(pixels: f32) -> f32 {
    if pixels >= LARGE {
        return 1.;
    }
    let along = ((pixels - 16.) / (LARGE - 16.)).max(0.);
    GROWN[0] + (GROWN[1] - GROWN[0]) * along
}

/// The logo chosen by the user, or another mark in the same colors.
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
        // The same margin on both sides, in whole pixels.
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

/// The logo as a bitmap.
pub struct LogoPicture(Pixmap);

impl LogoPicture {
    /// Returns `None` only if `side` is 0.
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

    /// The pixels row by row, without premultiplied alpha, as the system expects
    /// them.
    pub fn bgra(&self) -> impl ExactSizeIterator<Item = [u8; 4]> {
        self.0.pixels().iter().map(|pixel| {
            let color = pixel.demultiply();
            [color.blue(), color.green(), color.red(), color.alpha()]
        })
    }

    pub fn png(&self) -> Vec<u8> {
        self.0
            .encode_png()
            .expect("encoding a PNG in memory should not fail")
    }
}

fn parsed(source: &str) -> Tree {
    Tree::from_str(source, &Options::default(), &Resolvers::default())
        .expect("the embedded drawings should be valid SVG")
}

/// Placement of a drawing: the number of pixels per grid unit, and the position
/// of the grid's center.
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

/// Renders the drawing in black; only the alpha channel is used.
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

/// Finds the placement in which a mark is sharpest. In a small bitmap its edges
/// should fall on pixel boundaries, so several sizes and offsets are tried. The
/// offsets are small, because being one pixel off-center is noticeable.
fn place(mark: &Tree, side: u32) -> Option<Placed> {
    /// Offsets in each direction, in sixteenths of a pixel.
    const SHIFTS: i8 = 2;
    /// Size steps in each direction, in hundredths of the mark's grid size.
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
        // The sharpness of vertical edges does not depend on the vertical
        // position, so the two axes can be searched one after the other.
        for axis in 0..2 {
            let from = placed;
            let mut clearest = f32::MIN;
            for shift in -SHIFTS..=SHIFTS {
                let mut tried = from;
                tried.middle[axis] += f32::from(shift) / 16.;
                // Larger marks have longer edges, but those are not sharper.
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

/// How sharp the edges are. Vertical edges count more, because the marks mostly
/// consist of them.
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
