//! The frame every page scrolls in. A page fills the whole window and slides
//! under all glass; its content begins right of the sidebar and below the top
//! bar. The frame also draws what helps to get about in something long: a
//! scroll bar, the bubble that says where one is in a list and can be dragged,
//! and the button that leads back to the song that plays.

mod bar;
mod frame;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, IntoElement, Pixels, ScrollHandle, SharedString, Window, canvas, point,
    prelude::*, px, size,
};
use gpui_base::Easing;

use crate::metrics::{BAR_ROOM, FLOAT_GAP, TOP_BAR};
use crate::rows::Headings;
use crate::{Rgb, motion};

pub use frame::PageFrame;

/// The scroll bar ends this far above the window's bottom.
const BOTTOM: f32 = BAR_ROOM + FLOAT_GAP;
/// What is dragged closer to the ends of the page than this scrolls it.
const ROLL_TOP: f32 = 100.;
const ROLL_BOTTOM: f32 = 120.;
/// How fast, in pixels a second: for every pixel that it is closer, and at most.
const ROLL_RATE: f32 = 20.;
const ROLL_MOST: f32 = 2160.;
/// How fast the page closes in on where the wheel sent it, per second.
const WHEEL_RATE: f32 = 18.;
/// Farther than this one jumps instead of gliding.
const GLIDE_LIMIT: f32 = 4000.;
const GLIDE: Duration = Duration::from_millis(420);
/// How long a row stays lit after one was led to it.
const LIGHT: Duration = Duration::from_millis(1300);

/// A place in a long list to stop at while dragging: a month, a letter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// Its first row.
    pub row: usize,
    pub label: SharedString,
    /// What the places around it share, such as their year. Marked along the
    /// scroll bar where it changes; empty for none.
    pub group: SharedString,
}

/// What a [`PageFrame`] knows about the long list in it.
#[derive(Clone, Default)]
pub struct ListGuide {
    /// In order of their rows; none for a list in no particular order.
    pub places: Rc<[Place]>,
    /// The row of the song that plays, if it is in the list.
    pub playing: Option<usize>,
}

/// Where the rows of the page's list are, as last drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RowSpan {
    /// From the page's left edge, and how wide they are.
    left: f32,
    width: f32,
    /// The first row's top, from the top of the page's content.
    top: f32,
    /// What sticks above the rows.
    head: f32,
    row: f32,
    count: usize,
}

#[derive(Debug, Clone, Copy)]
enum Glide {
    /// Following the wheel, last moved at this time.
    Wheel { to: f32, at: Instant },
    /// Led somewhere.
    Led { from: f32, to: f32, since: Instant },
}

/// The colours a page brings to what is around it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Look {
    /// The colour of its cover, for its top.
    pub tint: Option<Rgb>,
    /// The colours all of it is in, and how strongly.
    pub field: Option<([Rgb; 4], f32)>,
}

#[derive(Default)]
struct Inner {
    handle: ScrollHandle,
    glide: Cell<Option<Glide>>,
    /// How far the page was scrolled in the last frame.
    seen: Cell<Pixels>,
    title_end: Cell<Option<f32>>,
    rows: Cell<Option<RowSpan>>,
    /// What stands between those rows. The places along the bar do not count
    /// it: a list long enough to be dragged through has none.
    headings: RefCell<Headings>,
    stuck: Cell<bool>,
    lit: Cell<Option<(usize, Instant)>>,
    /// A row that was to be shown before there were any.
    sought: Cell<Option<usize>>,
    look: Cell<Look>,
    /// When something dragged to an end of the page scrolled it last.
    rolled: Cell<Option<Instant>>,
    bar: RefCell<bar::Bar>,
}

/// Where a page is scrolled to, and what the frame around it needs to know.
/// The page keeps one for as long as it lives; that is what brings one back
/// to the same place.
#[derive(Clone, Default)]
pub struct PageScroll(Rc<Inner>);

