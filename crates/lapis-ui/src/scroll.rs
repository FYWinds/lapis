//! The frame every page scrolls in. A page fills the whole window and slides
//! under all glass; its content begins right of the sidebar and below the top
//! bar. The frame also draws what helps to get about in something long: a
//! scroll bar, the bubble that says where one is in a list and can be dragged,
//! and the button that leads back to the song that plays.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, DispatchPhase, ElementId, EntityId, FontWeight, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    RenderOnce, ScrollDelta, ScrollEvent, ScrollHandle, SharedString, Task, Window, canvas, div,
    linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use gpui_base::{Easing, spring, transition};

use crate::floating;
use crate::metrics::{BAR_ROOM, FLOAT_GAP, GUTTER, LIST_OUTSET, PAGE_LEFT, TOP_BAR};
use crate::rows::Headings;
use crate::tip::tipped;
use crate::toast::has_toasts;
use crate::{ActiveTheme, Glass, GlassButton, Icon, IconName, PageRoom, Rgb, format, motion};

/// Rows from which a list has the bubble.
const LONG: usize = 400;
/// The scroll bar ends this far above the window's bottom.
const BOTTOM: f32 = BAR_ROOM + FLOAT_GAP;
const LEAST_THUMB: f32 = 28.;
/// From a page's left edge to its lists.
const LIST_LEFT: f32 = GUTTER - LIST_OUTSET;
/// What is dragged closer to the ends of the page than this scrolls it.
const ROLL_TOP: f32 = 100.;
const ROLL_BOTTOM: f32 = 120.;
/// This close to the right edge the pointer brings the scroll bar out.
const NEAR: f32 = 28.;
const BUBBLE: f32 = 34.;
/// Pixels a millisecond from which scrolling counts as travelling.
const FAST: f32 = 4.;
/// How long the bubble stays after that.
const LINGER: Duration = Duration::from_millis(700);
/// One notch of a mouse wheel is three lines, a hundred pixels as in browsers.
const LINE: f32 = 100. / 3.;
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

#[derive(Debug, Clone, Copy)]
struct Drag {
    /// From the thumb's middle to where the pointer took hold of it.
    grip: f32,
    /// Where on the bar the thumb is, from 0 to 1.
    at: f32,
    row: Option<usize>,
}

#[derive(Default)]
struct Bar {
    near: bool,
    drag: Option<Drag>,
    /// After a drag the thumb goes from here to where the page really is.
    settle: Option<(f32, Instant)>,
    /// The bubble shows until then.
    travelling: Option<Instant>,
    /// Where the bubble is, while it shows.
    bubble: Option<Bounds<Pixels>>,
    /// Offset and time of the last frame.
    last: Option<(f32, Instant)>,
    /// Draws once more when that is over.
    wake: Option<(Instant, Task<()>)>,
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
    /// The colour of the page's cover, for its top.
    tint: Cell<Option<Rgb>>,
    /// The colours all of the page is in, and how strongly.
    field: Cell<Option<([Rgb; 4], f32)>>,
    bar: RefCell<Bar>,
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

    /// Where a row begins in the window, as last drawn.
    pub fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        let span = self.0.rows.get()?;
        let page = self.0.handle.bounds();
        let top = self.row_top(span, row) - self.offset().as_f32();
        let corner = point(
            page.left() + px(PAGE_LEFT + LIST_LEFT),
            page.top() + px(top),
        );
        Some(Bounds::new(corner, size(px(0.), px(span.row))))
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

    /// While something is dragged there: scrolls the faster the closer the
    /// pointer is to the end of the page. Whether it could.
    pub fn roll(&self, y: Pixels) -> bool {
        let y = (y - self.0.handle.bounds().top()).as_f32();
        let (above, below) = (ROLL_TOP - y, y - (self.page_height() - ROLL_BOTTOM));
        let way = if above > 0. { -above } else { below.max(0.) };
        let offset = self.offset().as_f32();
        let to = (offset + (way / 6.).clamp(-18., 18.)).clamp(0., self.most().max(0.));
        if to == offset {
            return false;
        }
        self.0.glide.set(None);
        self.set(to);
        true
    }

