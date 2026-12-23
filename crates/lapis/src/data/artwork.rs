//! Pictures: asked for when something that shows them is drawn, made exactly
//! as large as they are drawn, given up when that is scrolled away, and
//! forgotten when many others came since. Until one is there it is shown in
//! another size, if there is any.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_lock::Semaphore;
use bytes::Bytes;
use gpui::{App, AppContext as _, Context, EntityId, Pixels, RenderImage, Task, Window};
use image::{ImageReader, imageops::FilterType};
use lapis_model::{AlbumRef, Answer, Artwork, Error, ErrorKind, FileId};
use lapis_ui::{CoverArt, IconName, Palette, Rgb};

use crate::data::baking::{bgra, finished};
use crate::services::services;

/// Files that come over the network at the same time.
const AT_ONCE: usize = 16;
/// The same while the service takes long to answer: its answers come over one
/// connection, which would get as much of the line as one picture.
const FEW: usize = 4;
/// And so many more that are larger than all of those: a cover that fills half
/// of the page does not wait for a shelf of small ones.
const LARGER: usize = 2;
/// Files of this machine that are read at the same time.
const READ_AT_ONCE: usize = 32;
/// More pixels than any size the service is asked for has. In the files of a
/// music library there are covers that take a hundred times the memory of what
/// is shown of them.
const LARGE: u64 = 1600 * 1600;
/// So many of those are decoded at the same time.
static LARGE_AT_ONCE: Semaphore = Semaphore::new(3);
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
        /// See [`Known::number`].
        of: u64,
        used: u64,
    },
    /// It could not be had this time, and is asked for again soon.
    Failed(Waiting),
    /// There is no such picture.
    Missing,
}

impl Slot {
    fn art(&self) -> Option<CoverArt> {
        match self {
            Self::Ready { picture, of, .. } => Some(CoverArt::Picture {
                image: picture.clone(),
                of: *of,
            }),
            Self::Coming { .. } | Self::Failed(_) | Self::Missing => None,
        }
    }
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
    Ready(CoverArt),
    Coming,
    /// It is asked for, but could not be had several times.
    Doubtful,
    Missing,
}

/// What stays known of a picture that was decoded in any size.
struct Known {
    /// Tells it from others.
    number: u64,
    /// From the first size there was. The others are hardly different, and
    /// what is tinted with it should not change for that.
    palette: Palette,
    /// The sizes it is in memory in.
    sizes: Vec<u32>,
}

