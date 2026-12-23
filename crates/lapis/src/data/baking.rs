//! Pictures made of a cover, once for each: blurred so much that they can be
//! small, for what is behind a page or a card.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Context, ImageFrame, RenderImage, Task};
use image::RgbaImage;
use lapis_model::Artwork;
use lapis_ui::Palette;

use crate::data::artwork;

/// The side of the cover that is asked for when there is none on the disk.
const ASKED: u32 = 300;

/// What is made of one cover. All of it takes a while.
pub trait Baked: Send + Sync + Sized + 'static {
    fn of_file(file: &[u8]) -> Option<Self>;
    /// For what has no cover: from the colours that stand in for one.
    fn of_palette(palette: Palette) -> Option<Self>;
    fn images(&self) -> impl Iterator<Item = &Arc<RenderImage>>;
}

/// A cover, or the number of what stands in for one.
type Of = (Artwork, u64);

/// What was made of the latest cover, and of the one before for as long as that
/// fades.
pub struct Bakery<T> {
    of: Option<Option<Of>>,
    now: Option<Arc<T>>,
    before: Option<Arc<T>>,
    changed: Option<Instant>,
    baking: Task<()>,
}

impl<T> Default for Bakery<T> {
    fn default() -> Self {
        Self {
            of: None,
            now: None,
            before: None,
            changed: None,
            baking: Task::ready(()),
        }
    }
}

impl<T: Baked> Bakery<T> {
    pub fn now(&self) -> Option<&Arc<T>> {
        self.now.as_ref()
    }

    /// The one before, and since when it goes.
    pub fn leaving(&self) -> Option<(&Arc<T>, Instant)> {
        self.before.as_ref().zip(self.changed)
    }

    /// Goes over to this cover, or to none.
    pub fn bake(&mut self, of: Option<Of>, cx: &mut Context<Self>) {
        if self.of.as_ref() == Some(&of) {
            return;
        }
        let palette = of
            .as_ref()
            .map_or(Palette::NEUTRAL, |(_, seed)| Palette::from_seed(*seed));
        let file = of
            .as_ref()
            .map(|(artwork, _)| artwork::any_file(artwork, ASKED, cx));
        self.of = Some(of);
        let baked = cx.background_spawn(async move {
            let file = match file {
                Some(file) => file.await.ok(),
                None => None,
            };
            let made = file.and_then(|file| T::of_file(&file));
            made.or_else(|| T::of_palette(palette))
        });
        self.baking = cx.spawn(async move |this, cx| {
            let baked = baked.await.map(Arc::new);
            let _ = this.update(cx, |this, cx| {
                this.forget(cx);
                this.before = std::mem::replace(&mut this.now, baked);
                this.changed = Some(Instant::now());
                cx.notify();
            });
        });
    }

    /// Lets go of all there is, for one that goes itself.
    pub fn let_go(&mut self, cx: &mut App) {
        self.forget(cx);
        self.before = self.now.take();
        self.forget(cx);
    }

    /// Lets go of the one before.
    pub fn forget(&mut self, cx: &mut App) {
        let before = self.before.take();
        // Whoever still draws it in this frame has it in there already.
        for image in before.iter().flat_map(|baked| baked.images()) {
            cx.drop_image(image.clone(), None);
        }
    }
}

/// More or less colourful, and lighter or darker.
pub fn tune(picture: &mut RgbaImage, saturation: f32, brightness: f32) {
    for pixel in picture.pixels_mut() {
        let [r, g, b, _] = pixel.0.map(f32::from);
        let grey = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        for part in &mut pixel.0[..3] {
            *part = ((grey + (f32::from(*part) - grey) * saturation) * brightness) as u8;
        }
    }
}

/// The way round that gpui and [`Palette::from_bgra`] take the colours.
pub fn bgra(picture: RgbaImage) -> Vec<u8> {
    let mut pixels = picture.into_raw();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    pixels
}

/// `None` for a picture without a side.
pub fn finished(picture: RgbaImage) -> Option<Arc<RenderImage>> {
    let (width, height) = picture.dimensions();
    let frame = ImageFrame::from_bgra(width, height, bgra(picture), Duration::ZERO).ok()?;
    Some(Arc::new(RenderImage::from_frames([frame])))
}
