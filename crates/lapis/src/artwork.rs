//! Pictures: asked for when something that shows them is drawn, made exactly
//! as large as they are drawn, given up when that is scrolled away, and
//! forgotten when many others came since.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use gpui::{
    App, AppContext as _, Context, EntityId, ImageFrame, Pixels, RenderImage, Task, Window,
};
use image::imageops::FilterType;
use lapis_model::{Answer, Artwork, Error, ErrorKind, FileId};
use lapis_ui::{CoverArt, IconName, Palette};

use crate::services::services;

/// Files asked for at the same time.
const AT_ONCE: usize = 6;
/// When a view was drawn again for so long without a picture, it no longer
/// shows it.
const GONE: Duration = Duration::from_millis(400);
/// What could not be loaded is asked for again after this long, if somebody
/// still wants it.
const AGAIN: Duration = Duration::from_secs(20);
/// How much memory decoded pictures may take.
const ROOM: usize = 96 << 20;
/// The side of the copy the colours are taken from.
const SAMPLE: u32 = 48;

type Key = (Artwork, u32);

/// The views that wait for a picture, and when each last drew it.
type Waiting = Vec<(EntityId, Instant)>;

enum Slot {
    Wanted(Waiting),
    Asked {
        by: Waiting,
        /// Dropping it gives up on the picture.
        _loading: Task<()>,
    },
    Ready {
        picture: Arc<RenderImage>,
        used: u64,
    },
    /// There is no such picture, or none before this time.
    Failed(Option<Instant>),
}

/// The pictures in memory.
pub struct ArtworkCache {
    slots: HashMap<Key, Slot>,
    palettes: HashMap<Artwork, Palette>,
    /// When a view last drew any picture.
    drawn: HashMap<EntityId, Instant>,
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

/// Gets the file of a picture that is drawn so many pixels wide.
pub fn file(artwork: &Artwork, pixels: u32, cx: &App) -> Answer<Bytes> {
    let engine = &services(cx).engine;
    let none = |what| Error::new(ErrorKind::NotFound, what);
    match artwork {
        Artwork::Remote(address) => engine.pictures().get(address, pixels),
        Artwork::File(id) => {
            let cover = engine.local_cover(*id);
            Box::pin(async move {
                let cover = cover.await?;
                cover
                    .map(Bytes::from)
                    .ok_or_else(|| none("the file has no cover"))
            })
        }
        Artwork::None => Box::pin(async move { Err(none("no picture")) }),
    }
}

/// Gets the file of a picture that is not to be cut to a square.
pub fn whole(artwork: &Artwork, cx: &App) -> Answer<Bytes> {
    match artwork {
        Artwork::Remote(address) => services(cx).engine.pictures().whole(address),
        Artwork::None | Artwork::File(_) => file(artwork, u32::MAX, cx),
    }
}

/// A picture for something that is not in the cache. It takes a while.
pub fn picture(file: &[u8], pixels: u32) -> Option<Arc<RenderImage>> {
    Some(decode(file, pixels)?.picture)
}

/// The middle of a picture as the service takes it for a cover.
pub fn square_jpeg(file: &[u8]) -> Option<Bytes> {
    const SIDE: u32 = 800;
    let picture = image::load_from_memory(file).ok()?;
    let side = picture.width().min(picture.height()).min(SIDE);
    let square = picture.resize_to_fill(side, side, FilterType::CatmullRom);
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(&square.into_rgb8())
        .ok()?;
    Some(jpeg.into())
}

impl ArtworkCache {
    pub fn new() -> Self {
        Self {
            slots: HashMap::new(),
            palettes: HashMap::new(),
            drawn: HashMap::new(),
            loading: 0,
            bytes: 0,
            clock: 0,
        }
    }

    fn get(
        &mut self,
        artwork: &Artwork,
        pixels: u32,
        view: EntityId,
        cx: &mut Context<Self>,
    ) -> Option<CoverArt> {
        self.clock += 1;
        let now = Instant::now();
        self.drawn.insert(view, now);
        let wait = |by: &mut Waiting| match by.iter_mut().find(|(other, _)| *other == view) {
            Some((_, at)) => *at = now,
            None => by.push((view, now)),
        };
        let key = (artwork.clone(), pixels);
        match self.slots.get_mut(&key) {
            Some(Slot::Ready { picture, used }) => {
                *used = self.clock;
                return Some(CoverArt::Picture(picture.clone()));
            }
            Some(Slot::Failed(until)) => {
                if until.is_none_or(|until| now < until) {
                    return None;
                }
                self.slots.insert(key, Slot::Wanted(vec![(view, now)]));
            }
            Some(Slot::Asked { by, .. } | Slot::Wanted(by)) => wait(by),
            None => {
                self.slots.insert(key, Slot::Wanted(vec![(view, now)]));
            }
        }
        self.start(cx);
        Some(CoverArt::Loading)
    }

