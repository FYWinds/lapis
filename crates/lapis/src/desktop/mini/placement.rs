//! Where the card is: its form, the corner of the window it hangs in, and how
//! both get to another place, by themselves or in a hand.

use std::time::{Duration, Instant};

use gpui::{App, Bounds, Context, Pixels, Point, Task, point, px};
use lapis_store::settings::Point as Place;
use lapis_ui::{ActiveTheme, motion};
use windows::Win32::Foundation::{POINT, RECT};

use super::{
    super::{
        Desktop,
        geometry::{Edges, around, contains, kept_within, overlap, physical, size_of_rect, union},
        set_mini_place,
        window::{Drag, Guide, Handle, later, work_area},
    },
    frame::{self, Frame, Layout, MARGIN, ROOM, Shape, Size, Slot},
};
use crate::services::services;

/// How long the card takes to another size.
const GROW: Duration = Duration::from_millis(420);
/// A few frames, for the card to be on screen in a second place.
const DRAWN: Duration = Duration::from_millis(50);

/// The card on its way to another size.
#[derive(Clone, Copy)]
pub struct Morph {
    pub from: Frame,
    /// What was on it.
    pub before: Layout,
    pub offset: Size,
    pub since: Instant,
}

/// What a hand does with the card.
enum Grip {
    /// `is_second` of a double click.
    Moving { drag: Drag, is_second: bool },
    Stretching {
        drag: Drag,
        edges: Edges,
        /// The card hangs in the corner that stays.
        is_ready: bool,
    },
}

/// What a hand has done when it lets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LetGo {
    /// It held nothing.
    Nothing,
    Clicked,
    ClickedTwice,
    /// The card is somewhere else, or has another size.
    Changed,
}

pub struct Placement {
    pub handle: Handle,
    pub layout: Layout,
    /// What it changes to as soon as the window has moved.
    next: Option<Layout>,
    /// Where it is, or is going.
    pub frame: Frame,
    slot: Slot,
    pub morph: Option<Morph>,
    /// Where the card is drawn as well, before the window moves there.
    pub second: Option<Slot>,
    moving: Task<()>,
    /// What the window is limited to.
    parts: Vec<RECT>,
    grip: Option<Grip>,
    guide: Option<Guide>,
    /// From then on it does not change its place without being seen.
    is_shown: bool,
}

impl Placement {
    pub fn new(handle: Handle, layout: Layout, size: Size) -> Self {
        Self {
            handle,
            layout,
            next: None,
            frame: Frame::new(layout, size),
            slot: Slot::default(),
            morph: None,
            second: None,
            moving: Task::ready(()),
            parts: Vec::new(),
            grip: None,
            guide: None,
            is_shown: false,
        }
    }

    pub fn is_held(&self) -> bool {
        self.grip.is_some()
    }

    pub fn is_stretched(&self) -> bool {
        matches!(self.grip, Some(Grip::Stretching { .. }))
    }

    /// The size the user gave a shape, as far as there is room.
    fn wanted(shape: Shape, work: RECT, scale: f32, cx: &App) -> Size {
        let remembered = &services(cx).settings.read(cx).remembered;
        frame::fitted(shape.size(remembered), work, scale)
    }

    // ------------------------------------------------------------ where it is

    /// How far the card has come on its way.
    fn come(&self, cx: &App) -> f32 {
        let Some(morph) = self.morph.as_ref().filter(|_| !cx.reduce_motion()) else {
            return 1.;
        };
        let part = morph.since.elapsed().as_secs_f32() / motion::paced(GROW).as_secs_f32();
        motion::EMPHASIZED_OUT.sample(part.min(1.))
    }

    /// Whether it still moves. What it was before is forgotten when it has
    /// come, and nothing of that is seen after `faded` either.
    pub fn moves(&mut self, faded: Duration, cx: &App) -> bool {
        if self.come(cx) < 1. {
            return true;
        }
        self.morph
            .take_if(|morph| morph.since.elapsed() >= motion::paced(faded));
        false
    }

    /// The card at this moment.
    pub fn current(&self, cx: &App) -> (Frame, Slot) {
        let part = self.come(cx);
        match &self.morph {
            Some(morph) if part < 1. => {
                let (x, y) = morph.offset;
                let slot = Slot {
                    offset: (x * (1. - part), y * (1. - part)),
                    ..self.slot
                };
                (morph.from.mix(self.frame, part), slot)
            }
            _ => (self.frame, self.slot),
        }
    }

    /// The same on the desktop.
    pub fn on_desktop(&self, scale: f32, cx: &App) -> RECT {
        let (frame, slot) = self.current(cx);
        let part = slot.part(frame.size, scale);
        let RECT { left, top, .. } = self.handle.rect();
        RECT {
            left: left + part.left,
            top: top + part.top,
            right: left + part.right,
            bottom: top + part.bottom,
        }
    }