/// The same place, not one that happens to be scrolled as far.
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

    /// Whether the page's title has gone under the top bar, which then shows
    /// it instead.
    pub fn is_titled(&self) -> bool {
        self.0
            .title_end
            .get()
            .is_some_and(|end| self.offset().as_f32() > end - TOP_BAR)
    }

    /// Whether the head of a list has stopped under the top bar.
    pub fn is_headed(&self) -> bool {
        self.0.stuck.get()
    }

    /// Put into the `relative` element that holds the page's title.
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

    /// Told where the rows are drawn. When what is above them grew or shrank
    /// while they cover the page, one goes on looking at the same rows: the
    /// page is scrolled by as much, which is the answer.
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

    /// Scrolls together with what moved, also where one is led to.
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

    /// The first row one sees while the ones before it are out of sight.
    /// `None` as long as the top of the list shows.
    pub fn first_row(&self) -> Option<usize> {
        let span = self.0.rows.get()?;
        let under = self.offset().as_f32() - span.offset_of(0);
        (under >= span.row).then_some((under / span.row) as usize)
    }

    /// So many rows more are above the ones one looks at, or fewer: goes on
    /// looking at the same ones.
    pub fn shift_rows(&self, rows: f32) {
        if let Some(span) = self.0.rows.get() {
            self.carry(rows * span.row);
        }
    }

    /// Where a row begins, from the top of the page's content.
    fn row_top(&self, span: RowSpan, row: usize) -> f32 {
        span.top + self.0.headings.borrow().top(row, span.row)
    }

    /// Where a row is in the window, as last drawn.
    pub fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let span = self.0.rows.get()?;
        let page = self.0.handle.bounds();
        let top = self.row_top(span, row) - self.offset().as_f32();
        let corner = page.origin + point(px(span.left), px(top));
        Some(Bounds::new(corner, size(px(span.width), px(span.row))))
    }

    /// Between which rows a place in the window is: the number of rows above
    /// it.
    pub fn gap_at(&self, y: Pixels) -> Option<usize> {
        let span = self.0.rows.get()?;
        let y = (y - self.0.handle.bounds().top() + self.offset()).as_f32();
        // Past its middle a place counts as below the row.
        let y = y - span.top - span.row / 2.;
        let headings = self.0.headings.borrow();
        Some(headings.rows_above(y, span.row, span.count))
    }

    /// How many rows one sees at a time.
    pub fn rows_in_view(&self) -> usize {
        self.0.rows.get().map_or(1, |span| {
            let room = self.page_height() - TOP_BAR - span.head - BOTTOM;
            (room / span.row).max(1.) as usize
        })
    }

    /// Scrolls as little as it takes to see all of a row.
    pub fn show_row(&self, row: usize) {
        let Some(span) = self.0.rows.get() else {
            return;
        };
        let highest = self.row_top(span, row) - TOP_BAR - span.head;
        let lowest = highest + span.row - (self.page_height() - TOP_BAR - span.head - BOTTOM);
        let offset = self.offset().as_f32();
        let to = offset.clamp(lowest.min(highest), highest);
        if to != offset {
            self.0.glide.set(None);
            self.set(to.clamp(0., self.most().max(0.)));
        }
    }

    /// While something is dragged there, for every frame: scrolls the faster the
    /// closer the pointer is to the end of the page. Whether it could.
    pub fn roll(&self, y: Pixels) -> bool {
        let y = (y - self.0.handle.bounds().top()).as_f32();
        let (above, below) = (ROLL_TOP - y, y - (self.page_height() - ROLL_BOTTOM));
        let way = if above > 0. { -above } else { below.max(0.) };
        let (offset, most) = (self.offset().as_f32(), self.most().max(0.));
        if way == 0. || (way < 0. && offset <= 0.) || (way > 0. && offset >= most) {
            self.0.rolled.set(None);
            return false;
        }
        let now = Instant::now();
        // The first frame, or one that took long, does not make it leap.
        let passed = (self.0.rolled.replace(Some(now)))
            .map_or(Duration::ZERO, |last| now - last)
            .min(Duration::from_millis(50));
        let by = (way * ROLL_RATE).clamp(-ROLL_MOST, ROLL_MOST) * passed.as_secs_f32();
        self.0.glide.set(None);
        self.set((offset + by).clamp(0., most));
        true
    }

    /// Whether somebody holds the scroll bar.
    pub fn is_dragged(&self) -> bool {
        self.0.bar.borrow().drag.is_some()
    }

    pub(crate) fn look(&self) -> Look {
        self.0.look.get()
    }

    pub(crate) fn note_stuck(&self, stuck: bool) {
        self.0.stuck.set(stuck);
    }

    /// Goes to a place at once, for other content than what was there.
    pub fn jump(&self, offset: Pixels) {
        self.0.glide.set(None);
        self.0.rows.set(None);
        self.set(offset.as_f32().max(0.));
    }

    /// Back up to a place, if the page is scrolled past it.
    pub fn rest_at(&self, offset: Pixels) {
        if self.offset() > offset {
            self.0.glide.set(None);
            self.set(offset.as_f32().max(0.));
        }
    }

    /// Moves the page along with something in it that changed its place.
    pub fn scroll_by(&self, by: Pixels) {
        self.0.glide.set(None);
        self.set((self.offset() + by).as_f32().max(0.));
    }

    /// Goes to the top, gliding if it is not far.
    pub fn to_top(&self) {
        self.lead(0.);
    }

    /// Whether a row waits for the rows to be laid out.
    pub(crate) fn is_seeking(&self) -> bool {
        self.0.sought.get().is_some()
    }

    /// Brings a row of the list to the middle and lights it up for a moment,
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

    /// How strongly `row` is lit, from 0 to 1.
    pub(crate) fn light(&self, row: usize, window: &mut Window, cx: &App) -> f32 {
        let Some((lit, since)) = self.0.lit.get().filter(|(lit, _)| *lit == row) else {
            return 0.;
        };
        let gone = motion::since(since, LIGHT, Easing::Linear, window, cx);
        if gone >= 1. {
            self.0.lit.set(None);
        } else if let Some(Glide::Led { .. }) = self.0.glide.get() {
            // It waits for the page to arrive.
            self.0.lit.set(Some((lit, Instant::now())));
        }
        (1.4 * (1. - gone)).min(1.)
    }

    /// Moves the page on its way to where it is going.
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

    /// The wheel turned by so many pixels, downwards positive.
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
    /// Rows the list starts behind the page's top.
    fn before(self) -> f32 {
        (self.top - TOP_BAR - self.head) / self.row
    }

    /// The row meant by a place on the bar: at its top the first one, at its
    /// end the last one, in between one that is on screen.
    fn row_at(self, at: f32) -> usize {
        let run = self.count as f32 + self.before();
        let row = (at * run - self.before()).max(0.) as usize;
        row.min(self.count.saturating_sub(1))
    }

    /// Where on the bar a row is.
    fn at_row(self, row: usize) -> f32 {
        let run = self.count as f32 + self.before();
        ((row as f32 + self.before()) / run).clamp(0., 1.)
    }

    /// Scrolled so far, this row is the first below the list's head.
    fn offset_of(self, row: usize) -> f32 {
        self.top - TOP_BAR - self.head + row as f32 * self.row
    }
}