    /// Gives up on what nobody shows any more.
    fn give_up(&mut self) {
        let (drawn, loading) = (&self.drawn, &mut self.loading);
        let mut waits = false;
        self.slots.retain(|_, slot| {
            let (by, is_asked) = match slot {
                Slot::Wanted(by) => (by, false),
                Slot::Asked { by, .. } => (by, true),
                Slot::Ready { .. } | Slot::Failed(_) => return true,
            };
            by.retain(|(view, at)| drawn.get(view).is_some_and(|last| *last - *at <= GONE));
            let stays = !by.is_empty();
            *loading -= usize::from(is_asked && !stays);
            waits |= stays;
            stays
        });
        if !waits {
            self.drawn.clear();
        }
    }

    /// These files are back, and may have the picture they could not give.
    pub fn retry(&mut self, files: &[FileId]) {
        self.slots
            .retain(|(artwork, _), slot| match (artwork, slot) {
                (Artwork::File(id), Slot::Failed(_)) => !files.contains(id),
                _ => true,
            });
    }

    /// Asks for what is wanted, the latest first, as far as there is room.
    fn start(&mut self, cx: &mut Context<Self>) {
        self.give_up();
        while self.loading < AT_ONCE {
            let latest = self
                .slots
                .iter()
                .filter_map(|(key, slot)| match slot {
                    Slot::Wanted(by) => Some((by.iter().map(|(_, at)| *at).max(), key)),
                    _ => None,
                })
                .max_by_key(|(at, _)| *at)
                .map(|(_, key)| key.clone());
            let Some(key) = latest else {
                return;
            };
            let Some(Slot::Wanted(by)) = self.slots.remove(&key) else {
                return;
            };
            self.loading += 1;
            let asked = key.clone();
            let file = file(&key.0, key.1, cx);
            let loading = cx.spawn(async move |this, cx| {
                let pixels = asked.1;
                let decoded = cx.background_spawn(async move {
                    let file = file.await?;
                    let nonsense = || Error::new(ErrorKind::Protocol, "not a picture");
                    decode(&file, pixels).ok_or_else(nonsense)
                });
                let decoded = decoded.await;
                let _ = this.update(cx, |this, cx| this.finish(asked, decoded, cx));
            });
            let slot = Slot::Asked {
                by,
                _loading: loading,
            };
            self.slots.insert(key, slot);
        }
    }

    fn finish(&mut self, key: Key, decoded: Result<Decoded, Error>, cx: &mut Context<Self>) {
        self.loading -= 1;
        self.clock += 1;
        let (artwork, pixels) = &key;
        let slot = match decoded {
            Ok(Decoded { picture, palette }) => {
                self.palettes.insert(artwork.clone(), palette);
                self.bytes += size_of(*pixels);
                Slot::Ready {
                    picture,
                    used: self.clock,
                }
            }
            Err(error) => {
                log::debug!("a picture: {error}");
                if let (Artwork::Remote(address), ErrorKind::Protocol) = (artwork, error.kind) {
                    services(cx).engine.pictures().forget(address, *pixels);
                }
                let is_final = matches!(error.kind, ErrorKind::NotFound | ErrorKind::Protocol);
                Slot::Failed((!is_final).then(|| Instant::now() + AGAIN))
            }
        };
        if let Some(Slot::Asked { by, _loading }) = self.slots.insert(key, slot) {
            // This is the end of that task, which must not be dropped while it
            // runs.
            _loading.detach();
            for (view, _) in by {
                App::notify(cx, view);
            }
        }
        cx.notify();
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
/// that does not exist; with zero nobody knows what it belongs to, and that has
/// no colour. The view being drawn is drawn again when it arrives.
pub fn cover(
    artwork: &Artwork,
    seed: u64,
    size: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> CoverArt {
    let without = if seed == 0 {
        CoverArt::Sign(IconName::Disc)
    } else {
        CoverArt::Seed(seed)
    };
    if *artwork == Artwork::None {
        return without;
    }
    let pixels = (size.as_f32() * window.scale_factor()).round() as u32;
    let view = window.current_view();
    let cache = services(cx).artwork.clone();
    cache
        .update(cx, |cache, cx| cache.get(artwork, pixels, view, cx))
        .unwrap_or(without)
}

/// A picture that something else shows already, in the largest size there is of
/// it. For small drawings that are not worth asking for anything.
pub fn held(artwork: &Artwork, cx: &App) -> Option<Arc<RenderImage>> {
    let cache = services(cx).artwork.read(cx);
    let of_it = cache.slots.iter().filter(|((it, _), _)| it == artwork);
    let ready = of_it.filter_map(|((_, pixels), slot)| match slot {
        Slot::Ready { picture, .. } => Some((*pixels, picture)),
        _ => None,
    });
    let largest = ready.max_by_key(|(pixels, _)| *pixels);
    largest.map(|(_, picture)| picture.clone())
}

/// The colours of a picture, once it was drawn in any size.
pub fn palette(artwork: &Artwork, seed: u64, cx: &App) -> Option<Palette> {
    match artwork {
        Artwork::None => (seed != 0).then(|| Palette::from_seed(seed)),
        _ => services(cx).artwork.read(cx).palettes.get(artwork).copied(),
    }
}