/// The pictures in memory.
pub struct ArtworkCache {
    slots: HashMap<Key, Slot>,
    /// How often in a row one could not be had.
    failures: HashMap<Key, usize>,
    known: HashMap<Artwork, Known>,
    /// When a view last drew any picture.
    drawn: HashMap<EntityId, Instant>,
    /// How many files may come over the network now.
    at_once: usize,
    /// Whether `start` runs once this frame is drawn.
    will_start: bool,
    /// When what was drawn since the last `start` was drawn: all of it at once.
    frame: Instant,
    bytes: usize,
    /// Counts uses, to tell which picture was not used the longest.
    clock: u64,
    /// Files that are here from the start, by their address.
    given: HashMap<Arc<str>, Bytes>,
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

async fn decode(file: &[u8], pixels: u32) -> Option<Decoded> {
    let reader = ImageReader::new(Cursor::new(file));
    let (width, height) = reader.with_guessed_format().ok()?.into_dimensions().ok()?;
    let _turn = if u64::from(width) * u64::from(height) > LARGE {
        Some(LARGE_AT_ONCE.acquire().await)
    } else {
        None
    };
    let picture = image::load_from_memory(file).ok()?.into_rgba8();
    // Not every picture is square; the middle of it is shown.
    let side = picture.width().min(picture.height());
    let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
    let middle = image::imageops::crop_imm(&picture, x, y, side, side);
    let sample = image::imageops::thumbnail(&*middle, SAMPLE, SAMPLE);
    let palette = Palette::from_bgra(&bgra(sample));
    let exact = image::imageops::resize(&*middle, pixels, pixels, FilterType::CatmullRom);
    Some(Decoded {
        picture: finished(exact)?,
        palette,
    })
}

async fn decoded(file: &[u8], pixels: u32) -> Result<Decoded, Error> {
    let decoded = decode(file, pixels).await;
    decoded.ok_or_else(|| Error::new(ErrorKind::Protocol, "not a picture"))
}

/// A task must not be dropped by itself while it runs. One that is over does
/// not mind.
fn leave_running(stage: Stage) {
    match stage {
        Stage::Reading { _reading: task } | Stage::Loading { _loading: task } => task.detach(),
        Stage::New | Stage::Far => {}
    }
}

/// The picture if this machine has it, or a smaller one that is still larger
/// than `above`, and how large it is.
fn near(artwork: &Artwork, pixels: u32, above: u32, cx: &App) -> Answer<Option<(u32, Decoded)>> {
    match artwork {
        Artwork::Remote(address) => {
            let (pictures, address) = (services(cx).engine.pictures().clone(), address.clone());
            Box::pin(async move {
                let Some(kept) = pictures.on_disk(&address, pixels, above).await else {
                    return Ok(None);
                };
                let pixels = if kept.is_enough { pixels } else { kept.side };
                let decoded = decode(&kept.file, pixels).await;
                if decoded.is_none() {
                    // It is damaged, which says nothing about the one in the
                    // network.
                    pictures.forget(&address, kept.side).await;
                }
                Ok(decoded.map(|decoded| (pixels, decoded)))
            })
        }
        Artwork::None | Artwork::File(_) => {
            let file = file(artwork, pixels, cx);
            Box::pin(async move { Ok(Some((pixels, decoded(&file.await?, pixels).await?))) })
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

/// The same in any size that is on the disk, for what is blurred so much that
/// nobody can tell.
pub fn any_file(artwork: &Artwork, pixels: u32, cx: &App) -> Answer<Bytes> {
    if let Some(file) = services(cx).artwork.read(cx).given_file(artwork) {
        return Box::pin(async move { Ok(file) });
    }
    match artwork {
        Artwork::Remote(address) => services(cx).engine.pictures().any(address, pixels),
        Artwork::None | Artwork::File(_) => file(artwork, pixels, cx),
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
pub async fn picture(file: &[u8], pixels: u32) -> Option<Arc<RenderImage>> {
    Some(decode(file, pixels).await?.picture)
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
            known: HashMap::new(),
            drawn: HashMap::new(),
            at_once: AT_ONCE,
            will_start: false,
            frame: Instant::now(),
            bytes: 0,
            clock: 0,
            given: HashMap::new(),
        }
    }

    /// For pictures that nobody has to be asked for.
    pub fn given(files: HashMap<Arc<str>, Bytes>) -> Self {
        Self {
            given: files,
            ..Self::new()
        }
    }

    /// They take room on the graphics card until they are given up. For a cache
    /// that goes; the one of the application stays as long as that.
    pub fn drop_all(&mut self, cx: &mut Context<Self>) {
        for (_, slot) in self.slots.drain() {
            if let Slot::Ready { picture, .. } = slot {
                cx.drop_image(picture, None);
            }
        }
    }

    fn given_file(&self, artwork: &Artwork) -> Option<Bytes> {
        match artwork {
            Artwork::Remote(address) => self.given.get(address).cloned(),
            Artwork::None | Artwork::File(_) => None,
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
            Seen::Ready(art) => Some(art),
            Seen::Coming => Some(self.stand_in(artwork, pixels).unwrap_or_default()),
            Seen::Doubtful | Seen::Missing => self.stand_in(artwork, pixels),
        }
    }

    /// The size in memory that is the best for this one: the closest larger
    /// one, or else the largest.
    fn closest(&self, artwork: &Artwork, pixels: u32) -> Option<Key> {
        let sizes = &self.known.get(artwork)?.sizes;
        let larger = sizes.iter().filter(|size| **size >= pixels).min();
        let size = larger.or_else(|| sizes.iter().max())?;
        Some((artwork.clone(), *size))
    }

    /// The picture in another size, to be shown until the right one is there.
    fn stand_in(&mut self, artwork: &Artwork, pixels: u32) -> Option<CoverArt> {
        let key = self.closest(artwork, pixels)?;
        let slot = self.slots.get_mut(&key)?;
        if let Slot::Ready { used, .. } = slot {
            *used = self.clock;
        }
        slot.art()
    }

    /// A view shows this picture now, or would.
    fn look(&mut self, key: &Key, view: EntityId, now: Instant) -> Seen {
        self.clock += 1;
        self.drawn.insert(view, now);
        match self.slots.get_mut(key) {
            Some(Slot::Ready { picture, of, used }) => {
                *used = self.clock;
                return Seen::Ready(CoverArt::Picture {
                    image: picture.clone(),
                    of: *of,
                });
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
            self.at_once + LARGER
        } else {
            self.at_once
        };
        (count < room).then_some(key)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.give_up();
        self.at_once = if self.given.is_empty() && services(cx).engine.is_waiting() {
            FEW
        } else {
            AT_ONCE
        };
        while let Some(key) = self.next_near() {
            let asked = key.clone();
            // A smaller one is of use only if it is better than what is shown.
            let above = self.closest(&key.0, u32::MAX).map_or(0, |(_, size)| size);
            let near = match self.given_file(&key.0) {
                Some(file) => {
                    let pixels = key.1;
                    Box::pin(async move { Ok(Some((pixels, decoded(&file, pixels).await?))) })
                }
                None => near(&key.0, key.1, above, cx),
            };
            let reading = cx.spawn(async move |this, cx| {
                let near = cx.background_spawn(near).await;
                let _ = this.update(cx, |this, cx| {
                    let smaller = match near {
                        Err(error) => return this.finish(asked, Err(error), cx),
                        Ok(Some((pixels, decoded))) if pixels == asked.1 => {
                            return this.finish(asked, Ok(decoded), cx);
                        }
                        Ok(smaller) => smaller,
                    };
                    this.enter(&asked, Stage::Far);
                    if let Some((pixels, decoded)) = smaller {
                        for view in this.hold((asked.0, pixels), decoded) {
                            App::notify(cx, view);
                        }
                        cx.notify();
                        this.make_room(cx);
                    }
                    this.start(cx);
                });
            });
            self.enter(&key, Stage::Reading { _reading: reading });
        }
        while let Some(key) = self.next_far() {
            let asked = key.clone();
            let file = file(&key.0, key.1, cx);
            let loading = cx.spawn(async move |this, cx| {
                let pixels = asked.1;
                let decoded =
                    cx.background_spawn(async move { decoded(&file.await?, pixels).await });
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
        let Some(Slot::Coming { by, stage, .. }) = self.slots.get_mut(&key) else {
            return;
        };
        leave_running(std::mem::replace(stage, Stage::New));
        match decoded {
            Ok(decoded) => {
                for view in self.hold(key, decoded) {
                    App::notify(cx, view);
                }
            }
            Err(error) => {
                let by = std::mem::take(by);
                for (view, _) in &by {
                    App::notify(cx, *view);
                }
                let (artwork, pixels) = &key;
                log::debug!("a picture that is {pixels} wide: {error}");
                if let (Artwork::Remote(address), ErrorKind::Protocol) = (artwork, error.kind) {
                    let pictures = services(cx).engine.pictures();
                    pictures.forget(address, *pixels).detach();
                }
                let slot = if matches!(error.kind, ErrorKind::NotFound | ErrorKind::Protocol) {
                    Slot::Missing
                } else {
                    self.try_later(key.clone(), cx);
                    Slot::Failed(by)
                };
                self.slots.insert(key, slot);
            }
        }
        cx.notify();
        self.make_room(cx);
        self.start(cx);
    }

    /// Has a picture in memory from now on. Gives the views that wait for it in
    /// this size or another: all of them may show it now.
    fn hold(&mut self, key: Key, Decoded { picture, palette }: Decoded) -> HashSet<EntityId> {
        let of_it = self.slots.iter().filter(|((it, _), _)| *it == key.0);
        let waiting = of_it.filter_map(|(_, slot)| match slot {
            Slot::Coming { by, .. } | Slot::Failed(by) => Some(by),
            Slot::Ready { .. } | Slot::Missing => None,
        });
        let waiting = waiting.flatten().map(|(view, _)| *view).collect();
        // A smaller one from the disk may have been asked for by itself as
        // well, and have come that way.
        if matches!(self.slots.get(&key), Some(Slot::Ready { .. })) {
            return waiting;
        }
        let number = self.known.len() as u64 + 1;
        let known = self.known.entry(key.0.clone()).or_insert_with(|| Known {
            number,
            palette,
            sizes: Vec::new(),
        });
        known.sizes.push(key.1);
        self.clock += 1;
        self.bytes += size_of(key.1);
        self.failures.remove(&key);
        let slot = Slot::Ready {
            picture,
            of: known.number,
            used: self.clock,
        };
        self.slots.insert(key, slot);
        waiting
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

    fn make_room(&mut self, cx: &mut Context<Self>) {
        for picture in self.let_go() {
            cx.drop_image(picture, None);
        }
    }

    /// Gives what was not used the longest, if there is too much.
    fn let_go(&mut self) -> Vec<Arc<RenderImage>> {
        let mut gone = Vec::new();
        if self.bytes <= ROOM {
            return gone;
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
            if let Some(known) = self.known.get_mut(&key.0) {
                known.sizes.retain(|size| *size != key.1);
            }
            if let Some(Slot::Ready { picture, .. }) = self.slots.remove(&key) {
                gone.push(picture);
            }
        }
        gone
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
    let drawn = window.box_length(size).as_f32();
    let pixels = (drawn * window.scale_factor()).round() as u32;
    let view = window.current_view();
    let cache = services(cx).artwork.clone();
    cache
        .update(cx, |cache, cx| cache.get(artwork, pixels, view, cx))
        .unwrap_or(without)
}

/// A picture that something else shows already, in the largest size there is of
/// it. For small drawings that are not worth asking for anything.
pub fn held(artwork: &Artwork, cx: &App) -> Option<CoverArt> {
    let cache = services(cx).artwork.read(cx);
    let largest = cache.closest(artwork, u32::MAX)?;
    cache.slots.get(&largest)?.art()
}

/// The colours of a picture, once it was drawn in any size.
pub fn palette(artwork: &Artwork, seed: u64, cx: &App) -> Option<Palette> {
    match artwork {
        Artwork::None => (seed != 0).then(|| Palette::from_seed(seed)),
        _ => {
            let known = services(cx).artwork.read(cx).known.get(artwork)?;
            Some(known.palette)
        }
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

    /// As if it had just been decoded.
    fn made() -> Decoded {
        Decoded {
            picture: Arc::new(RenderImage::from_frames([])),
            palette: Palette::NEUTRAL,
        }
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

    #[test]
    fn another_size_stands_in_but_is_no_answer() {
        let (page, start) = (view(1), Instant::now());
        let mut cache = ArtworkCache::new();
        for size in [100, 400, 800] {
            cache.hold(key(1, size), made());
        }
        let closest = |cache: &ArtworkCache, pixels| cache.closest(&key(1, 0).0, pixels);
        assert_eq!(closest(&cache, 50), Some(key(1, 100)));
        assert_eq!(closest(&cache, SMALL), Some(key(1, 400)));
        assert_eq!(closest(&cache, 1_000), Some(key(1, 800)));
        assert_eq!(cache.closest(&key(2, 0).0, SMALL), None);

        let seen = cache.look(&key(1, SMALL), page, start);
        assert!(matches!(seen, Seen::Coming));
        assert_eq!(asked(&mut cache), [key(1, SMALL)]);
        // Who waits for one size is told of every other.
        let told = cache.hold(key(1, 200), made());
        assert_eq!(told, HashSet::from([page]));
        cache.hold(key(1, SMALL), made());
        assert_eq!(closest(&cache, SMALL), Some(key(1, SMALL)));
    }

    #[test]
    fn stand_ins_are_counted_like_all_others() {
        let (page, start) = (view(1), Instant::now());
        let mut cache = ArtworkCache::new();
        cache.look(&key(0, LARGE), page, start);
        // From the disk to stand in, and because it was asked for itself.
        cache.hold(key(0, LARGE), made());
        cache.hold(key(0, LARGE), made());
        assert_eq!(cache.bytes, size_of(LARGE));

        let mut gone = 0;
        for number in 1..60 {
            cache.look(&key(0, 1_200), page, start);
            assert!(cache.stand_in(&key(0, 0).0, 1_200).is_some());
            cache.hold(key(number, LARGE), made());
            gone += cache.let_go().len();
        }
        assert!(gone > 0);
        let there = cache.slots.values().filter_map(Slot::art).count();
        assert_eq!(there + gone, 60);
        assert_eq!(cache.bytes, there * size_of(LARGE));
        let sizes = cache.known.values().map(|known| known.sizes.len());
        assert_eq!(sizes.sum::<usize>(), there);
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use std::path::PathBuf;
    use std::thread;

    use futures_lite::future::block_on;
    use gpui::{Entity, TestAppContext};
    use lapis_fixtures::PictureLine;

    use super::*;
    use crate::engine::Pictures;
    use crate::made_up::{self, World};

    const ADDRESS: &str = "http://pictures.example/a.jpg";
    const STEP: Duration = Duration::from_millis(5);

    /// A place for a picture, in a world where none comes over the network.
    struct Place {
        _world: World,
        cache: Entity<ArtworkCache>,
        view: Entity<()>,
        dir: PathBuf,
    }

    impl Place {
        fn new(cx: &mut TestAppContext) -> Self {
            let world = made_up::start(cx);
            world.backend.set_picture_line(PictureLine::Cut);
            let (cache, dir) = cx.read(|cx| {
                let services = services(cx);
                (
                    services.artwork.clone(),
                    services.engine.dir().join("pictures"),
                )
            });
            let view = cx.new(|_| ());
            Self {
                _world: world,
                cache,
                view,
                dir,
            }
        }

        /// Has this file on the disk, as if it had been shown so large before.
        fn keep(&self, side: u32, file: Bytes) {
            let fetch = Arc::new(move |_: Arc<str>| -> Answer<Bytes> {
                Box::pin(std::future::ready(Ok(file.clone())))
            });
            let pictures = Pictures::from(fetch, self.dir.clone(), u64::MAX);
            block_on(pictures.get(ADDRESS, side)).expect("it is there");
            // It is written after the answer.
            while block_on(pictures.on_disk(ADDRESS, side, side)).is_none() {
                thread::sleep(STEP);
            }
        }

        /// Draws it so large again and again until it is `is` pixels large.
        /// Gives which picture that is.
        #[track_caller]
        fn until(&self, pixels: u32, is: i32, cx: &mut TestAppContext) -> u64 {
            let artwork = Artwork::Remote(ADDRESS.into());
            let begun = Instant::now();
            loop {
                let view = self.view.entity_id();
                let art = self
                    .cache
                    .update(cx, |cache, cx| cache.get(&artwork, pixels, view, cx));
                if let Some(CoverArt::Picture { image, of }) = art
                    && image.size(0).width.0 == is
                {
                    return of;
                }
                assert!(begun.elapsed() < Duration::from_secs(20), "never came");
                cx.run_until_parked();
                thread::sleep(STEP);
                cx.executor().advance_clock(STEP * 10);
            }
        }
    }

    fn png(side: u32) -> Bytes {
        let mut file = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(side, side, image::Rgb([90, 120, 200]))
            .write_to(&mut file, image::ImageFormat::Png)
            .expect("there is memory");
        file.into_inner().into()
    }

    #[gpui::test]
    fn a_smaller_picture_is_shown_until_the_right_one_is_there(cx: &mut TestAppContext) {
        let place = Place::new(cx);
        place.keep(100, png(100));
        let small = place.until(200, 100, cx);
        // The next time it is tried, it is there.
        place.keep(200, png(200));
        assert_eq!(place.until(200, 200, cx), small, "not another picture");
        let bytes = place.cache.read_with(cx, |cache, _| cache.bytes);
        assert_eq!(bytes, size_of(100) + size_of(200));
    }

    #[gpui::test]
    fn a_damaged_file_is_not_the_picture_missing(cx: &mut TestAppContext) {
        let place = Place::new(cx);
        place.keep(200, Bytes::from_static(b"half a pict"));
        let artwork = Artwork::Remote(ADDRESS.into());
        let view = place.view.entity_id();
        let key = (artwork.clone(), 100);
        place.cache.update(cx, |cache, cx| {
            cache.get(&artwork, 100, view, cx);
        });
        // The network was asked for it, and is again.
        let cache = place.cache.clone();
        made_up::until(cx, "the failure", move |cx| {
            cache.read(cx).failures.contains_key(&key)
        });
        place.keep(200, png(200));
        place.until(100, 100, cx);
    }
}
