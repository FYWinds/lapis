//! Pictures: asked for when something that shows them is drawn, made exactly
//! as large as they are drawn, and forgotten when many others came since.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, EntityId, ImageFrame, Pixels, RenderImage, Window};
use image::imageops::FilterType;
use lapis_model::{Answer, Artwork};
use lapis_ui::{CoverArt, Palette};

use crate::services::services;

/// Gets the file behind the address of a picture, about so many pixels wide.
pub type LoadPicture = fn(Arc<str>, u32) -> Answer<Vec<u8>>;

/// Files asked for at the same time.
const AT_ONCE: usize = 6;
/// What was not drawn for this long is not worth starting any more.
const STALE: Duration = Duration::from_millis(400);
/// How much memory decoded pictures may take.
const ROOM: usize = 96 << 20;
/// The side of the copy the colours are taken from.
const SAMPLE: u32 = 48;

type Key = (Arc<str>, u32);

enum Slot {
    /// Waits to be asked for: last wanted then, by these views.
    Wanted {
        at: Instant,
        by: Vec<EntityId>,
    },
    Asked {
        by: Vec<EntityId>,
    },
    Ready {
        picture: Arc<RenderImage>,
        used: u64,
    },
    Failed,
}

/// The pictures in memory.
pub struct ArtworkCache {
    load: LoadPicture,
    slots: HashMap<Key, Slot>,
    palettes: HashMap<Arc<str>, Palette>,
    loading: usize,
    bytes: usize,
    /// Counts uses, to tell which picture was not used the longest.
    clock: u64,
}

struct Decoded {
    picture: Arc<RenderImage>,
    palette: Palette,
}

fn decode(file: &[u8], pixels: u32) -> Option<Decoded> {
    let picture = image::load_from_memory(file).ok()?.into_rgba8();
    // Not every picture is square; the middle of it is shown.
    let side = picture.width().min(picture.height());
    let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
    let middle = image::imageops::crop_imm(&picture, x, y, side, side);
    let to_bgra = |mut pixels: Vec<u8>| {
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        pixels
    };
    let sample = image::imageops::thumbnail(&*middle, SAMPLE, SAMPLE);
    let palette = Palette::from_bgra(&to_bgra(sample.into_raw()));
    let exact = image::imageops::resize(&*middle, pixels, pixels, FilterType::CatmullRom);
    let frame =
        ImageFrame::from_bgra(pixels, pixels, to_bgra(exact.into_raw()), Duration::ZERO).ok()?;
    let picture = Arc::new(RenderImage::from_frames([frame]));
    Some(Decoded { picture, palette })
}

impl ArtworkCache {
    pub fn new(load: LoadPicture) -> Self {
        Self {
            load,
            slots: HashMap::new(),
            palettes: HashMap::new(),
            loading: 0,
            bytes: 0,
            clock: 0,
        }
    }

    fn get(
        &mut self,
        address: &Arc<str>,
        pixels: u32,
        view: EntityId,
        cx: &mut Context<Self>,
    ) -> Option<CoverArt> {
        self.clock += 1;
        let wait = |by: &mut Vec<EntityId>| {
            if !by.contains(&view) {
                by.push(view);
            }
        };
        match self.slots.get_mut(&(address.clone(), pixels)) {
            Some(Slot::Ready { picture, used }) => {
                *used = self.clock;
                return Some(CoverArt::Picture(picture.clone()));
            }
            Some(Slot::Failed) => return None,
            Some(Slot::Asked { by }) => wait(by),
            Some(Slot::Wanted { at, by }) => {
                *at = Instant::now();
                wait(by);
            }
            None => {
                let slot = Slot::Wanted {
                    at: Instant::now(),
                    by: vec![view],
                };
                self.slots.insert((address.clone(), pixels), slot);
            }
        }
        self.start(cx);
        Some(CoverArt::Loading)
    }

