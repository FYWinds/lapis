//! The frame that every page scrolls in. A page fills the whole window and
//! scrolls below the glass; its content begins to the right of the sidebar and
//! below the top bar. The frame also draws navigation aids for long pages: a
//! scroll bar, a draggable bubble that shows the position in a list, and a
//! button that scrolls back to the current song.

mod bar;
mod frame;
mod short;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, IntoElement, Pixels, Point, ScrollHandle, SharedString, Window, canvas, point,
    prelude::*, px, size,
};
use gpui_base::Easing;

use crate::metrics::{BAR_ROOM, BATCH_ROOM, FLOAT_GAP, TOP_BAR};
use crate::rows::Headings;
use crate::{PageRoom, Rgb, motion};

pub use frame::PageFrame;
pub use short::short_bar;

/// Distance from the end of the scroll bar to the bottom of the window.
const BOTTOM: f32 = BAR_ROOM + FLOAT_GAP;
/// Distance from the end of a page's content to the bottom of the window, when
/// it is scrolled all the way down.
const END: f32 = BAR_ROOM + 16.;
/// Dragging something closer than this to an end of the page scrolls the page.
const ROLL_TOP: f32 = 100.;
const ROLL_BOTTOM: f32 = 120.;
/// Speed of that in pixels per second: for every pixel closer, and at most.
const ROLL_RATE: f32 = 20.;
const ROLL_MOST: f32 = 2160.;
/// How fast the page approaches the position set by the wheel, per second.
const WHEEL_RATE: f32 = 18.;
/// Over distances larger than this, the page jumps instead of gliding.
const GLIDE_LIMIT: f32 = 4000.;
const GLIDE: Duration = Duration::from_millis(420);
/// How long a row stays highlighted after the page has scrolled to it.
const LIGHT: Duration = Duration::from_millis(1300);

/// Height at the bottom of a page that the player bar and the lyric island cover.
fn covered(cx: &App) -> f32 {
    BOTTOM + PageRoom::get(cx).island.as_f32()
}

/// The same for the rows of a list, which the bar for several selected rows can
/// cover as well.
fn covered_rows(cx: &App) -> f32 {
    let room = PageRoom::get(cx);
    let bars = if room.batch { END + BATCH_ROOM } else { BOTTOM };
    bars + room.island.as_f32()
}

/// A position in a long list where dragging stops, such as a month or a letter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Index of its first row.
    pub row: usize,
    pub label: SharedString,
    /// Shared with the places around it, such as their year. The scroll bar
    /// marks where it changes; empty for no mark.
    pub group: SharedString,
}

/// Information for the [`PageFrame`] about the long list in it.
#[derive(Clone, Default)]
pub struct ListGuide {
    /// In the order of their rows; empty for a list in no particular order.
    pub places: Rc<[Place]>,
    /// The row of the current song, if it is in the list.
    pub playing: Option<usize>,
}

/// Position of the rows of the page's list, as last drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RowSpan {
    /// Distance from the left edge of the page, and width of the rows.
    left: f32,
    width: f32,
    /// Top of the first row, measured from the top of the page's content.
    top: f32,
    /// Height of the head that sticks above the rows.
    head: f32,
    row: f32,
    count: usize,
}

#[derive(Debug, Clone, Copy)]
enum Glide {
    /// Following the wheel; `at` is the time of the last step.
    Wheel { to: f32, at: Instant },
    /// Scrolling to a requested position.
    Led { from: f32, to: f32, since: Instant },
}

/// The colors a page gives to its surroundings.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Look {
    /// The color of its cover, for the top of the page.
    pub tint: Option<Rgb>,
    /// The colors behind the whole page, and their strength.
    pub field: Option<([Rgb; 4], f32)>,
}

