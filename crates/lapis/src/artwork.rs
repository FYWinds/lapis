//! Pictures: asked for when something that shows them is drawn, made exactly
//! as large as they are drawn, given up when that is scrolled away, and
//! forgotten when many others came since.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use gpui::{
    App, AppContext as _, Context, EntityId, ImageFrame, Pixels, RenderImage, Task, Window,
};
use image::imageops::FilterType;
use lapis_model::{AlbumRef, Answer, Artwork, Error, ErrorKind, FileId};
use lapis_ui::{CoverArt, IconName, Palette, Rgb};

use crate::services::services;

/// Files that come over the network at the same time.
const AT_ONCE: usize = 16;
/// And so many more that are larger than all of those: a cover that fills half
/// of the page does not wait for a shelf of small ones.
const LARGER: usize = 2;
/// Files of this machine that are read at the same time.
const READ_AT_ONCE: usize = 32;
/// When a view was drawn again for so long without a picture, it no longer
/// shows it.
const GONE: Duration = Duration::from_millis(400);
/// What could not be loaded is asked for again after these times, as most of it
/// is a connection that broke or a service that is busy.
const AGAIN: [Duration; 3] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];
/// And after that every so often, while it looks as if there were none.
const LATER: Duration = Duration::from_secs(20);
/// How much memory decoded pictures may take.
const ROOM: usize = 96 << 20;
/// The side of the copy the colours are taken from.
const SAMPLE: u32 = 48;

type Key = (Artwork, u32);

/// The views that wait for a picture, and when each last drew it.
type Waiting = Vec<(EntityId, Instant)>;

enum Slot {
    /// Somebody shows its place.
    Coming {
        by: Waiting,
        /// By `clock`, when it was drawn last.
        order: u64,
        stage: Stage,
    },
    Ready {
        picture: Arc<RenderImage>,
        used: u64,
    },
    /// It could not be had this time, and is asked for again soon.
    Failed(Waiting),
    /// There is no such picture.
    Missing,
}

/// Dropping a task gives up on the picture.
enum Stage {
    New,
    /// In what this machine has.
    Reading {
        _reading: Task<()>,
    },
    /// It is only in the network.
    Far,
    Loading {
        _loading: Task<()>,
    },
}

/// How far one is from being shown.
enum Seen {
    Ready(Arc<RenderImage>),
    Coming,
    /// It is asked for, but could not be had several times.
    Doubtful,
    Missing,
}

/// The pictures in memory.
pub struct ArtworkCache {
    slots: HashMap<Key, Slot>,
    /// How often in a row one could not be had.
    failures: HashMap<Key, usize>,
    palettes: HashMap<Artwork, Palette>,
    /// When a view last drew any picture.
    drawn: HashMap<EntityId, Instant>,
    /// Whether `start` runs once this frame is drawn.
    will_start: bool,
    /// When what was drawn since the last `start` was drawn: all of it at once.
    frame: Instant,
    bytes: usize,
    /// Counts uses, to tell which picture was not used the longest.
    clock: u64,
}