    /// Whether a place on the desktop is in the part of the window that is
    /// there. In it is more than the card: its shadow, and what is open.
    pub fn takes(&self, at: POINT) -> bool {
        let all = self.handle.rect();
        let inside = POINT {
            x: at.x - all.left,
            y: at.y - all.top,
        };
        self.parts.iter().any(|part| contains(*part, inside))
    }

    /// What the card and its shadow take of the window, on all of its way.
    fn around_card(&self, scale: f32) -> RECT {
        let there = self.slot.part(self.frame.size, scale);
        let all = match &self.morph {
            Some(morph) => {
                let slot = Slot {
                    offset: morph.offset,
                    ..self.slot
                };
                union(there, slot.part(morph.from.size, scale))
            }
            None => there,
        };
        around(all, physical(MARGIN, scale))
    }

    /// Limits the window to what is seen of it: the card and what is open. Call
    /// while it is painted.
    pub fn limit(&mut self, open: impl IntoIterator<Item = Bounds<Pixels>>, scale: f32, cx: &App) {
        // It is drawn in two places, of which only the old one is to be seen.
        if self.second.is_some() || !self.is_shown {
            return;
        }
        let mut parts = vec![self.around_card(scale)];
        if let Some(Grip::Stretching { is_ready: true, .. }) = &self.grip {
            // All that it can become, instead of a new part for every step.
            let all = frame::physical_size(ROOM, scale);
            parts = vec![RECT {
                right: all.x,
                bottom: all.y,
                ..RECT::default()
            }];
        }
        parts.extend(open.into_iter().map(|it| {
            let whole = |at: Pixels| physical(at.as_f32(), scale);
            let part = RECT {
                left: whole(it.left()),
                top: whole(it.top()),
                right: whole(it.right()),
                bottom: whole(it.bottom()),
            };
            around(part, physical(MARGIN, scale))
        }));
        if parts != self.parts {
            self.parts.clone_from(&parts);
            let handle = self.handle;
            later(cx, move || limit(handle, &parts));
        }
    }

    /// What of the window is on the screen, for menus to stay in.
    pub fn on_screen(&self, scale: f32) -> Bounds<Pixels> {
        let all = self.handle.rect();
        let part = self.slot.part(self.frame.size, scale);
        let work = work_area(POINT {
            x: all.left + (part.left + part.right) / 2,
            y: all.top + (part.top + part.bottom) / 2,
        });
        let logical = |at: i32| px(at as f32 / scale);
        let (left, top) = (all.left.max(work.left), all.top.max(work.top));
        let (right, bottom) = (all.right.min(work.right), all.bottom.min(work.bottom));
        Bounds::from_corners(
            point(logical(left - all.left), logical(top - all.top)),
            point(logical(right - all.left), logical(bottom - all.top)),
        )
    }

    /// Finds the place for a window that is not shown yet, where the card was
    /// when it was closed: where the window goes, and what is seen of it.
    pub fn first(&mut self, scale: f32, cx: &mut App) -> (RECT, Vec<RECT>) {
        let remembered = &services(cx).settings.read(cx).remembered;
        let place = remembered.mini_player.as_ref().map(|place| POINT {
            x: place.x as i32,
            y: place.y as i32,
        });
        let main = cx.global::<Desktop>().handle.rect();
        let work = work_area(place.unwrap_or(POINT {
            x: (main.left + main.right) / 2,
            y: (main.top + main.bottom) / 2,
        }));
        self.frame = Frame::new(
            self.layout,
            Self::wanted(self.layout.shape, work, scale, cx),
        );
        let size = frame::physical_size(self.frame.size, scale);
        let card = match place {
            Some(POINT { x, y }) => RECT {
                left: x,
                top: y,
                right: x + size.x,
                bottom: y + size.y,
            },
            None => frame::first_place(self.frame.size, work, scale),
        };
        let card = kept_within(card, work);
        set_mini_place(Some(card), cx);
        self.slot = Slot::nearest(card, work);
        self.parts = vec![self.around_card(scale)];
        (self.slot.window(card, scale), self.parts.clone())
    }

    /// It has its place, and is seen there from now on.
    pub fn show(&mut self) {
        self.is_shown = true;
    }

    // -------------------------------------------------------- another size

