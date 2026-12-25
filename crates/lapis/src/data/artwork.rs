//! Pictures. Each is requested when a view that shows it is drawn, decoded at
//! exactly the size it is drawn at, canceled when it is scrolled away, and
//! evicted once many others have been used since. Until a picture is ready,
//! another size of it is shown if there is one.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_lock::Semaphore;
use bytes::Bytes;
use gpui::{App, AppContext as _, Context, EntityId, Pixels, RenderImage, Task, Window};
use image::{DynamicImage, ImageReader, RgbaImage, imageops::FilterType};
use lapis_model::{AlbumRef, Answer, Artwork, Error, ErrorKind, FileId};
use lapis_ui::{CoverArt, IconName, Palette, Rgb};

use crate::data::baking::{bgra, finished};
use crate::services::services;

/// Maximum number of parallel downloads.
const AT_ONCE: usize = 16;
/// The same while the service is slow to respond: its responses share one
/// connection, which would get only as much bandwidth as a single picture.
const FEW: usize = 4;
/// Additional downloads for pictures larger than all of the running ones, so
/// that a cover filling half the page does not wait for a shelf of small ones.
const LARGER: usize = 2;
/// Maximum number of files on this machine that are read in parallel.
const READ_AT_ONCE: usize = 32;
/// More pixels than any size that is requested from the service. Files in a
/// music library can have covers that need a hundred times the memory of what
/// is shown of them.
const LARGE: u64 = 1600 * 1600;
/// Limits how many of those are decoded at the same time.
static LARGE_AT_ONCE: Semaphore = Semaphore::new(2);
/// Limits how many pictures are decoded at the same time. A page can request
/// dozens at once, and each needs many times the memory of the result.
static DECODING: Semaphore = Semaphore::new(6);
/// A view that has been redrawn for this long without drawing a picture no
/// longer shows it.
const GONE: Duration = Duration::from_millis(400);
/// Delays before a failed picture is requested again. Most failures are a
/// broken connection or a busy service.
const AGAIN: [Duration; 3] = [
    Duration::from_millis(300),
    Duration::from_secs(1),
    Duration::from_secs(3),
];
/// Interval of all later retries, while the picture is shown as missing.
const LATER: Duration = Duration::from_secs(20);
/// Memory limits for decoded pictures, in bytes. The one in use depends on the
/// size of the main window; see [`ArtworkCache::fit`].
const LEAST_ROOM: usize = 16 << 20;
const MOST_ROOM: usize = 48 << 20;
/// The same while the main window is hidden.
const HIDDEN_ROOM: usize = 8 << 20;
/// Side of the scaled-down copy the colors are taken from, in pixels.
const SAMPLE: u32 = 48;

type Key = (Artwork, u32);

/// The views waiting for a picture, and when each last drew it.
type Waiting = Vec<(EntityId, Instant)>;

