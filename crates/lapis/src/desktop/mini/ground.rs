//! What the card of the mini player is made of: the cover of what plays,
//! blurred. A window of its own cannot see what is behind it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, ImageFrame, RenderImage, Task};
use image::{RgbaImage, imageops, imageops::FilterType};
use lapis_model::Artwork;
use lapis_ui::Palette;

use crate::{artwork, now::Now, services::services};

/// How long one takes to turn into the next.
pub const TURN: Duration = Duration::from_millis(700);
/// The side of the copy that is blurred, and of the pictures made of it.
const SMALL: u32 = 64;
const SIDE: u32 = 256;
/// What is asked for.
const ASKED: u32 = 300;

/// A blur of the whole cover, by the share of it that is seen.
struct Blur {
    /// In pixels of the small copy.
    sigma: f32,
    saturation: f32,
    shown: f32,
}

/// Behind everything.
const GROUND: Blur = Blur {
    sigma: 3.6,
    saturation: 1.5,
    shown: 0.735,
};
/// Below the words on the cover.
const FOG: Blur = Blur {
    sigma: 2.6,
    saturation: 1.3,
    shown: 0.862,
};

/// Made of one cover.
#[derive(Clone)]
pub struct Paper {
    pub ground: Arc<RenderImage>,
    pub fog: Arc<RenderImage>,
    pub palette: Palette,
}

impl Paper {
    /// It takes a while.
    fn of_file(file: &[u8]) -> Option<Self> {
        let picture = image::load_from_memory(file).ok()?;
        let small = picture.resize_to_fill(SMALL, SMALL, FilterType::Triangle);
        Self::of(small.into_rgba8())
    }

    /// For what has no picture.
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
    for pixel in large.pixels_mut() {
        let [r, g, b, _] = pixel.0.map(f32::from);
        let grey = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        for part in &mut pixel.0[..3] {
            *part = (grey + (f32::from(*part) - grey) * blur.saturation).clamp(0., 255.) as u8;
        }
    }
    let frame = ImageFrame::from_bgra(SIDE, SIDE, bgra(large), Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}

fn bgra(picture: RgbaImage) -> Vec<u8> {
    let mut pixels = picture.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

/// What a paper is of: a picture, or what stands in for one.
type Of = Option<(Artwork, u64)>;

/// The paper of what plays, and that of what played before until it has faded.
#[derive(Default)]
pub struct Ground {
    of: Option<Of>,
    now: Option<Paper>,
    before: Option<Paper>,
    since: Option<Instant>,
    making: Option<Task<()>>,
}

impl Ground {
    pub fn now(&self) -> Option<&Paper> {
        self.now.as_ref()
    }

    /// The one before, and since when it goes.
    pub fn leaving(&self) -> Option<(&Paper, Instant)> {
        self.before.as_ref().zip(self.since)
    }

    pub fn palette(&self) -> Palette {
        self.now.as_ref().map_or(Palette::NEUTRAL, |it| it.palette)
    }

    /// Call when that may have changed.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        let of = match Now::get(cx) {
            Some(now) => Some((now.artwork.clone(), now.seed)),
            // Its details are on their way.
            None if services(cx).playback.read(cx).track().is_some() => return,
            None => None,
        };
        if self.of.as_ref() == Some(&of) {
            return;
        }
        self.of = Some(of.clone());
        let file = match &of {
            Some((artwork, _)) if *artwork != Artwork::None => {
                Some(artwork::file(artwork, ASKED, cx))
            }
            _ => None,
        };
        let stands_in = match of {
            Some((_, seed)) => Palette::from_seed(seed),
            None => Palette::NEUTRAL,
        };
        let work = cx.background_spawn(async move {
            let file = match file {
                Some(file) => file.await.ok(),
                None => None,
            };
            let made = file.and_then(|file| Paper::of_file(&file));
            made.or_else(|| Paper::of_palette(stands_in))
        });
        self.making = Some(cx.spawn(async move |this, cx| {
            let paper = work.await;
            let _ = this.update(cx, |this, cx| this.take(paper, cx));
        }));
    }

    fn take(&mut self, paper: Option<Paper>, cx: &mut Context<Self>) {
        self.forget(cx);
        self.before = std::mem::replace(&mut self.now, paper);
        self.since = Some(Instant::now());
        cx.notify();
    }

    /// Lets go of the one before.
    pub fn forget(&mut self, cx: &mut Context<Self>) {
        if let Some(before) = self.before.take() {
            cx.drop_image(before.ground, None);
            cx.drop_image(before.fog, None);
        }
        self.since = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_paper_keeps_the_colours_of_its_cover() {
        let red = RgbaImage::from_pixel(SMALL, SMALL, image::Rgba([200, 40, 40, 255]));
        let paper = Paper::of(red).expect("a paper");
        let pixels = paper.ground.as_bytes(0).expect("a picture");
        let middle = &pixels[(SIDE * SIDE * 2 + SIDE * 2) as usize..][..4];
        // More of the same colour, in BGRA.
        assert!(
            middle[2] > 200 && middle[0] < 40 && middle[3] == 255,
            "{middle:?}"
        );
        assert!(paper.palette.vibrant.0[0] > 0.7);
    }
}