    /// Gives the card the form it is to have now. Says whether that is another.
    pub fn lay_out(&mut self, layout: Layout, scale: f32, cx: &mut Context<Self>) -> bool {
        // What a hand holds keeps its form until it is let go.
        if layout == self.next.unwrap_or(self.layout) || self.grip.is_some() {
            return false;
        }
        let before = self.layout;
        // [`first`](Self::first) does the rest.
        if !self.is_shown {
            self.layout = layout;
            return true;
        }
        let card = self.on_desktop(scale, cx);
        let work = work_around(card);
        let size = Self::wanted(layout.shape, work, scale, cx);
        let to = frame::resized(card, size, work, scale);
        let slot = Slot::nearest(card, work);
        let (from, seen) = self.current(cx);
        let frame = Frame::new(layout, size);
        let stands = self.second.is_none()
            && slot.is_in_corner_of(self.slot)
            && self.hangs(slot.window(to, scale));
        let arrive = move |this: &mut Self, offset: Size, cx: &mut Context<Self>| {
            this.morph = Some(Morph {
                from,
                before,
                offset,
                since: Instant::now(),
            });
            this.next = None;
            this.layout = layout;
            this.frame = frame;
            this.placed(to, cx);
        };
        if stands {
            arrive(self, slot.away(card, to, scale), cx);
        } else {
            // It waits where it is until the window has moved.
            self.morph = None;
            self.frame = from;
            self.slot = seen;
            self.next = Some(layout);
            self.move_window(slot, Some(to), scale, cx, arrive);
        }
        cx.notify();
        true
    }

    /// Everything in the window has another scale now. The card stays in the
    /// corner of the screen that it is nearest to. Says where the window goes
    /// for that, and what is seen of it.
    pub fn rescale(
        &mut self,
        before: f32,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Option<(RECT, Vec<RECT>)> {
        // [`first`](Self::first) does it.
        if !self.is_shown {
            return None;
        }
        let card = self.on_desktop(before, cx);
        let work = work_around(card);
        self.moving = Task::ready(());
        self.grip = None;
        self.morph = None;
        self.second = None;
        self.layout = self.next.take().unwrap_or(self.layout);
        let size = Self::wanted(self.layout.shape, work, scale, cx);
        self.frame = Frame::new(self.layout, size);
        let to = frame::resized(card, size, work, scale);
        self.slot = Slot::nearest(to, work);
        self.parts = vec![self.around_card(scale)];
        self.placed(to, cx);
        cx.notify();
        Some((self.slot.window(to, scale), self.parts.clone()))
    }

    /// Whether the window is there.
    fn hangs(&self, at: RECT) -> bool {
        let now = self.handle.rect();
        (now.left, now.top) == (at.left, at.top)
    }

    /// Has the card hang in another corner of the window, for a card that is
    /// going to `to`, or stays. It does not move on screen. The window and its
    /// picture do not change at the same time by themselves, so the card is
    /// drawn in both places before the window goes from one to the other. A
    /// large one would lie over itself: there the two have to come together.
    /// `then` is told how far the card is from `to`.
    fn move_window(
        &mut self,
        slot: Slot,
        to: Option<RECT>,
        scale: f32,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Size, &mut Context<Self>) + 'static,
    ) {
        let card = self.on_desktop(scale, cx);
        let to = to.unwrap_or(card);
        let offset = slot.away(card, to, scale);
        let there = Slot { offset, ..slot };
        let size = self.frame.size;
        let (now, after) = (self.slot.part(size, scale), there.part(size, scale));
        let lies_over = overlap(now, after);
        self.second = (!lies_over).then_some(there);
        cx.notify();
        let (handle, at) = (self.handle, slot.window(to, scale));
        let margin = physical(MARGIN, scale);
        self.moving = cx.spawn(async move |this, cx| {
            let arrive = |this: &mut Self, cx: &mut Context<Self>| {
                this.slot = slot;
                this.second = None;
                then(this, offset, cx);
                cx.notify();
            };
            if lies_over {
                limit(handle, &[around(union(now, after), margin)]);
                if this.update(cx, arrive).is_ok() {
                    put_drawn(handle, at);
                }
                return;
            }
            cx.background_executor().timer(DRAWN).await;
            put(handle, at);
            let parts = vec![around(after, margin)];
            limit(handle, &parts);
            let _ = this.update(cx, |this, cx| {
                this.parts = parts;
                arrive(this, cx);
            });
        });
    }

    /// Remembers where the card is.
    fn placed(&self, card: RECT, cx: &mut App) {
        let place = Place {
            x: card.left as f32,
            y: card.top as f32,
        };
        crate::settings::change(cx, |settings| settings.remembered.mini_player = Some(place));
        set_mini_place(Some(card), cx);
    }

    /// Has it hang in the corner it is to grow from next, after it was moved.
    fn settle(&mut self, scale: f32, cx: &mut Context<Self>) {
        let card = self.on_desktop(scale, cx);
        self.placed(card, cx);
        let slot = Slot::nearest(card, work_around(card));
        if !slot.is_in_corner_of(self.slot) || self.second.is_some() {
            self.move_window(slot, None, scale, cx, |_, _, _| {});
        }
    }