enum Slot {
    /// At least one view is waiting for it.
    Coming {
        by: Waiting,
        /// The value of `clock` when it was last drawn.
        order: u64,
        stage: Stage,
    },
    Ready {
        picture: Arc<RenderImage>,
        /// See [`Known::number`].
        of: u64,
        used: u64,
    },
    /// It failed to load and will be requested again soon.
    Failed(Waiting),
    /// The picture does not exist.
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

/// Dropping a task cancels loading the picture.
enum Stage {
    New,
    /// Being looked up on this machine.
    Reading {
        _reading: Task<()>,
    },
    /// Not on this machine, so it has to be downloaded.
    Far,
    Loading {
        _loading: Task<()>,
    },
}

/// The state of a picture when a view draws it.
enum Seen {
    Ready(CoverArt),
    Coming,
    /// Still being requested, but it has failed several times.
    Doubtful,
    Missing,
}

/// What is remembered about a picture once it was decoded in any size.
struct Known {
    /// Identifies the picture.
    number: u64,
    /// Taken from the first size that was decoded. Other sizes hardly differ,
    /// and the tint of a page should not change because of them.
    palette: Palette,
    /// The sizes that are in memory.
    sizes: Vec<u32>,
}

/// The decoded pictures in memory.
pub struct ArtworkCache {
    slots: HashMap<Key, Slot>,
    /// Number of consecutive failures.
    failures: HashMap<Key, usize>,
    known: HashMap<Artwork, Known>,
    /// When each view last drew any picture.
    drawn: HashMap<EntityId, Instant>,
    /// How many downloads may run in parallel right now.
    at_once: usize,
    /// Whether `start` is scheduled to run after this frame.
    will_start: bool,
    /// The time shared by everything drawn since the last `start`.
    frame: Instant,
    bytes: usize,
    /// Memory limit for them.
    room: usize,
    /// Counts uses, to find the least recently used picture.
    clock: u64,
    /// Files that are provided up front, by their address.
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
    let _large = if u64::from(width) * u64::from(height) > LARGE {
        Some(LARGE_AT_ONCE.acquire().await)
    } else {
        None
    };
    let _turn = DECODING.acquire().await;
    let picture = middle(
        &image::load_from_memory(file).ok()?,
        pixels.saturating_mul(2),
    );
    let sample = image::imageops::thumbnail(&picture, SAMPLE, SAMPLE);
    let palette = Palette::from_bgra(&bgra(sample));
    let exact = image::imageops::resize(&picture, pixels, pixels, FilterType::CatmullRom);
    Some(Decoded {
        picture: finished(exact)?,
        palette,
    })
}

/// The square in the middle of a picture, scaled down to at most `most` pixels.
/// Averaging needs little memory. The smooth filter used after it needs 16 bytes
/// for each pixel it reads, and gives the same result from twice the final size.
fn middle(picture: &DynamicImage, most: u32) -> RgbaImage {
    let side = picture.width().min(picture.height());
    let (x, y) = ((picture.width() - side) / 2, (picture.height() - side) / 2);
    let middle = image::imageops::crop_imm(picture, x, y, side, side);
    if side > most {
        image::imageops::thumbnail(&*middle, most, most)
    } else {
        middle.to_image()
    }
}

async fn decoded(file: &[u8], pixels: u32) -> Result<Decoded, Error> {
    let decoded = decode(file, pixels).await;
    decoded.ok_or_else(|| Error::new(ErrorKind::Protocol, "invalid image data"))
}

/// Detaches the task, since a task must not be dropped from inside itself.
/// Detaching a finished one has no effect.
fn leave_running(stage: Stage) {
    match stage {
        Stage::Reading { _reading: task } | Stage::Loading { _loading: task } => task.detach(),
        Stage::New | Stage::Far => {}
    }
}

/// Returns the picture if this machine has it, or a smaller one that is still
/// larger than `above`, together with its size.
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
                    // The file on disk is damaged. The one on the server may
                    // still be fine.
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

/// Gets the file of a picture that is drawn `pixels` wide.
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

/// Like [`file`], but accepts any size that is on disk. For pictures that are
/// blurred so much that the difference is invisible.
pub fn any_file(artwork: &Artwork, pixels: u32, cx: &App) -> Answer<Bytes> {
    if let Some(file) = services(cx).artwork.read(cx).given_file(artwork) {
        return Box::pin(async move { Ok(file) });
    }
    match artwork {
        Artwork::Remote(address) => services(cx).engine.pictures().any(address, pixels),
        Artwork::None | Artwork::File(_) => file(artwork, pixels, cx),
    }
}

/// Gets the file of a picture that should not be cropped to a square.
pub fn whole(artwork: &Artwork, cx: &App) -> Answer<Bytes> {
    match artwork {
        Artwork::Remote(address) => services(cx).engine.pictures().whole(address),
        Artwork::None | Artwork::File(_) => file(artwork, u32::MAX, cx),
    }
}

/// Decodes a picture without adding it to the cache. This is slow.
pub async fn picture(file: &[u8], pixels: u32) -> Option<Arc<RenderImage>> {
    Some(decode(file, pixels).await?.picture)
}

/// Crops a picture to its middle, in the format the service accepts as a cover.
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
            room: MOST_ROOM,
            clock: 0,
            given: HashMap::new(),
        }
    }

    /// A cache for pictures that do not have to be requested.
    pub fn given(files: HashMap<Arc<str>, Bytes>) -> Self {
        Self {
            given: files,
            ..Self::new()
        }
    }

    /// Releases all pictures, which otherwise stay in graphics memory. Call this
    /// before dropping a cache; that of the application lives as long as the
    /// application itself.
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
            // Once the whole frame is drawn, the largest picture is known.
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

    /// The best size in memory for this picture: the closest larger one, or
    /// otherwise the largest.
    fn closest(&self, artwork: &Artwork, pixels: u32) -> Option<Key> {
        let sizes = &self.known.get(artwork)?.sizes;
        let larger = sizes.iter().filter(|size| **size >= pixels).min();
        let size = larger.or_else(|| sizes.iter().max())?;
        Some((artwork.clone(), *size))
    }

    /// The picture in another size, shown until the right one is ready.
    fn stand_in(&mut self, artwork: &Artwork, pixels: u32) -> Option<CoverArt> {
        let key = self.closest(artwork, pixels)?;
        let slot = self.slots.get_mut(&key)?;
        if let Slot::Ready { used, .. } = slot {
            *used = self.clock;
        }
        slot.art()
    }

    /// Records that a view draws this picture, and returns its state.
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

    /// Keeps only the waiting views for which `waits` returns true, and cancels
    /// the pictures that no view is waiting for.
    fn keep(&mut self, mut waits: impl FnMut(EntityId, Instant) -> bool) {
        self.slots.retain(|_, slot| match slot {
            Slot::Coming { by, .. } => {
                by.retain(|(view, at)| waits(*view, *at));
                !by.is_empty()
            }
            Slot::Ready { .. } | Slot::Failed(_) | Slot::Missing => true,
        });
    }

    /// Cancels the pictures that no view shows any more.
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

    /// These files are available again, so their covers may load now.
    pub fn retry(&mut self, files: &[FileId]) {
        self.slots
            .retain(|(artwork, _), slot| match (artwork, slot) {
                (Artwork::File(id), Slot::Failed(_) | Slot::Missing) => !files.contains(id),
                _ => true,
            });
    }

    /// The network is back, so failed pictures are requested again right away.
    pub fn reconnected(&mut self, cx: &mut Context<Self>) {
        for view in self.forgive() {
            App::notify(cx, view);
        }
    }

    /// Clears all failures. Returns the views waiting for those pictures.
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

    /// Called when another page opens. Pictures that were requested before and
    /// are not requested again soon belonged to the previous page, and must not
    /// hold up others. A view that stayed but had no reason to redraw is redrawn
    /// so that it can request its pictures again.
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

    /// Removes the views that requested a picture before `turned` and not since,
    /// and returns them.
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

    /// Of the pictures in some stage, returns the largest. Ties go to the most
    /// recently drawn, then to the first on the page.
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

    /// The sizes of the pictures in some stage.
    fn sizes(&self, is_it: impl Fn(&Stage) -> bool) -> impl Iterator<Item = u32> {
        self.slots.iter().filter_map(move |((_, pixels), slot)| {
            matches!(slot, Slot::Coming { stage, .. } if is_it(stage)).then_some(*pixels)
        })
    }

    /// The next picture to look up on this machine, if the limit allows it.
    fn next_near(&self) -> Option<Key> {
        let reading = self.sizes(|stage| matches!(stage, Stage::Reading { .. }));
        if reading.count() >= READ_AT_ONCE {
            return None;
        }
        self.first(|stage| matches!(stage, Stage::New))
    }

    /// The next picture to download, if the limit allows it.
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
            // A smaller one is only useful if it is better than what is shown.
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
                log::debug!("failed to load a picture {pixels} pixels wide: {error}");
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

    /// Adds a picture to memory. Returns the views waiting for it in this size
    /// or another, since all of them can show it now.
    fn hold(&mut self, key: Key, Decoded { picture, palette }: Decoded) -> HashSet<EntityId> {
        let of_it = self.slots.iter().filter(|((it, _), _)| *it == key.0);
        let waiting = of_it.filter_map(|(_, slot)| match slot {
            Slot::Coming { by, .. } | Slot::Failed(by) => Some(by),
            Slot::Ready { .. } | Slot::Missing => None,
        });
        let waiting = waiting.flatten().map(|(view, _)| *view).collect();
        // A smaller size from disk may also have been requested on its own, and
        // may already have arrived that way.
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

    /// Redraws the waiting views after a delay. They request the picture again
    /// if they still show it.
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

    /// Counts the failure and returns how long to wait before the next request.
    fn failed(&mut self, key: &Key) -> Duration {
        let times = self.failures.entry(key.clone()).or_default();
        *times += 1;
        AGAIN.get(*times - 1).copied().unwrap_or(LATER)
    }

    /// Sets the memory limit for a main window of this size. The pictures on
    /// screen cannot have more pixels than the window, and half as much again
    /// is left for others.
    pub fn fit(&mut self, window: &Window) {
        let size = window.viewport_size().scale(window.scale_factor());
        let shown = (size.width.as_f32() * size.height.as_f32()) as usize * 4;
        self.room = (shown + shown / 2).clamp(LEAST_ROOM, MOST_ROOM);
    }

    fn make_room(&mut self, cx: &mut Context<Self>) {
        if self.bytes > self.room {
            // Free several at once, so this does not run for every new picture.
            self.shrink(self.room * 2 / 3, cx);
        }
    }

    /// Call this once the main window has been hidden for a while. The pictures
    /// are read from disk again when it is shown.
    pub fn rest(&mut self, cx: &mut Context<Self>) {
        self.shrink(HIDDEN_ROOM, cx);
    }

    fn shrink(&mut self, room: usize, cx: &mut Context<Self>) {
        for picture in self.let_go(room) {
            cx.drop_image(picture, None);
        }
    }

    /// Removes and returns the least recently used pictures that do not fit.
    fn let_go(&mut self, room: usize) -> Vec<Arc<RenderImage>> {
        let mut gone = Vec::new();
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
            if self.bytes <= room {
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

/// The placeholder seed for the cover of an album; see [`cover`].
pub fn seed(album: &AlbumRef) -> u64 {
    album.id.map_or(0, |id| id.0)
}

/// The picture to draw `size` wide now. `seed` selects the colors of the
/// placeholder for a missing picture. Zero means that it is unknown what the
/// picture belongs to, and gives a placeholder without color. The current view
/// is redrawn when the picture arrives.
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

/// A picture that is already in memory, in the largest size available. For
/// small drawings that are not worth a request.
pub fn held(artwork: &Artwork, cx: &App) -> Option<CoverArt> {
    let cache = services(cx).artwork.read(cx);
    let largest = cache.closest(artwork, u32::MAX)?;
    cache.slots.get(&largest)?.art()
}

/// The colors of a picture, once it was decoded in any size.
pub fn palette(artwork: &Artwork, seed: u64, cx: &App) -> Option<Palette> {
    match artwork {
        Artwork::None => (seed != 0).then(|| Palette::from_seed(seed)),
        _ => {
            let known = services(cx).artwork.read(cx).known.get(artwork)?;
            Some(known.palette)
        }
    }
}

/// The color to tint a page with that shows this picture.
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

    /// Starts as many downloads as the limit allows, with none of the pictures
    /// on this machine.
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
        // One of them is also on the next page.
        cache.look(&key(1, SMALL), next, turned);
        cache.look(&key(50, SMALL), next, turned);
        assert_eq!(asked(&mut cache), []);

        // The bar is notified, as it may simply not have been redrawn.
        assert_eq!(cache.leave(turned), HashSet::from([page, bar]));
        assert_eq!(asked(&mut cache), [key(50, SMALL)]);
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
        // Scrolling back requests it again.
        cache.look(&key(1, SMALL), list, start + GONE * 2);
        assert_eq!(asked(&mut cache), [key(1, SMALL)]);
    }

    #[test]
    fn pictures_take_no_more_memory_than_they_may() {
        let hold = |cache: &mut ArtworkCache, number| {
            let made = Decoded {
                picture: Arc::new(RenderImage::from_frames([])),
                palette: Palette::NEUTRAL,
            };
            cache.hold(key(number, LARGE), made);
        };
        let mut cache = ArtworkCache::new();
        // Once from disk as a stand-in, and once because it was requested.
        hold(&mut cache, 0);
        hold(&mut cache, 0);
        for number in 1..60 {
            // A picture that is shown stays, even in place of another size.
            assert!(cache.stand_in(&key(0, 0).0, 1_200).is_some());
            hold(&mut cache, number);
            cache.let_go(MOST_ROOM);
            assert!(cache.bytes <= MOST_ROOM);
        }
        let there = cache.slots.values().filter_map(Slot::art).count();
        assert_eq!(cache.bytes, there * size_of(LARGE));
    }
}

#[cfg(all(test, feature = "devtools"))]
mod window_tests {
    use gpui::TestAppContext;
    use lapis_fixtures::PictureLine;

    use super::*;
    use crate::made_up::{self, until};

    #[gpui::test]
    fn a_damaged_file_is_not_the_picture_missing(cx: &mut TestAppContext) {
        const ADDRESS: &str = "http://pictures.example/a.jpg";
        let world = made_up::start(cx);
        world.backend.set_picture_line(PictureLine::Cut);
        let cache = cx.read(|cx| services(cx).artwork.clone());
        let keep = |file: &[u8], cx: &mut TestAppContext| {
            let kept = cx.read(|cx| services(cx).engine.pictures().keep(ADDRESS, 200, file));
            kept.expect("the picture cache should be writable");
        };
        let artwork = Artwork::Remote(ADDRESS.into());
        let view = cx.new(|_| ());
        let draw = |cx: &mut TestAppContext| {
            cache.update(cx, |cache, cx| {
                cache.get(&artwork, 100, view.entity_id(), cx)
            })
        };

        keep(b"half a pict", cx);
        draw(cx);
        // It was then requested from the network, and will be again.
        let key = (artwork.clone(), 100);
        until(cx, "the failure", |cx| {
            cache.read(cx).failures.contains_key(&key)
        });
        let mut png = Cursor::new(Vec::new());
        image::RgbImage::new(200, 200)
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("encoding to memory should succeed");
        keep(&png.into_inner(), cx);
        cx.executor().advance_clock(AGAIN[0]);
        draw(cx);
        until(cx, "the picture", |cx| {
            matches!(cache.read(cx).slots.get(&key), Some(Slot::Ready { .. }))
        });
    }
}