    /// Asks for what is wanted, the latest first, as far as there is room.
    fn start(&mut self, cx: &mut Context<Self>) {
        while self.loading < AT_ONCE {
            let now = Instant::now();
            let latest = self
                .slots
                .iter()
                .filter_map(|(key, slot)| match slot {
                    Slot::Wanted { at, .. } => Some((*at, key)),
                    _ => None,
                })
                .max_by_key(|(at, _)| *at)
                .map(|(at, key)| (at, key.clone()));
            let Some((at, key)) = latest else {
                return;
            };
            if now - at > STALE {
                // The rest was scrolled past even longer ago. Whoever shows
                // one of them again asks again.
                self.slots
                    .retain(|_, slot| !matches!(slot, Slot::Wanted { .. }));
                return;
            }
            let Some(slot) = self.slots.get_mut(&key) else {
                return;
            };
            if let Slot::Wanted { by, .. } = slot {
                *slot = Slot::Asked {
                    by: std::mem::take(by),
                };
            }
            self.loading += 1;
            let file = (self.load)(key.0.clone(), key.1);
            cx.spawn(async move |this, cx| {
                let pixels = key.1;
                let decoded = cx
                    .background_spawn(async move { decode(&file.await.ok()?, pixels) })
                    .await;
                let _ = this.update(cx, |this, cx| this.finish(key, decoded, cx));
            })
            .detach();
        }
    }

    fn finish(&mut self, key: Key, decoded: Option<Decoded>, cx: &mut Context<Self>) {
        self.loading -= 1;
        self.clock += 1;
        let slot = match decoded {
            Some(Decoded { picture, palette }) => {
                self.palettes.insert(key.0.clone(), palette);
                self.bytes += size_of(key.1);
                Slot::Ready {
                    picture,
                    used: self.clock,
                }
            }
            None => Slot::Failed,
        };
        if let Some(Slot::Asked { by }) = self.slots.insert(key, slot) {
            for view in by {
                App::notify(cx, view);
            }
        }
        self.make_room(cx);
        self.start(cx);
    }

    /// Lets go of what was not used the longest.
    fn make_room(&mut self, cx: &mut Context<Self>) {
        if self.bytes <= ROOM {
            return;
        }
        let mut used: Vec<(u64, Key)> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| match slot {
                Slot::Ready { used, .. } => Some((*used, key.clone())),
                _ => None,
            })
            .collect();
        used.sort_unstable_by_key(|(used, _)| *used);
        for (_, key) in used {
            // Some at a time, so this does not happen for every new picture.
            if self.bytes <= ROOM * 3 / 4 {
                break;
            }
            self.bytes -= size_of(key.1);
            if let Some(Slot::Ready { picture, .. }) = self.slots.remove(&key) {
                cx.drop_image(picture, None);
            }
        }
    }
}

fn size_of(pixels: u32) -> usize {
    (pixels * pixels * 4) as usize
}

/// The picture to draw `size` wide now. `seed` colours what stands in for one
/// that does not exist. The view being drawn is drawn again when it arrives.
pub fn cover(
    artwork: &Artwork,
    seed: u64,
    size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> CoverArt {
    let Artwork::Remote(address) = artwork else {
        return CoverArt::Seed(seed);
    };
    let pixels = (size.as_f32() * window.scale_factor()).round() as u32;
    let view = window.current_view();
    let cache = services(cx).artwork.clone();
    cache
        .update(cx, |cache, cx| cache.get(address, pixels, view, cx))
        .unwrap_or(CoverArt::Seed(seed))
}

/// The colours of a picture, once it was drawn in any size.
pub fn palette(artwork: &Artwork, seed: u64, cx: &App) -> Option<Palette> {
    match artwork {
        Artwork::None => Some(Palette::from_seed(seed)),
        Artwork::Remote(address) => services(cx).artwork.read(cx).palettes.get(address).copied(),
    }
}