    /// Brings a card back that is not on any screen now.
    pub fn come_back(&mut self, scale: f32, cx: &mut Context<Self>) {
        let card = self.on_desktop(scale, cx);
        let kept = kept_within(card, work_around(card));
        if kept != card {
            let (handle, at) = (self.handle, self.slot.window(kept, scale));
            later(cx, move || put(handle, at));
            self.placed(kept, cx);
        }
    }

    // ------------------------------------------------------------ by hand

    /// A hand takes the card at a place of the window, to move it.
    pub fn grab(&mut self, at: Point<Pixels>, is_second: bool, scale: f32, cx: &mut Context<Self>) {
        if self.next.is_some() {
            return;
        }
        let at = self.handle.on_desktop(at, scale);
        // It is where it was going.
        self.morph = None;
        self.grip = Some(Grip::Moving {
            drag: Drag::begin(self.on_desktop(scale, cx), at),
            is_second,
        });
        cx.notify();
    }

    /// The same by its edges, for another size.
    pub fn stretch(&mut self, edges: Edges, at: Point<Pixels>, scale: f32, cx: &mut Context<Self>) {
        if self.next.is_some() {
            return;
        }
        let at = self.handle.on_desktop(at, scale);
        self.morph = None;
        let slot = Slot::opposite(edges);
        let is_ready = slot.is_in_corner_of(self.slot) && self.second.is_none();
        self.grip = Some(Grip::Stretching {
            drag: Drag::begin(self.on_desktop(scale, cx), at),
            edges,
            is_ready,
        });
        if !is_ready {
            self.move_window(slot, None, scale, cx, |this, _, _| {
                if let Some(Grip::Stretching { is_ready, .. }) = &mut this.grip {
                    *is_ready = true;
                }
            });
        }
        cx.notify();
    }

    /// The hand that holds it is elsewhere.
    pub fn follow(&mut self, at: Point<Pixels>, scale: f32, cx: &mut Context<Self>) {
        let at = self.handle.on_desktop(at, scale);
        let card = self.on_desktop(scale, cx);
        match &mut self.grip {
            Some(Grip::Moving { drag, .. }) => {
                let Some(dragged) = drag.follow(card, at, scale) else {
                    return;
                };
                let place = self.slot.window(dragged.rect, scale);
                let handle = self.handle;
                later(cx, move || put(handle, place));
                if self.guide.is_none() && dragged.is_centered {
                    self.guide = Guide::new(cx.theme().accent)
                        .inspect_err(|error| log::warn!("there is no line to show: {error}"))
                        .ok();
                }
                if let Some(guide) = &self.guide {
                    guide.follow(dragged, scale);
                }
            }
            Some(Grip::Stretching {
                drag,
                edges,
                is_ready: true,
            }) => {
                let Some((start, way)) = drag.way(at, scale) else {
                    return;
                };
                let work = work_around(card);
                let size = frame::stretched(self.layout.shape, *edges, start, way, work, scale);
                if size != self.frame.size {
                    self.frame = Frame::new(self.layout, size);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// The hand lets go.
    pub fn put_down(&mut self, scale: f32, cx: &mut Context<Self>) -> LetGo {
        if let Some(guide) = &self.guide {
            guide.hide();
        }
        let done = match self.grip.take() {
            None => return LetGo::Nothing,
            Some(Grip::Moving { drag, .. }) if drag.moves() => {
                self.settle(scale, cx);
                LetGo::Changed
            }
            Some(Grip::Moving { is_second, .. }) if is_second => LetGo::ClickedTwice,
            Some(Grip::Moving { .. }) => LetGo::Clicked,
            Some(Grip::Stretching { drag, .. }) => {
                if drag.moves() {
                    let (shape, size) = (self.layout.shape, self.frame.size);
                    crate::settings::change(cx, |settings| {
                        shape.remember(size, &mut settings.remembered)
                    });
                }
                self.settle(scale, cx);
                LetGo::Changed
            }
        };
        cx.notify();
        done
    }
}

fn work_around(card: RECT) -> RECT {
    work_area(POINT {
        x: (card.left + card.right) / 2,
        y: (card.top + card.bottom) / 2,
    })
}

pub fn put(handle: Handle, at: RECT) {
    let place = POINT {
        x: at.left,
        y: at.top,
    };
    if let Err(error) = handle.place(place, size_of_rect(at)) {
        log::warn!("the mini player is in the wrong place: {error}");
    }
}

pub fn put_drawn(handle: Handle, at: RECT) {
    let place = POINT {
        x: at.left,
        y: at.top,
    };
    if let Err(error) = handle.place_drawn(place, size_of_rect(at)) {
        log::warn!("the mini player is in the wrong place: {error}");
    }
}

pub fn limit(handle: Handle, parts: &[RECT]) {
    if let Err(error) = handle.set_parts(parts) {
        log::warn!("the mini player takes the wrong part of the screen: {error}");
    }
}