fn wait(by: &mut Waiting, view: EntityId, now: Instant) {
    match by.iter_mut().find(|(other, _)| *other == view) {
        Some((_, at)) => *at = now,
        None => by.push((view, now)),
    }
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

fn decoded(file: &[u8], pixels: u32) -> Result<Decoded, Error> {
    decode(file, pixels).ok_or_else(|| Error::new(ErrorKind::Protocol, "not a picture"))
}

/// A task must not be dropped by itself while it runs. One that is over does
/// not mind.
fn leave_running(stage: Stage) {
    match stage {
        Stage::Reading { _reading: task } | Stage::Loading { _loading: task } => task.detach(),
        Stage::New | Stage::Far => {}
    }
}

/// The file of a picture if this machine has it.
fn near(artwork: &Artwork, pixels: u32, cx: &App) -> Answer<Option<Bytes>> {
    match artwork {
        Artwork::Remote(address) => {
            let kept = services(cx).engine.pictures().kept_file(address, pixels);
            Box::pin(async move { Ok(kept.await) })
        }
        Artwork::None | Artwork::File(_) => {
            let file = file(artwork, pixels, cx);
            Box::pin(async move { file.await.map(Some) })
        }
    }
}

/// Gets the file of a picture that is drawn so many pixels wide.
pub fn file(artwork: &Artwork, pixels: u32, cx: &App) -> Answer<Bytes> {
    let engine = &services(cx).engine;
    let none = |what| Error::new(ErrorKind::NotFound, what);
    match artwork {
        Artwork::Remote(address) => engine.pictures().get(address, pixels),
        Artwork::File(id) => {
            let cover = engine.local().cover(*id);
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
            failures: HashMap::new(),
            palettes: HashMap::new(),
            drawn: HashMap::new(),
            will_start: false,
            frame: Instant::now(),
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
        if !self.will_start {
            self.frame = Instant::now();
        }
        let seen = self.look(&(artwork.clone(), pixels), view, self.frame);
        if matches!(seen, Seen::Coming | Seen::Doubtful) && !self.will_start {
            self.will_start = true;
            // Once everything was drawn it is known what is the largest of it.
            let this = cx.entity();
            cx.defer(move |cx| {
                this.update(cx, |this, cx| {
                    this.will_start = false;
                    this.start(cx);
                });
            });
        }
        match seen {
            Seen::Ready(picture) => Some(CoverArt::Picture(picture)),
            Seen::Coming => Some(CoverArt::Loading),
            Seen::Doubtful | Seen::Missing => None,
        }
    }

    /// A view shows this picture now, or would.
    fn look(&mut self, key: &Key, view: EntityId, now: Instant) -> Seen {
        self.clock += 1;
        self.drawn.insert(view, now);
        match self.slots.get_mut(key) {
            Some(Slot::Ready { picture, used }) => {
                *used = self.clock;
                return Seen::Ready(picture.clone());
            }
            Some(Slot::Missing) => return Seen::Missing,
            Some(Slot::Failed(by)) => wait(by, view, now),
            Some(Slot::Coming { by, order, .. }) => {
                wait(by, view, now);
                *order = self.clock;
            }
            None => {
                let slot = Slot::Coming {
                    by: vec![(view, now)],
                    order: self.clock,
                    stage: Stage::New,
                };
                self.slots.insert(key.clone(), slot);
            }
        }
        let failures = self.failures.get(key).copied().unwrap_or(0);
        if failures > AGAIN.len() {
            Seen::Doubtful
        } else {
            Seen::Coming
        }
    }

    /// Keeps those that wait for a picture and are asked about here, and gives
    /// up on what nobody waits for.
    fn keep(&mut self, mut waits: impl FnMut(EntityId, Instant) -> bool) {
        self.slots.retain(|_, slot| match slot {
            Slot::Coming { by, .. } => {
                by.retain(|(view, at)| waits(*view, *at));
                !by.is_empty()
            }
            Slot::Ready { .. } | Slot::Failed(_) | Slot::Missing => true,
        });
    }

    /// Gives up on what nobody shows any more.
    fn give_up(&mut self) {
        let drawn = std::mem::take(&mut self.drawn);
        let mut waits = false;
        self.keep(|view, at| {
            let stays = drawn.get(&view).is_some_and(|last| *last - at <= GONE);
            waits |= stays;
            stays
        });
        if waits {
            self.drawn = drawn;
        }
    }

    /// These files are back, and may have the picture they could not give.
    pub fn retry(&mut self, files: &[FileId]) {
        self.slots
            .retain(|(artwork, _), slot| match (artwork, slot) {
                (Artwork::File(id), Slot::Failed(_) | Slot::Missing) => !files.contains(id),
                _ => true,
            });
    }

    /// The network is back: nobody has to wait any longer.
    pub fn reconnected(&mut self, cx: &mut Context<Self>) {
        for view in self.forgive() {
            App::notify(cx, view);
        }
    }

    /// Forgets what could not be had. Gives the views that wait for it.
    fn forgive(&mut self) -> HashSet<EntityId> {
        let mut waiting = HashSet::new();
        self.failures.clear();
        self.slots.retain(|_, slot| {
            let Slot::Failed(by) = slot else {
                return true;
            };
            waiting.extend(by.iter().map(|(view, _)| *view));
            false
        });
        waiting
    }

    /// Another page came up. What was wanted before and is not wanted again soon
    /// went with the last one, and no longer keeps others waiting. A view that
    /// stayed, and had no reason to be drawn since, is drawn to say so.
    pub fn turn(&mut self, cx: &mut Context<Self>) {
        let turned = Instant::now();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(GONE).await;
            let _ = this.update(cx, |this, cx| {
                for view in this.leave(turned) {
                    App::notify(cx, view);
                }
                this.start(cx);
            });
        })
        .detach();
    }

    /// Forgets who wanted something before that and not since. Gives those
    /// views.
    fn leave(&mut self, turned: Instant) -> HashSet<EntityId> {
        let mut left = HashSet::new();
        self.keep(|view, at| {
            let stays = at >= turned;
            if !stays {
                left.insert(view);
            }
            stays
        });
        left
    }

    /// Of all in some stage the largest, of those what was on screen last, and
    /// of that the first on the page.
    fn first(&self, is_it: impl Fn(&Stage) -> bool) -> Option<Key> {
        let all = self.slots.iter().filter_map(|(key, slot)| match slot {
            Slot::Coming { by, order, stage } if is_it(stage) => {
                let at = by.iter().map(|(_, at)| *at).max();
                Some(((key.1, at, Reverse(*order)), key))
            }
            _ => None,
        });
        let first = all.max_by_key(|(rank, _)| *rank);
        first.map(|(_, key)| key.clone())
    }

    /// How large those in some stage are.
    fn sizes(&self, is_it: impl Fn(&Stage) -> bool) -> impl Iterator<Item = u32> {
        self.slots.iter().filter_map(move |((_, pixels), slot)| {
            matches!(slot, Slot::Coming { stage, .. } if is_it(stage)).then_some(*pixels)
        })
    }

    /// What to look for on this machine now, if there is room.
    fn next_near(&self) -> Option<Key> {
        let reading = self.sizes(|stage| matches!(stage, Stage::Reading { .. }));
        if reading.count() >= READ_AT_ONCE {
            return None;
        }
        self.first(|stage| matches!(stage, Stage::New))
    }

    /// What to ask the network for now, if there is room.
    fn next_far(&self) -> Option<Key> {
        let key = self.first(|stage| matches!(stage, Stage::Far))?;
        let (mut count, mut largest) = (0, 0);
        for pixels in self.sizes(|stage| matches!(stage, Stage::Loading { .. })) {
            count += 1;
            largest = largest.max(pixels);
        }
        let room = if key.1 > largest {
            AT_ONCE + LARGER
        } else {
            AT_ONCE
        };
        (count < room).then_some(key)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.give_up();
        while let Some(key) = self.next_near() {
            let asked = key.clone();
            let kept = near(&key.0, key.1, cx);
            let reading = cx.spawn(async move |this, cx| {
                let pixels = asked.1;
                let decoded = cx.background_spawn(async move {
                    let file = kept.await?;
                    file.map(|file| decoded(&file, pixels)).transpose()
                });
                let decoded = decoded.await.transpose();
                let _ = this.update(cx, |this, cx| match decoded {
                    Some(decoded) => this.finish(asked, decoded, cx),
                    None => {
                        this.enter(&asked, Stage::Far);
                        this.start(cx);
                    }
                });
            });
            self.enter(&key, Stage::Reading { _reading: reading });
        }
        while let Some(key) = self.next_far() {
            let asked = key.clone();
            let file = file(&key.0, key.1, cx);
            let loading = cx.spawn(async move |this, cx| {
                let pixels = asked.1;
                let decoded = cx.background_spawn(async move { decoded(&file.await?, pixels) });
                let decoded = decoded.await;
                let _ = this.update(cx, |this, cx| this.finish(asked, decoded, cx));
            });
            self.enter(&key, Stage::Loading { _loading: loading });
        }
    }

    fn enter(&mut self, key: &Key, next: Stage) {
        if let Some(Slot::Coming { stage, .. }) = self.slots.get_mut(key) {
            leave_running(std::mem::replace(stage, next));
        }
    }

    fn finish(&mut self, key: Key, decoded: Result<Decoded, Error>, cx: &mut Context<Self>) {
        let Some(Slot::Coming { by, stage, .. }) = self.slots.remove(&key) else {
            return;
        };
        leave_running(stage);
        self.clock += 1;
        for (view, _) in &by {
            App::notify(cx, *view);
        }
        let (artwork, pixels) = &key;
        let slot = match decoded {
            Ok(Decoded { picture, palette }) => {
                self.failures.remove(&key);
                self.palettes.insert(artwork.clone(), palette);
                self.bytes += size_of(*pixels);
                Slot::Ready {
                    picture,
                    used: self.clock,
                }
            }
            Err(error) => {
                log::debug!("a picture that is {pixels} wide: {error}");
                if let (Artwork::Remote(address), ErrorKind::Protocol) = (artwork, error.kind) {
                    services(cx).engine.pictures().forget(address, *pixels);
                }
                if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Protocol) {
                    Slot::Missing
                } else {
                    self.try_later(key.clone(), cx);
                    Slot::Failed(by)
                }
            }
        };
        self.slots.insert(key, slot);
        cx.notify();
        self.make_room(cx);
        self.start(cx);
    }

    /// After a while those that wait for it are drawn again, and ask for it if
    /// they still show its place.
    fn try_later(&mut self, key: Key, cx: &mut Context<Self>) {
        let after = self.failed(&key);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(after).await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.slots.get(&key), Some(Slot::Failed(_))) {
                    return;
                }
                if let Some(Slot::Failed(by)) = this.slots.remove(&key) {
                    for (view, _) in by {
                        App::notify(cx, view);
                    }
                }
            });
        })
        .detach();
    }

    /// How long to wait before it is asked for again.
    fn failed(&mut self, key: &Key) -> Duration {
        let times = self.failures.entry(key.clone()).or_default();
        *times += 1;
        AGAIN.get(*times - 1).copied().unwrap_or(LATER)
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

/// What colours the stand-in for the cover of an album, for [`cover`].
pub fn seed(album: &AlbumRef) -> u64 {
    album.id.map_or(0, |id| id.0)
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

/// What a page about it is tinted with.
pub fn tint(artwork: &Artwork, seed: u64, cx: &App) -> Option<Rgb> {
    palette(artwork, seed, cx).map(|palette| palette.vibrant)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SMALL: u32 = 240;
    const LARGE: u32 = 800;

    fn key(number: usize, pixels: u32) -> Key {
        let artwork = Artwork::Remote(format!("made-up:{number}").into());
        (artwork, pixels)
    }

    fn view(number: u64) -> EntityId {
        EntityId::from(number)
    }

    /// Everything there is room for is asked for, and none of it is on this
    /// machine.
    fn asked(cache: &mut ArtworkCache) -> Vec<Key> {
        cache.give_up();
        while let Some(key) = cache.next_near() {
            cache.enter(&key, Stage::Far);
        }
        let mut asked = Vec::new();
        while let Some(key) = cache.next_far() {
            let _loading = Task::ready(());
            cache.enter(&key, Stage::Loading { _loading });
            asked.push(key);
        }
        asked
    }

    fn fails(cache: &mut ArtworkCache, key: &Key, by: EntityId, now: Instant) -> Duration {
        cache
            .slots
            .insert(key.clone(), Slot::Failed(vec![(by, now)]));
        cache.failed(key)
    }

    #[test]
    fn a_large_picture_does_not_wait_for_small_ones() {
        let (front, below) = (view(1), view(2));
        let mut cache = ArtworkCache::new();
        let start = Instant::now();
        cache.look(&key(100, LARGE), front, start);
        for number in 0..30 {
            cache.look(&key(number, SMALL), below, start + GONE / 4);
        }
        assert_eq!(asked(&mut cache)[0], key(100, LARGE));

        // Nor when they were asked for already.
        let mut cache = ArtworkCache::new();
        for number in 0..30 {
            cache.look(&key(number, SMALL), below, start);
        }
        assert_eq!(asked(&mut cache).len(), AT_ONCE);
        cache.look(&key(100, LARGE), front, start + GONE / 4);
        assert_eq!(asked(&mut cache), [key(100, LARGE)]);
    }

    #[test]
    fn a_page_fills_from_its_top() {
        let (page, start) = (view(1), Instant::now());
        let mut cache = ArtworkCache::new();
        for number in 0..4 {
            cache.look(&key(number, SMALL), page, start);
        }
        // Scrolled by one row since.
        for number in 1..5 {
            cache.look(&key(number, SMALL), page, start + GONE / 4);
        }
        let order = [1, 2, 3, 4, 0].map(|number| key(number, SMALL));
        assert_eq!(asked(&mut cache), order);
    }

    #[test]
    fn what_is_on_this_machine_needs_no_room() {
        let (page, start) = (view(1), Instant::now());
        let mut cache = ArtworkCache::new();
        for number in 0..AT_ONCE {
            cache.look(&key(number, SMALL), page, start);
        }
        assert_eq!(asked(&mut cache).len(), AT_ONCE);
        cache.look(&key(50, SMALL), page, start);
        assert_eq!(cache.next_near(), Some(key(50, SMALL)));
    }

    #[test]
    fn what_a_page_wanted_goes_with_it() {
        let (page, bar, next) = (view(1), view(2), view(3));
        let mut cache = ArtworkCache::new();
        let start = Instant::now();
        cache.look(&key(90, SMALL), bar, start);
        for number in 1..AT_ONCE {
            cache.look(&key(number, SMALL), page, start);
        }
        assert_eq!(asked(&mut cache).len(), AT_ONCE);
        let turned = start + GONE;
        // One of them is on the next page too.
        cache.look(&key(1, SMALL), next, turned);
        cache.look(&key(50, SMALL), next, turned);
        assert_eq!(asked(&mut cache), []);

        // The bar is told, as it may just not have been drawn.
        assert_eq!(cache.leave(turned), HashSet::from([page, bar]));
        assert_eq!(asked(&mut cache), [key(50, SMALL)]);
        cache.look(&key(90, SMALL), bar, turned + GONE);
        assert_eq!(asked(&mut cache), [key(90, SMALL)]);
        assert_eq!(cache.slots.len(), 3);
    }

    #[test]
    fn rows_that_were_scrolled_away_are_given_up() {
        let list = view(1);
        let mut cache = ArtworkCache::new();
        let start = Instant::now();
        cache.look(&key(1, SMALL), list, start);
        assert_eq!(asked(&mut cache), [key(1, SMALL)]);
        cache.look(&key(2, SMALL), list, start + GONE * 2);
        assert_eq!(asked(&mut cache), [key(2, SMALL)]);
        assert_eq!(cache.slots.len(), 1);
        // It can come back.
        cache.look(&key(1, SMALL), list, start + GONE * 2);
        assert_eq!(asked(&mut cache), [key(1, SMALL)]);
    }

    #[test]
    fn a_picture_that_failed_is_asked_for_again() {
        let (page, start) = (view(1), Instant::now());
        let cover = key(1, LARGE);
        let mut cache = ArtworkCache::new();
        for after in AGAIN {
            cache.look(&cover, page, start);
            assert_eq!(asked(&mut cache), std::slice::from_ref(&cover));
            assert_eq!(fails(&mut cache, &cover, page, start), after);
            // Until then nobody sees that anything went wrong.
            assert!(matches!(cache.look(&cover, page, start), Seen::Coming));
            assert_eq!(asked(&mut cache), []);
            cache.slots.remove(&cover);
        }
        cache.look(&cover, page, start);
        assert_eq!(fails(&mut cache, &cover, page, start), LATER);
        assert!(matches!(cache.look(&cover, page, start), Seen::Doubtful));
        cache.slots.remove(&cover);
        // Which it still is while it is asked for.
        assert!(matches!(cache.look(&cover, page, start), Seen::Doubtful));
        assert_eq!(asked(&mut cache), [cover]);
    }

    #[test]
    fn everything_is_tried_when_the_network_is_back() {
        let (page, start) = (view(1), Instant::now());
        let mut cache = ArtworkCache::new();
        for number in 0..3 {
            for _ in 0..5 {
                fails(&mut cache, &key(number, SMALL), page, start);
            }
        }
        cache.slots.insert(key(9, SMALL), Slot::Missing);
        assert_eq!(cache.forgive(), HashSet::from([page]));
        for number in 0..3 {
            let seen = cache.look(&key(number, SMALL), page, start);
            assert!(matches!(seen, Seen::Coming));
        }
        assert_eq!(asked(&mut cache).len(), 3);
        // What does not exist is not looked for.
        assert!(matches!(
            cache.look(&key(9, SMALL), page, start),
            Seen::Missing
        ));
    }
}
