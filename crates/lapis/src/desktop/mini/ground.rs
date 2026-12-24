//! The background of the mini player card: a blurred copy of the current cover.
//! A separate window has no access to what is behind it.

use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, RenderImage};
use image::{RgbaImage, imageops, imageops::FilterType};
use lapis_ui::Palette;

use crate::data::baking::{Baked, Bakery, bgra, finished, tune};
use crate::playing::now::Now;
use crate::services::services;

/// How long one background takes to fade into the next.
pub const TURN: Duration = Duration::from_millis(700);
/// Side length of the copy that is blurred, and of the resulting images.
const SMALL: u32 = 64;
const SIDE: u32 = 256;

/// The whole cover is blurred, then cropped to the `shown` fraction of its side.
struct Blur {
    /// In pixels of the small copy.
    sigma: f32,
    saturation: f32,
    shown: f32,
}

/// Behind the whole card.
const GROUND: Blur = Blur {
    sigma: 3.6,
    saturation: 1.5,
    shown: 0.735,
};
/// Behind the text on the cover.
const FOG: Blur = Blur {
    sigma: 2.6,
    saturation: 1.3,
    shown: 0.862,
};

/// The background images made from one cover.
pub struct Paper {
    pub ground: Arc<RenderImage>,
    pub fog: Arc<RenderImage>,
    pub palette: Palette,
}

impl Baked for Paper {
    fn of_file(file: &[u8]) -> Option<Self> {
        let picture = image::load_from_memory(file).ok()?;
        let small = picture.resize_to_fill(SMALL, SMALL, FilterType::Triangle);
        Self::of(small.into_rgba8())
    }

    fn of_palette(palette: Palette) -> Option<Self> {
        const ACROSS: u32 = 5;
        let colors = palette.mesh.iter().flat_map(|color| {
            let [r, g, b] = color.0.map(|part| (part * 255.).round() as u8);
            [r, g, b, 0xff]
        });
        let rows = palette.mesh.len() as u32 / ACROSS;
        let mesh = RgbaImage::from_raw(ACROSS, rows, colors.collect())?;
        let mut paper = Self::of(imageops::resize(&mesh, SMALL, SMALL, FilterType::Triangle))?;
        paper.palette = palette;
        Some(paper)
    }

    fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>> {
        [&self.ground, &self.fog].into_iter()
    }
}

impl Paper {
    fn of(small: RgbaImage) -> Option<Self> {
        let (ground, fog) = (picture(&small, &GROUND)?, picture(&small, &FOG)?);
        Some(Self {
            ground,
            fog,
            palette: Palette::from_bgra(&bgra(small)),
        })
    }
}

fn picture(small: &RgbaImage, blur: &Blur) -> Option<Arc<RenderImage>> {
    let blurred = imageops::blur(small, blur.sigma);
    let side = (SMALL as f32 * blur.shown).round() as u32;
    let edge = (SMALL - side) / 2;
    let seen = imageops::crop_imm(&blurred, edge, edge, side, side);
    let mut large = imageops::resize(&*seen, SIDE, SIDE, FilterType::CatmullRom);
    tune(&mut large, blur.saturation, 1.);
    finished(large)
}

pub type Ground = Bakery<Paper>;

impl Ground {
    pub fn palette(&self) -> Palette {
        self.now().map_or(Palette::NEUTRAL, |it| it.palette)
    }

    /// Call when the current track may have changed.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let now = Now::get(cx);
        // The details of the track are still loading.
        if now.is_none() && services(cx).playback.read(cx).track().is_some() {
            return;
        }
        self.bake(now.map(|now| (now.artwork, now.seed)), cx);
    }
}