    /// Whether somebody holds the scroll bar.
    pub fn is_dragged(&self) -> bool {
        self.0.bar.borrow().drag.is_some()
    }

    pub(crate) fn tint(&self) -> Option<Rgb> {
        self.0.tint.get()
    }

    pub(crate) fn field(&self) -> Option<([Rgb; 4], f32)> {
        self.0.field.get()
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

// ---------------------------------------------------------------- the scroll bar

/// The bar and its thumb, in pixels from the bar's top.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Track {
    length: f32,
    thumb: f32,
}

impl Track {
    fn new(page: f32, most: f32) -> Self {
        let length = (page - TOP_BAR - BOTTOM).max(LEAST_THUMB);
        let thumb = (length * page / (page + most)).clamp(LEAST_THUMB, length);
        Self { length, thumb }
    }

    /// The thumb's top with the page `at` between its top (0) and its end (1).
    fn top(self, at: f32) -> f32 {
        (self.length - self.thumb) * at
    }

    fn middle(self, at: f32) -> f32 {
        self.top(at) + self.thumb / 2.
    }

    /// Where the page is with the thumb's middle there.
    fn at(self, middle: f32) -> f32 {
        let room = self.length - self.thumb;
        if room <= 0. {
            return 0.;
        }
        ((middle - self.thumb / 2.) / room).clamp(0., 1.)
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

/// The last place that begins at or before `row`.
fn place_at(places: &[Place], row: usize) -> Option<&Place> {
    places[..places.partition_point(|place| place.row <= row)].last()
}

/// Where a drag to `at` takes the page, and the row the bubble names. The
/// thumb stays with the pointer; the page stops where places begin.
fn drag_target(
    at: f32,
    most: f32,
    span: Option<RowSpan>,
    places: &[Place],
) -> (f32, Option<usize>) {
    let offset = at * most;
    let Some(span) = span else {
        return (offset, None);
    };
    let row = span.row_at(at);
    match place_at(places, row) {
        // Above the list there is only the page's header, and the end is the end.
        Some(place) if offset >= span.offset_of(0) && at < 0.9995 => {
            (span.offset_of(place.row).min(most), Some(place.row))
        }
        _ => (offset, Some(row)),
    }
}

/// Where each group begins along the bar, leaving out those too close to the
/// one before.
fn group_marks(places: &[Place], span: RowSpan, track: Track) -> Vec<(f32, SharedString)> {
    let mut marks: Vec<(f32, SharedString)> = Vec::new();
    let mut group = &SharedString::default();
    for place in places {
        if place.group == *group {
            continue;
        }
        group = &place.group;
        let y = track.middle(span.at_row(place.row));
        if marks.last().is_none_or(|(last, _)| y - last >= 24.) && !group.is_empty() {
            marks.push((y, group.clone()));
        }
    }
    marks
}

/// What the frame's handlers share.
#[derive(Clone)]
struct Grip {
    scroll: PageScroll,
    places: Rc<[Place]>,
    view: EntityId,
}

impl Grip {
    fn span(&self) -> Option<RowSpan> {
        self.scroll.0.rows.get().filter(|span| span.count >= LONG)
    }

    fn track(&self) -> Track {
        Track::new(self.scroll.page_height(), self.scroll.most())
    }

    /// The pointer along the bar.
    fn along(&self, y: Pixels) -> f32 {
        (y - self.scroll.0.handle.bounds().top()).as_f32() - TOP_BAR
    }

    fn begin(&self, event: &MouseDownEvent, on_bar: bool, cx: &mut App) {
        let track = self.track();
        let most = self.scroll.most();
        let at = self.scroll.offset().as_f32() / most.max(1.);
        let grip = self.along(event.position.y) - track.middle(at);
        self.scroll.0.glide.set(None);
        self.scroll.0.bar.borrow_mut().drag = Some(Drag {
            // On the empty bar the thumb comes to the pointer.
            grip: if on_bar && grip.abs() > track.thumb / 2. {
                0.
            } else {
                grip
            },
            at,
            row: None,
        });
        self.drag_to(event.position.y, cx);
    }

    fn drag_to(&self, y: Pixels, cx: &mut App) {
        let along = self.along(y);
        let (track, most) = (self.track(), self.scroll.most());
        let target = {
            let mut bar = self.scroll.0.bar.borrow_mut();
            let Some(drag) = &mut bar.drag else {
                return;
            };
            drag.at = track.at(along - drag.grip);
            let (offset, row) = drag_target(drag.at, most, self.span(), &self.places);
            drag.row = row;
            offset
        };
        self.scroll.set(target);
        cx.notify(self.view);
    }

    fn end(&self, cx: &mut App) {
        let mut bar = self.scroll.0.bar.borrow_mut();
        if let Some(drag) = bar.drag.take() {
            bar.settle = Some((drag.at, Instant::now()));
            bar.travelling = Some(Instant::now() + LINGER);
            cx.notify(self.view);
        }
    }

    fn set_near(&self, near: bool, cx: &mut App) {
        let mut bar = self.scroll.0.bar.borrow_mut();
        if bar.near != near {
            bar.near = near;
            if !near && bar.bubble.is_some() {
                bar.travelling = Some(Instant::now() + LINGER);
            }
            cx.notify(self.view);
        }
    }
}

type OnWheel = Rc<dyn Fn(Point<Pixels>, f32, &mut Window, &mut App) -> bool>;

/// The scrolling frame of a page. Everything given to it scrolls; it keeps
/// clear of the bars itself.
#[derive(IntoElement)]
pub struct PageFrame {
    id: ElementId,
    scroll: PageScroll,
    guide: Option<ListGuide>,
    on_wheel: Option<OnWheel>,
    children: Vec<AnyElement>,
    above: Vec<AnyElement>,
}

impl PageFrame {
    /// `id` tells the pages apart; one page has one frame.
    pub fn new(id: impl Into<ElementId>, scroll: &PageScroll) -> Self {
        scroll.0.tint.set(None);
        scroll.0.field.set(None);
        Self {
            id: id.into(),
            scroll: scroll.clone(),
            guide: None,
            on_wheel: None,
            children: Vec::new(),
            above: Vec::new(),
        }
    }

    /// Fades this colour of a cover out from the top of the page. Only for a
    /// page that is about one thing with a cover. The shell's
    /// [`PageTint`](crate::PageTint) draws it.
    pub fn tint(self, color: Option<Rgb>) -> Self {
        self.scroll.0.tint.set(color);
        self
    }

    /// Puts all of the page, and what is behind the glass around it, into the
    /// light of [these colours](crate::Palette::field).
    pub fn field(self, field: Option<([Rgb; 4], f32)>) -> Self {
        self.scroll.0.field.set(field);
        self
    }

    /// Asked about a mouse wheel first, with where the pointer is and how many
    /// pixels it turned by, downwards positive. With `true` something else
    /// moved and the page stays.
    pub fn on_wheel(
        mut self,
        handler: impl Fn(Point<Pixels>, f32, &mut Window, &mut App) -> bool + 'static,
    ) -> Self {
        self.on_wheel = Some(Rc::new(handler));
        self
    }

    /// Helps with getting about in the page's list. Without it the page has
    /// none, or does not show it now.
    pub fn guide(mut self, guide: ListGuide) -> Self {
        self.guide = Some(guide);
        self
    }

    /// Floats over the page and does not scroll with it.
    pub fn above(mut self, element: impl IntoElement) -> Self {
        self.above.push(element.into_any_element());
        self
    }
}

impl ParentElement for PageFrame {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for PageFrame {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = self.scroll;
        scroll.advance(window, cx);
        if scroll.0.seen.replace(scroll.offset()) != scroll.offset() {
            floating::scrolled(window, cx);
        }
        if self.guide.is_none() {
            scroll.0.rows.set(None);
            scroll.0.stuck.set(false);
        }
        let guide = self.guide.unwrap_or_default();
        let grip = Grip {
            scroll: scroll.clone(),
            places: guide.places,
            view: window.current_view(),
        };
        let room = PageRoom::get(cx);

        let on_wheel = self.on_wheel;
        let wheel = {
            let grip = grip.clone();
            canvas(
                |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                move |_, hitbox, window, _| {
                    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                        // Only a mouse wheel; a touchpad is smooth by itself.
                        let ScrollDelta::Lines(lines) = event.delta else {
                            grip.scroll.0.glide.set(None);
                            return;
                        };
                        if phase == DispatchPhase::Capture
                            && !event.modifiers.shift
                            && lines.y != 0.
                            && hitbox.should_handle_scroll(window)
                        {
                            cx.stop_propagation();
                            let by = -lines.y * LINE;
                            let is_taken =
                                |on_wheel: &OnWheel| on_wheel(event.position, by, window, cx);
                            if on_wheel.as_ref().is_some_and(is_taken) {
                                return;
                            }
                            grip.scroll.wheel(by);
                            cx.notify(grip.view);
                        }
                    });
                },
            )
            .absolute()
            .inset_0()
            .size_full()
        };

        // How long the page is shows only when it has been laid out: the bar
        // drawn before that is one frame behind.
        let resized = {
            let (scroll, view) = (scroll.clone(), grip.view);
            let drawn = (scroll.page_height(), scroll.most());
            canvas(
                move |_, window, _| {
                    if (scroll.page_height(), scroll.most()) != drawn {
                        window.on_next_frame(move |_, cx| cx.notify(view));
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
        };
        let bar = scroll_bar(&grip, window, cx);
        let locate = locate_button(&grip, guide.playing, window, cx);
        div()
            .id(self.id)
            .relative()
            .size_full()
            .child(wheel)
            .child(
                div()
                    .id("page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    // A swipe to the side belongs to a shelf, or to nobody.
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll.0.handle)
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .min_h_full()
                            .pt(px(TOP_BAR))
                            .pb(px(BAR_ROOM + 16.))
                            .pl(px(PAGE_LEFT))
                            .pr(room.right)
                            .children(self.children),
                    ),
            )
            .children(bar)
            .child(locate)
            .children(self.above)
            .child(resized)
    }
}

/// The scroll bar, the bubble beside it and the marks along it.
fn scroll_bar(grip: &Grip, window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let scroll = &grip.scroll;
    let (page, most) = (scroll.page_height(), scroll.most());
    if most < 2. {
        return None;
    }
    let now = Instant::now();
    let offset = scroll.offset().as_f32();
    let track = grip.track();
    let room = PageRoom::get(cx);
    let span = grip.span();
    let (near, drag, settle, travelling) = {
        let mut bar = scroll.0.bar.borrow_mut();
        if let Some((last, at)) = bar.last {
            let passed = (now - at).as_secs_f32() * 1000.;
            if (offset - last).abs() / passed.max(8.) > FAST {
                bar.travelling = Some(now + LINGER);
            }
        }
        bar.last = Some((offset, now));
        let travelling = bar.travelling.filter(|until| *until > now);
        bar.travelling = travelling;
        match travelling {
            None => bar.wake = None,
            Some(until) if bar.wake.as_ref().is_none_or(|(at, _)| *at != until) => {
                let view = grip.view;
                let task = window.spawn(cx, async move |cx| {
                    cx.background_executor().timer(until - now).await;
                    let _ = cx.update(|_, cx| cx.notify(view));
                });
                bar.wake = Some((until, task));
            }
            Some(_) => {}
        }
        (bar.near, bar.drag, bar.settle, travelling.is_some())
    };

    let real = (offset / most).clamp(0., 1.);
    let at = match (drag, settle) {
        (Some(drag), _) => drag.at,
        (None, Some((from, since))) => {
            let done = motion::since(since, LEAD_BACK, motion::EMPHASIZED_OUT, window, cx);
            if done >= 1. {
                scroll.0.bar.borrow_mut().settle = None;
            }
            from + (real - from) * done
        }
        (None, None) => real,
    };

    let dragging = drag.is_some();
    let lively = near || dragging;
    let color = transition(
        "scroll-thumb",
        if lively { 0.24 } else { 0.14 },
        motion::fade(),
        window,
        cx,
    );
    let shown = transition(
        "scroll-bubble",
        if span.is_some() && room.covered <= px(0.) && (lively || travelling) {
            1.
        } else {
            0.
        },
        motion::fade(),
        window,
        cx,
    );
    if shown <= 0. {
        scroll.0.bar.borrow_mut().bubble = None;
    }
    let bubble = span.filter(|_| shown > 0.).map(|span| {
        let row = drag
            .and_then(|drag| drag.row)
            .unwrap_or_else(|| span.row_at(at));
        let place = place_at(&grip.places, row).map(|place| place.label.clone());
        let (begin, noted) = (grip.clone(), scroll.clone());
        let theme = cx.theme();
        div()
            .id("scroll-bubble")
            .absolute()
            .right(room.right + px(18. - 6. * (1. - shown)))
            .top(px(TOP_BAR + track.middle(at) - BUBBLE / 2.))
            .h(px(BUBBLE))
            .px(px(14.))
            .flex()
            .items_center()
            .gap(px(6.))
            .opacity(shown)
            .map(|bubble| {
                if dragging {
                    bubble.cursor_grabbing()
                } else {
                    bubble.cursor_grab()
                }
            })
            .block_mouse_except_scroll()
            .text_size(theme.text_small)
            .text_color(theme.text_secondary)
            .whitespace_nowrap()
            .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                begin.begin(event, false, cx);
            })
            .child(Glass::small(px(BUBBLE / 2.)).backing(0.35).pane(cx))
            .child(
                canvas(
                    move |bounds, _, _| noted.0.bar.borrow_mut().bubble = Some(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .child(
                div()
                    .text_size(theme.text_body)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(format::thousands(row + 1)),
            )
            .child(format!("/ {}", format::thousands(span.count)))
            .children(place.map(|label| {
                div()
                    .ml(px(6.))
                    .pl(px(10.))
                    .border_l_1()
                    .border_color(theme.border_strong)
                    .text_color(theme.text)
                    .child(label)
            }))
    });

    let marked = transition(
        "scroll-marks",
        if dragging { 1. } else { 0. },
        motion::fade(),
        window,
        cx,
    );
    let marks = span
        .filter(|_| marked > 0.)
        .map(|span| group_marks(&grip.places, span, track))
        .filter(|marks| !marks.is_empty())
        .map(|marks| {
            let theme = cx.theme();
            div()
                .absolute()
                .top(px(TOP_BAR + span.map_or(0., |span| span.head)))
                .bottom(px(BOTTOM))
                .right(room.right + px(10.))
                .w(px(54.))
                .opacity(marked)
                .bg(linear_gradient(
                    270.,
                    linear_color_stop(theme.window.opacity(0.86), 0.4),
                    linear_color_stop(theme.window.opacity(0.), 1.),
                ))
                .children(marks.into_iter().map(|(y, label)| {
                    let y = (y - span.map_or(0., |span| span.head)).max(10.);
                    div()
                        .absolute()
                        .right(px(6.))
                        .top(px(y - 9.))
                        .text_size(theme.text_caption)
                        .text_color(theme.text_tertiary)
                        .child(label)
                }))
        });

    // Follows the pointer everywhere, also while it is off the bar.
    let watch = {
        let grip = grip.clone();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                let moving = grip.clone();
                let right = bounds.right() - room.right;
                let band = px(TOP_BAR)..px(TOP_BAR + track.length);
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if event.pressed_button == Some(MouseButton::Left)
                        && moving.scroll.0.bar.borrow().drag.is_some()
                    {
                        moving.drag_to(event.position.y, cx);
                        return;
                    }
                    let y = event.position.y - bounds.top();
                    let from_edge = right - event.position.x;
                    // The bubble counts as part of the bar once it is out.
                    let bubble = moving.scroll.0.bar.borrow().bubble;
                    let on_bubble = bubble.is_some_and(|it| it.contains(&event.position));
                    let on_bar = from_edge < px(NEAR) && band.contains(&y);
                    let inside = from_edge >= px(0.);
                    moving.set_near(inside && (on_bar || on_bubble), cx);
                });
                window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        grip.end(cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .size_full()
    };

    let begin = grip.clone();
    let theme = cx.theme();
    Some(
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(page))
            .child(watch)
            .children(marks)
            .child(
                div()
                    .id("scroll-bar")
                    .absolute()
                    .top(px(TOP_BAR))
                    .bottom(px(BOTTOM))
                    .right(room.right)
                    .w(px(10.))
                    .block_mouse_except_scroll()
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        begin.begin(event, true, cx);
                    })
                    .child(
                        div()
                            .absolute()
                            .left(px(3.))
                            .top(px(track.top(at)))
                            .w(px(4.))
                            .h(px(track.thumb))
                            .rounded(px(2.))
                            .bg(theme.ink(color)),
                    ),
            )
            .children(bubble)
            .into_any_element(),
    )
}