#[derive(Default)]
struct Inner {
    handle: ScrollHandle,
    glide: Cell<Option<Glide>>,
    /// Scroll offset in the last frame.
    seen: Cell<Pixels>,
    title_end: Cell<Option<f32>>,
    rows: Cell<Option<RowSpan>>,
    /// The headings between those rows. Positions along the scroll bar ignore
    /// them: a list long enough to have the bubble has no headings.
    headings: RefCell<Headings>,
    stuck: Cell<bool>,
    lit: Cell<Option<(usize, Instant)>>,
    /// A row to reveal as soon as there are rows.
    sought: Cell<Option<usize>>,
    look: Cell<Look>,
    /// Extra space at the end of the page for the bar for several selected rows.
    batch_foot: Cell<f32>,
    rolling: Rolling,
    bar: RefCell<bar::Bar>,
}

/// The scroll position of a page, and what the frame around it needs to know.
/// The page keeps it for its whole lifetime, so that it returns to the same
/// position.
#[derive(Clone, Default)]
pub struct PageScroll(Rc<Inner>);

/// Scrolls while something is dragged close to an end of a scrolled area.
#[derive(Default)]
pub struct Rolling(Cell<Option<Instant>>);

impl Rolling {
    /// How far to scroll in this frame. `way` is how far the pointer is into the
    /// area that scrolls, and negative at the top.
    pub fn step(&self, way: f32) -> f32 {
        let now = Instant::now();
        // Avoids a jump on the first frame, or after a slow one.
        let passed = (self.0.replace(Some(now)))
            .map_or(Duration::ZERO, |last| now - last)
            .min(Duration::from_millis(50));
        (way * ROLL_RATE).clamp(-ROLL_MOST, ROLL_MOST) * passed.as_secs_f32()
    }

    pub fn stop(&self) {
        self.0.set(None);
    }
}

/// Compares identity: two pages scrolled equally far are not equal.
impl PartialEq for PageScroll {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl PageScroll {
    pub fn new() -> Self {
        Self::default()
    }

    /// How far the page is scrolled down.
    pub fn offset(&self) -> Pixels {
        -self.0.handle.offset().y
    }

    fn set(&self, offset: f32) {
        let x = self.0.handle.offset().x;
        self.0.handle.set_offset(point(x, px(-offset)));
    }

    fn most(&self) -> f32 {
        self.0.handle.max_offset().y.as_f32()
    }

    fn page_height(&self) -> f32 {
        self.0.handle.bounds().size.height.as_f32()
    }

    /// Whether part of the page is under the top bar.
    pub fn is_under(&self) -> bool {
        self.offset() > px(2.)
    }

    /// Whether the page's title has scrolled under the top bar, which then
    /// shows it instead.
    pub fn is_titled(&self) -> bool {
        self.0
            .title_end
            .get()
            .is_some_and(|end| self.offset().as_f32() > end - TOP_BAR)
    }

    /// Whether the head of a list is stuck under the top bar.
    pub fn is_headed(&self) -> bool {
        self.0.stuck.get()
    }