/// How long the thumb takes back to the page after a drag.
const LEAD_BACK: Duration = Duration::from_millis(300);

/// The button back to the song that plays, while its row is out of sight.
fn locate_button(
    grip: &Grip,
    playing: Option<usize>,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let scroll = &grip.scroll;
    let page = scroll.page_height();
    // Above the page's view or below it; nothing while one sees it.
    let way = playing.zip(scroll.0.rows.get()).and_then(|(row, span)| {
        let middle = scroll.row_top(span, row) + 0.5 * span.row - scroll.offset().as_f32();
        if middle < TOP_BAR + span.head {
            Some(IconName::ChevronUp)
        } else if middle > page - BOTTOM {
            Some(IconName::ChevronDown)
        } else {
            None
        }
    });
    let shown = transition(
        "locate",
        if way.is_some() { 1. } else { 0. },
        if way.is_some() {
            motion::fade()
        } else {
            motion::exit()
        },
        window,
        cx,
    );
    // It keeps its direction while it goes.
    let last = window.use_keyed_state("locate-way", cx, |_, _| Cell::new(IconName::ChevronDown));
    if let Some(way) = way {
        last.read(cx).set(way);
    }
    let way = last.read(cx).get();
    // Over the bar for several rows and over a message, never beside them.
    let room = PageRoom::get(cx);
    let clear = match (room.batch, has_toasts(cx)) {
        (true, true) => 100.,
        (false, false) => 0.,
        _ => 52.,
    };
    let clear = spring("locate-clear", clear, motion::quick(), window, cx);
    let layer = div()
        .absolute()
        .right(room.right.max(room.covered) + px(24.))
        .bottom(px(BAR_ROOM + 16. + clear - 8. * (1. - shown)));
    if shown <= 0. {
        return layer;
    }
    let (target, view) = (scroll.clone(), grip.view);
    let ink = cx.theme().text;
    let quiet = cx.theme().text_secondary;
    layer.opacity(shown).child(tipped(
        "locate-tip",
        "回到正在播放的这首",
        GlassButton::new("locate-playing", px(18.))
            .h(px(36.))
            .pl(px(11.))
            .pr(px(9.))
            .flex()
            .items_center()
            .gap(px(4.))
            .on_click(move |_, _, cx| {
                if let Some(row) = playing {
                    target.reveal_row(row);
                    cx.notify(view);
                }
            })
            .child(Icon::new(IconName::Locate).size(px(17.)).color(ink))
            .child(Icon::new(way).size(px(13.)).color(quiet)),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten thousand rows below a header of 300 pixels in a window 760 high.
    const SPAN: RowSpan = RowSpan {
        top: 392.,
        head: 32.,
        row: 56.,
        count: 10_000,
    };
    const PAGE: f32 = 760.;

    fn most() -> f32 {
        SPAN.top + SPAN.row * SPAN.count as f32 + BAR_ROOM + 16. - PAGE
    }

    fn months() -> Vec<Place> {
        [
            (0, "2026 年 12 月", "2026"),
            (40, "2026 年 11 月", "2026"),
            (5000, "2025 年 3 月", "2025"),
        ]
        .map(|(row, label, group)| Place {
            row,
            label: label.into(),
            group: group.into(),
        })
        .to_vec()
    }

    #[test]
    fn the_thumb_reaches_both_ends_and_finds_its_way_back() {
        let track = Track::new(PAGE, most());
        assert_eq!(track.thumb, LEAST_THUMB);
        assert_eq!(track.top(0.), 0.);
        assert_eq!(track.top(1.) + track.thumb, track.length);
        for at in [0., 0.25, 1.] {
            assert!((track.at(track.middle(at)) - at).abs() < 1e-4);
        }
        // Beyond its ends the pointer moves nothing.
        assert_eq!((track.at(-50.), track.at(9999.)), (0., 1.));
    }

    #[test]
    fn the_bar_names_the_first_row_at_its_top_and_the_last_at_its_end() {
        assert_eq!(SPAN.row_at(0.), 0);
        assert_eq!(SPAN.row_at(1.), 9_999);
        // What it names in between is on screen.
        for at in [0.1, 0.5, 0.9] {
            let first = (at * most() - SPAN.offset_of(0)) / SPAN.row;
            let named = SPAN.row_at(at) as f32;
            assert!(
                named >= first - 1. && named <= first + PAGE / SPAN.row,
                "{at}"
            );
        }
    }

    #[test]
    fn dragging_stops_where_a_month_begins() {
        let months = months();
        let (offset, row) = drag_target(0.7, most(), Some(SPAN), &months);
        assert_eq!((offset, row), (SPAN.offset_of(5000), Some(5000)));
        // Anywhere in the same month gives the same place.
        assert_eq!(drag_target(0.8, most(), Some(SPAN), &months).0, offset);
    }

    #[test]
    fn dragging_is_free_over_the_header_at_the_end_and_without_places() {
        let months = months();
        let header = 100. / most();
        assert_eq!(
            drag_target(header, most(), Some(SPAN), &months).0,
            header * most()
        );
        assert_eq!(
            drag_target(1., most(), Some(SPAN), &months),
            (most(), Some(9_999))
        );
        assert_eq!(drag_target(0.5, most(), Some(SPAN), &[]).0, 0.5 * most());
        assert_eq!(drag_target(0.5, 800., None, &months), (400., None));
    }

    #[test]
    fn years_are_marked_once_and_never_on_top_of_each_other() {
        let track = Track::new(PAGE, most());
        let marks = group_marks(&months(), SPAN, track);
        let labels: Vec<_> = marks.iter().map(|(_, label)| label.as_ref()).collect();
        assert_eq!(labels, ["2026", "2025"]);

        let crowded: Vec<Place> = (0..100)
            .map(|year| Place {
                row: year * 10,
                label: "".into(),
                group: format!("{}", 2100 - year).into(),
            })
            .collect();
        let marks = group_marks(&crowded, SPAN, track);
        assert!(marks.windows(2).all(|pair| pair[1].0 - pair[0].0 >= 24.));
    }

    #[test]
    fn a_place_covers_the_rows_up_to_the_next_one() {
        let months = months();
        let label = |row| place_at(&months, row).map(|place| place.row);
        assert_eq!(
            (label(0), label(39), label(40), label(9_999)),
            (Some(0), Some(0), Some(40), Some(5000))
        );
        assert_eq!(place_at(&[], 5), None);
    }
}