    /// Tracks the position of the page's title. Put it into the `relative`
    /// element that holds the title.
    pub fn title_marker(&self) -> impl IntoElement + use<> {
        let this = self.clone();
        canvas(
            move |bounds: Bounds<Pixels>, _, _| {
                let page = this.0.handle.bounds().top();
                let end = bounds.bottom() - page + this.offset();
                this.0.title_end.set(Some(end.as_f32()));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
        .size_full()
    }

    /// Records where the rows are drawn. If the content above them grew or
    /// shrank while the rows cover the page, the page is scrolled by the same
    /// distance so that the same rows stay in view. Returns that distance.
    pub(crate) fn note_rows(
        &self,
        bounds: Bounds<Pixels>,
        head: Pixels,
        row: Pixels,
        count: usize,
        headings: &Headings,
    ) -> Pixels {
        let offset = self.offset().as_f32();
        let top = (bounds.top() - self.0.handle.bounds().top()).as_f32() + offset;
        let span = RowSpan {
            left: (bounds.left() - self.0.handle.bounds().left()).as_f32(),
            width: bounds.size.width.as_f32(),
            top,
            head: head.as_f32(),
            row: row.as_f32(),
            count,
        };
        self.0.headings.replace(headings.clone());
        let before = self.0.rows.replace(Some(span));
        let moved = before
            .filter(|before| offset > before.offset_of(0) + 1.)
            .map_or(0., |before| top - before.top);
        if moved.abs() < 0.5 {
            return px(0.);
        }
        self.carry(moved);
        px(moved)
    }

    /// Scrolls by `moved`, and shifts a running scroll animation as well.
    fn carry(&self, moved: f32) {
        self.set(self.offset().as_f32() + moved);
        let glide = self.0.glide.get().map(|glide| match glide {
            Glide::Wheel { to, at } => Glide::Wheel { to: to + moved, at },
            Glide::Led { from, to, since } => Glide::Led {
                from: from + moved,
                to: to + moved,
                since,
            },
        });
        self.0.glide.set(glide);
    }

    /// The first visible row, once rows before it are out of sight. `None` as
    /// long as the top of the list is visible.
    pub fn first_row(&self) -> Option<usize> {
        let span = self.0.rows.get()?;
        let under = self.offset().as_f32() - span.offset_of(0);
        (under >= span.row).then_some((under / span.row) as usize)
    }

    /// The first row below the head of the list that is not cut off. This is the
    /// number of rows if all of them are scrolled out of view at the top.
    pub fn first_whole_row(&self) -> usize {
        self.0.rows.get().map_or(0, |span| {
            // Allow half a pixel for rounding.
            let top = self.offset().as_f32() + TOP_BAR + span.head - span.top - 0.5;
            let headings = self.0.headings.borrow();
            headings.rows_above(top, span.row, span.count)
        })
    }

    /// Keeps the same rows in view after this many rows were added above them,
    /// or removed if negative.
    pub fn shift_rows(&self, rows: f32) {
        if let Some(span) = self.0.rows.get() {
            self.carry(rows * span.row);
        }
    }

    /// Top of a row, measured from the top of the page's content.
    fn row_top(&self, span: RowSpan, row: usize) -> f32 {
        span.top + self.0.headings.borrow().top(row, span.row)
    }

    /// Bounds of a row in the window, as last drawn.
    pub fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let span = self.0.rows.get()?;
        let page = self.0.handle.bounds();
        let top = self.row_top(span, row) - self.offset().as_f32();
        let corner = page.origin + point(px(span.left), px(top));
        Some(Bounds::new(corner, size(px(span.width), px(span.row))))
    }

    /// The part of the window in which rows can be visible: as wide as the
    /// rows, and between the top bar and the player bar. It continues below the
    /// last row of a short list, but not under a panel that covers the page.
    pub fn rows_area(&self, cx: &App) -> Option<Bounds<Pixels>> {
        let span = self.0.rows.get()?;
        let page = self.0.handle.bounds();
        let left = page.left() + px(span.left);
        let right = (left + px(span.width)).min(page.right() - PageRoom::get(cx).covered);
        Some(Bounds::from_corners(
            point(left, page.top() + px(TOP_BAR)),
            point(right, page.bottom() - px(BAR_ROOM)),
        ))
    }

    /// The gap between two rows that is closest to `y` in the window, as the
    /// number of rows above it.
    pub fn gap_at(&self, y: Pixels) -> Option<usize> {
        let span = self.0.rows.get()?;
        let y = (y - self.0.handle.bounds().top() + self.offset()).as_f32();
        // Past the middle of a row, a position counts as below it.
        let y = y - span.top - span.row / 2.;
        let headings = self.0.headings.borrow();
        Some(headings.rows_above(y, span.row, span.count))
    }

    /// How many rows are visible at a time.
    pub fn rows_in_view(&self, cx: &App) -> usize {
        self.0.rows.get().map_or(1, |span| {
            (self.rows_room(span, cx) / span.row).max(1.) as usize
        })
    }

    /// Height of the visible part of the page below the head of the list.
    fn rows_room(&self, span: RowSpan, cx: &App) -> f32 {
        self.page_height() - TOP_BAR - span.head - covered_rows(cx)
    }

    /// Returns the space to add at the end of the page, so that the last row can
    /// be scrolled clear of the bar for several selected rows. When the bar
    /// disappears, the space stays until it is scrolled out of view. Otherwise
    /// the rows would move under the pointer, between the clicks of a double
    /// click for example.
    fn batch_foot(&self, cx: &App) -> f32 {
        let foot = if PageRoom::get(cx).batch {
            BATCH_ROOM
        } else {
            let before = self.0.batch_foot.get();
            let end = self.most() - before;
            (self.offset().as_f32() - end).clamp(0., before)
        };
        self.0.batch_foot.set(foot);
        foot
    }

    /// Scrolls just far enough to show all of a row.
    pub fn show_row(&self, row: usize, cx: &App) {
        let Some(span) = self.0.rows.get() else {
            return;
        };
        let highest = self.row_top(span, row) - TOP_BAR - span.head;
        let lowest = highest + span.row - self.rows_room(span, cx);
        let offset = self.offset().as_f32();
        let to = offset.clamp(lowest.min(highest), highest);
        if to != offset {
            self.0.glide.set(None);
            // The next layout limits this to the end of the page, which can be
            // farther down than in the last one.
            self.set(to.max(0.));
        }
    }

    /// Call this for every frame while rows are dragged. Scrolls faster the
    /// closer the pointer is to the end of the page, but not while it is to the
    /// left or right of the rows. Returns whether the page could scroll.
    pub fn roll(&self, at: Point<Pixels>, cx: &App) -> bool {
        let is_beside =
            (self.rows_area(cx)).is_none_or(|area| at.x < area.left() || at.x >= area.right());
        let y = (at.y - self.0.handle.bounds().top()).as_f32();
        let (above, below) = (ROLL_TOP - y, y - (self.page_height() - ROLL_BOTTOM));
        let way = if is_beside {
            0.
        } else if above > 0. {
            -above
        } else {
            below.max(0.)
        };
        let (offset, most) = (self.offset().as_f32(), self.most().max(0.));
        if way == 0. || (way < 0. && offset <= 0.) || (way > 0. && offset >= most) {
            self.0.rolling.stop();
            return false;
        }
        let by = self.0.rolling.step(way);
        self.0.glide.set(None);
        self.set((offset + by).clamp(0., most));
        true
    }

    /// Whether the user is dragging the scroll bar.
    pub fn is_dragged(&self) -> bool {
        self.0.bar.borrow().drag.is_some()
    }

    pub(crate) fn look(&self) -> Look {
        self.0.look.get()
    }

    pub(crate) fn note_stuck(&self, stuck: bool) {
        self.0.stuck.set(stuck);
    }

    /// Jumps to an offset, when the content of the page has been replaced.
    pub fn jump(&self, offset: Pixels) {
        self.0.glide.set(None);
        self.0.rows.set(None);
        self.set(offset.as_f32().max(0.));
    }

    /// Scrolls back up to an offset, if the page is scrolled past it.
    pub fn rest_at(&self, offset: Pixels) {
        if self.offset() > offset {
            self.0.glide.set(None);
            self.set(offset.as_f32().max(0.));
        }
    }

    /// Scrolls the page to follow something in it that has moved.
    pub fn scroll_by(&self, by: Pixels) {
        self.0.glide.set(None);
        self.set((self.offset() + by).as_f32().max(0.));
    }

    /// Scrolls to the top, gliding if it is not far.
    pub fn to_top(&self) {
        self.lead(0.);
    }

    /// Whether a row is waiting to be revealed once the rows are laid out.
    pub(crate) fn is_seeking(&self) -> bool {
        self.0.sought.get().is_some()
    }

    /// Scrolls a row of the list to the middle and highlights it for a moment,
    /// as soon as there are rows.
    pub fn reveal_row(&self, row: usize) {
        let Some(span) = self.0.rows.get() else {
            return self.0.sought.set(Some(row));
        };
        let middle = self.row_top(span, row) + 0.5 * span.row;
        self.lead(middle - self.page_height() / 2.);
        self.0.lit.set(Some((row, Instant::now())));
    }

    fn lead(&self, to: f32) {
        let from = self.offset().as_f32();
        let to = to.clamp(0., self.most().max(0.));
        if (to - from).abs() > GLIDE_LIMIT || to == from {
            self.0.glide.set(None);
            self.set(to);
        } else {
            let since = Instant::now();
            self.0.glide.set(Some(Glide::Led { from, to, since }));
        }
    }

    /// How strongly `row` is highlighted, from 0 to 1.
    pub(crate) fn light(&self, row: usize, window: &mut Window, cx: &App) -> f32 {
        let Some((lit, since)) = self.0.lit.get().filter(|(lit, _)| *lit == row) else {
            return 0.;
        };
        let gone = motion::since(since, LIGHT, Easing::Linear, window, cx);
        if gone >= 1. {
            self.0.lit.set(None);
        } else if let Some(Glide::Led { .. }) = self.0.glide.get() {
            // The highlight only starts to fade when the page has arrived.
            self.0.lit.set(Some((lit, Instant::now())));
        }
        (1.4 * (1. - gone)).min(1.)
    }

    /// Advances the scroll animation by one frame.
    fn advance(&self, window: &mut Window, cx: &App) {
        if self.0.rows.get().is_some()
            && let Some(row) = self.0.sought.take()
        {
            self.reveal_row(row);
        }
        let next = match self.0.glide.get() {
            None => return,
            Some(_) if cx.reduce_motion() => {
                if let Some(Glide::Wheel { to, .. } | Glide::Led { to, .. }) = self.0.glide.get() {
                    self.set(to);
                }
                None
            }
            Some(Glide::Wheel { to, at }) => {
                let now = Instant::now();
                let passed = (now - at).as_secs_f32().min(0.05);
                let from = self.offset().as_f32();
                let left = (to - from) * (-WHEEL_RATE * passed).exp();
                let arrived = left.abs() < 0.4;
                self.set(if arrived { to } else { to - left });
                (!arrived).then_some(Glide::Wheel { to, at: now })
            }
            Some(glide @ Glide::Led { from, to, since }) => {
                let done = motion::since(since, GLIDE, motion::EMPHASIZED_OUT, window, cx);
                self.set(from + (to - from) * done);
                (done < 1.).then_some(glide)
            }
        };
        self.0.glide.set(next);
        if next.is_some() {
            window.request_animation_frame();
        }
    }

    /// Scrolls smoothly by a turn of the wheel, in pixels; positive is down.
    fn wheel(&self, by: f32) {
        let now = Instant::now();
        let (from, at) = match self.0.glide.get() {
            Some(Glide::Wheel { to, at }) => (to, at),
            _ => (self.offset().as_f32(), now),
        };
        let to = (from + by).clamp(0., self.most().max(0.));
        self.0.glide.set(Some(Glide::Wheel { to, at }));
    }
}

impl RowSpan {
    /// Height of the content above the list, in rows.
    fn before(self) -> f32 {
        (self.top - TOP_BAR - self.head) / self.row
    }

    /// The row for a position on the bar: the first one at its top, the last one
    /// at its end, and in between one that is on screen.
    fn row_at(self, at: f32) -> usize {
        let run = self.count as f32 + self.before();
        let row = (at * run - self.before()).max(0.) as usize;
        row.min(self.count.saturating_sub(1))
    }

    /// Position of a row on the bar.
    fn at_row(self, row: usize) -> f32 {
        let run = self.count as f32 + self.before();
        ((row as f32 + self.before()) / run).clamp(0., 1.)
    }

    /// The scroll offset at which this row is the first below the list's head.
    fn offset_of(self, row: usize) -> f32 {
        self.top - TOP_BAR - self.head + row as f32 * self.row
    }
}
