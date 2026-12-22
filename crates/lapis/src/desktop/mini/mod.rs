//! The mini player: a small card that stays above other windows, as a strip, as
//! the cover, or as the cover with the lyrics or the queue.

mod card;
mod frame;
mod ground;
mod menu;

use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, Bounds, Context, Entity, FocusHandle, Global, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, SharedString, Subscription, Task, WeakEntity, Window,
    WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, point, prelude::*, px,
    size,
};
use gpui_base::Root;
use lapis_model::Track;
use lapis_store::settings::{MiniView, Point as Place};
use lapis_ui::{
    ActiveTheme, FloatRegion, FloatRoom, IconName, TipAnchor, Toast, close_menu, hide_tip,
    is_anything_open, motion, toast,
};
use windows::Win32::Foundation::{POINT, RECT};

use self::{
    frame::{Frame, Layout, MARGIN, ROOM, Shape, Size, Slot},
    ground::Ground,
};
use super::{
    Desktop,
    window::{
        Drag, Edges, Guide, Handle, contains, cursor, kept_within, later, size_of_rect, work_area,
    },
};
use crate::{
    controls::Controls,
    lyrics::{Island, LyricsView, Metrics},
    queue_pane::QueuePane,
    services::services,
};

/// How long the card takes to another size, to come, and to go.
const GROW: Duration = Duration::from_millis(420);
const COME: Duration = Duration::from_millis(300);
const GO: Duration = Duration::from_millis(160);
/// The pointer is gone for so long before the buttons go.
const LINGER: Duration = Duration::from_millis(220);
/// How long the card says what was done.
const SAID: Duration = Duration::from_secs(2);
/// A few frames, for the card to be on screen in a second place.
const DRAWN: Duration = Duration::from_millis(50);
/// How often it is looked where the pointer is, while that goes through.
const LOOK: Duration = Duration::from_millis(30);

struct Opened {
    window: AnyWindowHandle,
    mini: WeakEntity<Mini>,
}

/// `None` in it while the window is being made.
#[derive(Default)]
struct Current(Option<Opened>, Option<Task<()>>);

impl Global for Current {}

/// The window, if there is one.
pub fn window(cx: &App) -> Option<AnyWindowHandle> {
    let Current(opened, _) = cx.try_global()?;
    opened.as_ref().map(|opened| opened.window)
}

/// Draws again when the mini player comes or goes.
pub fn observe<T: 'static>(cx: &mut Context<T>) -> Subscription {
    cx.observe_global::<Current>(|_, cx| cx.notify())
}

/// Opens the mini player as it was last, or closes it. Not for its own window.
pub fn toggle(cx: &mut App) {
    let Some(Current(Some(Opened { window, mini }), _)) = cx.try_global() else {
        let view = services(cx).settings.read(cx).mini_player.view;
        return open(view, cx);
    };
    let (window, mini) = (*window, mini.clone());
    let _ = window.update(cx, |_, window, cx| {
        let _ = mini.update(cx, |mini, cx| mini.close(window, cx));
    });
}

fn takes_focus() -> bool {
    #[cfg(feature = "devtools")]
    return !lapis_devtools::is_in_background();
    #[cfg(not(feature = "devtools"))]
    true
}

/// Opens the mini player. One that is open changes to this view and comes to
/// the front.
pub fn open(view: MiniView, cx: &mut App) {
    let preferences = services(cx).engine.preferences();
    if preferences.get().mini_player.view != view {
        preferences.update(|settings| settings.mini_player.view = view);
    }
    if cx.try_global::<Desktop>().is_none() {
        return;
    }
    let Current(opened, opening) = cx.default_global::<Current>();
    if opening.is_some() {
        return;
    }
    if let Some(Opened { window, mini }) = opened {
        let (window, mini) = (*window, mini.clone());
        // Called from one of its own handlers, perhaps.
        return cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = mini.update(cx, |mini, cx| {
                    mini.stay(window, cx);
                    mini.show(view, window, cx);
                    mini.come_back(window, cx);
                    let handle = mini.handle;
                    later(cx, move || handle.show(takes_focus()));
                });
            });
        });
    }
    let bounds = Bounds::new(Point::default(), size(px(ROOM.0), px(ROOM.1)));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: takes_focus(),
        // It has no place yet.
        show: false,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        // It is looked at while something else is worked with.
        inactive_frame_interval: None,
        ..WindowOptions::default()
    };
    let window = cx.open_window(options, move |window, cx| {
        lapis_ui::prepare_window(window, cx);
        #[cfg(feature = "devtools")]
        lapis_devtools::name_window("mini", window, cx);
        let mini = cx.new(|cx| Mini::new(view, window, cx));
        cx.default_global::<Current>().0 = Some(Opened {
            window: window.window_handle(),
            mini: mini.downgrade(),
        });
        cx.new(|cx| Root::new(mini, window, cx))
    });
    let opening = cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            log::error!("the mini player does not open: {error}");
        } else {
            place_first(cx).await;
        }
        cx.update(|cx| {
            // This is the end of that task, which must not be dropped while it
            // runs.
            let opening = cx.default_global::<Current>().1.take();
            opening.into_iter().for_each(Task::detach);
            super::tell_player(cx);
        });
    });
    cx.default_global::<Current>().1 = Some(opening);
}

/// Works on the mini player from outside of its window.
fn with<R>(
    cx: &mut gpui::AsyncApp,
    work: impl FnOnce(&mut Mini, &mut Window, &mut Context<Mini>) -> R,
) -> Option<R> {
    cx.update(|cx| {
        let Current(opened, _) = cx.try_global()?;
        let Opened { window, mini } = opened.as_ref()?;
        let (window, mini) = (*window, mini.clone());
        let done = window.update(cx, |_, window, cx| {
            mini.update(cx, |mini, cx| work(mini, window, cx)).ok()
        });
        done.ok().flatten()
    })
}

/// Puts the new window where the card was when it was closed, and shows it.
async fn place_first(cx: &mut gpui::AsyncApp) {
    let Some(handle) = with(cx, |mini, _, _| mini.handle) else {
        return;
    };
    if let Err(error) = handle.make_layered().and_then(|()| handle.remove_frame()) {
        log::warn!("the mini player has a frame: {error}");
    }
    // Shown, but nothing of it to be seen: a window that is hidden and gets
    // another size paints without an end.
    limit(handle, &[]);
    handle.show(false);
    // On a screen of another scale it only gets that when it is there.
    for _ in 0..2 {
        let Some((at, parts)) = with(cx, |mini, window, cx| {
            let scale = window.scale_factor();
            let settings = services(cx).settings.read(cx);
            let place = settings.remembered.mini_player.as_ref();
            let place = place.map(|place| POINT {
                x: place.x as i32,
                y: place.y as i32,
            });
            let main = cx.global::<Desktop>().handle.rect();
            let work = work_area(place.unwrap_or(POINT {
                x: (main.left + main.right) / 2,
                y: (main.top + main.bottom) / 2,
            }));
            mini.frame = Frame::new(
                mini.layout,
                Mini::wanted(mini.layout.shape, work, scale, cx),
            );
            let size = frame::physical_size(mini.frame.size, scale);
            let card = match place {
                Some(POINT { x, y }) => RECT {
                    left: x,
                    top: y,
                    right: x + size.x,
                    bottom: y + size.y,
                },
                None => frame::first_place(mini.frame.size, work, scale),
            };
            let card = kept_within(card, work);
            super::set_mini_place(Some(card), cx);
            mini.slot = Slot::nearest(card, work);
            mini.parts = vec![mini.around_card(scale)];
            (mini.slot.window(card, scale), mini.parts.clone())
        }) else {
            return;
        };
        put(handle, at);
        limit(handle, &parts);
    }
    let is_on_top = with(cx, |mini, _, cx| {
        mini.came = Some(Instant::now());
        cx.notify();
        services(cx).settings.read(cx).mini_player.on_top
    });
    if is_on_top == Some(false) {
        set_on_top(handle, false);
    }
    handle.show(takes_focus());
}

fn put(handle: Handle, at: RECT) {
    let place = POINT {
        x: at.left,
        y: at.top,
    };
    if let Err(error) = handle.place(place, size_of_rect(at)) {
        log::warn!("the mini player is in the wrong place: {error}");
    }
}

fn put_drawn(handle: Handle, at: RECT) {
    let place = POINT {
        x: at.left,
        y: at.top,
    };
    if let Err(error) = handle.place_drawn(place, size_of_rect(at)) {
        log::warn!("the mini player is in the wrong place: {error}");
    }
}

fn limit(handle: Handle, parts: &[RECT]) {
    if let Err(error) = handle.set_parts(parts) {
        log::warn!("the mini player takes the wrong part of the screen: {error}");
    }
}

fn set_on_top(handle: Handle, on_top: bool) {
    if let Err(error) = handle.set_on_top(on_top) {
        log::warn!("the mini player is not where it should be among others: {error}");
    }
}

/// The card on its way to another size.
struct Morph {
    from: Frame,
    /// What was on it.
    before: Layout,
    offset: Size,
    since: Instant,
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

/// Something that was done, for the user to read.
struct Said {
    icon: IconName,
    text: SharedString,
    since: Instant,
    is_over: bool,
}

pub struct Mini {
    handle: Handle,
    view: MiniView,
    layout: Layout,
    /// What it changes to as soon as the window has moved.
    next: Option<Layout>,
    /// Where it is, or is going.
    frame: Frame,
    slot: Slot,
    morph: Option<Morph>,
    /// Where the card is drawn as well, before the window moves there.
    second: Option<Slot>,
    moving: Task<()>,
    /// What the window is limited to.
    parts: Vec<RECT>,
    grip: Option<Grip>,
    /// The press was on something that is no place to press twice.
    is_quiet: bool,
    guide: Option<Guide>,
    /// The pointer is on the card.
    is_over: bool,
    leaving: Task<()>,
    /// It goes through the shadow.
    passing: Option<Task<()>>,
    came: Option<Instant>,
    went: Option<Instant>,
    going: Task<()>,
    said: Option<Said>,
    saying: Task<()>,
    ticking: Task<()>,

    focus: FocusHandle,
    room: FloatRoom,
    /// All of the card, and the row of buttons on it.
    whole: FloatRegion,
    row: FloatRegion,
    heart: TipAnchor,
    ground: Entity<Ground>,
    controls: Entity<Controls>,
    verses: Entity<LyricsView>,
    island: Entity<Island>,
    queue: Entity<QueuePane>,
    /// The size the cover was asked for last.
    picture: f32,
    on_top: bool,
    _watching: Vec<Subscription>,
}

/// Whether the queue can be shown: the one of the radio is nobody's to see, and
/// a podcast has its own page.
fn has_queue(cx: &App) -> bool {
    let playback = services(cx).playback.read(cx);
    let is_plain = matches!(playback.track(), Some(Track::Song(_) | Track::File(_)));
    is_plain && !playback.snapshot().queue.is_roaming()
}

impl Mini {
    fn new(view: MiniView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = Handle::of(window).expect("windows of this system have a handle");
        let (playback, library, thumbs, settings, lyrics) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.thumbs.clone(),
                services.settings.clone(),
                services.lyrics.clone(),
            )
        };
        let ground = cx.new(|cx| {
            let mut ground = Ground::default();
            ground.follow(cx);
            ground
        });
        let controls = cx.new(|cx| Controls::new(window, cx));
        let queue = cx.new(|cx| QueuePane::new(cx).brief());
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let watching = vec![
            cx.observe_in(&playback, window, |this, _, window, cx| {
                this.ground.update(cx, Ground::follow);
                this.lay_out(window, cx);
                cx.notify();
            }),
            cx.observe_in(&lyrics, window, |this, _, window, cx| {
                this.lay_out(window, cx);
            }),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe(&controls, |_, _, cx| cx.notify()),
            cx.observe(&ground, |_, _, cx| cx.notify()),
            cx.observe_in(&settings, window, |this, settings, _, cx| {
                let on_top = settings.read(cx).mini_player.on_top;
                if std::mem::replace(&mut this.on_top, on_top) != on_top {
                    let handle = this.handle;
                    later(cx, move || set_on_top(handle, on_top));
                }
                cx.notify();
            }),
            cx.observe_window_activation(window, |_, window, cx| {
                super::tell_player(cx);
                // Not what is open in another window, which may be why.
                if !window.is_window_active() && is_anything_open(window, cx) {
                    close_menu(window, cx);
                }
            }),
        ];
        let layout = Self::layout_of(view, cx);
        let on_top = settings.read(cx).mini_player.on_top;
        let size = layout.shape.size(&settings.read(cx).remembered);
        Self {
            handle,
            view,
            layout,
            next: None,
            frame: Frame::new(layout, size),
            slot: Slot::default(),
            morph: None,
            second: None,
            moving: Task::ready(()),
            parts: Vec::new(),
            grip: None,
            is_quiet: false,
            guide: None,
            is_over: false,
            leaving: Task::ready(()),
            passing: None,
            came: None,
            went: None,
            going: Task::ready(()),
            said: None,
            saying: Task::ready(()),
            ticking: Task::ready(()),
            focus,
            room: FloatRoom::new(),
            whole: FloatRegion::new(),
            row: FloatRegion::new(),
            heart: TipAnchor::new(),
            ground,
            controls,
            verses: cx.new(|cx| LyricsView::new(Metrics::PANEL, cx)),
            island: cx.new(|cx| Island::new(true, cx)),
            queue,
            picture: 0.,
            on_top,
            _watching: watching,
        }
    }

    /// The queue gives way where there is none to show.
    fn seen(view: MiniView, cx: &App) -> MiniView {
        match view {
            MiniView::Queue if !has_queue(cx) => MiniView::Lyrics,
            view => view,
        }
    }

    fn layout_of(view: MiniView, cx: &App) -> Layout {
        let view = Self::seen(view, cx);
        let is_song = {
            let track = services(cx).playback.read(cx).track();
            matches!(track, Some(Track::Song(_) | Track::File(_)))
        };
        let has_words = is_song && services(cx).lyrics.read(cx).lack().is_none();
        Layout {
            shape: Shape::of(view),
            is_large: view == MiniView::Lyrics && !has_words,
        }
    }

    /// The size the user gave a shape, as far as there is room.
    fn wanted(shape: Shape, work: RECT, scale: f32, cx: &App) -> Size {
        let remembered = &services(cx).settings.read(cx).remembered;
        frame::fitted(shape.size(remembered), work, scale)
    }

    /// Goes on to another view.
    fn show(&mut self, view: MiniView, window: &mut Window, cx: &mut Context<Self>) {
        if Self::seen(view, cx) == MiniView::Lyrics && Self::seen(self.view, cx) != MiniView::Lyrics
        {
            self.verses.update(cx, |verses, _| verses.settle());
        }
        self.view = view;
        self.lay_out(window, cx);
        cx.notify();
    }

    /// The same, for good.
    fn choose(&mut self, view: MiniView, window: &mut Window, cx: &mut Context<Self>) {
        let preferences = services(cx).engine.preferences();
        preferences.update(|settings| settings.mini_player.view = view);
        self.show(view, window, cx);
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

    /// The card at this moment.
    fn current(&self, cx: &App) -> (Frame, Slot) {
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
    fn on_desktop(&self, window: &Window, cx: &App) -> RECT {
        let (frame, slot) = self.current(cx);
        let part = slot.part(frame.size, window.scale_factor());
        let RECT { left, top, .. } = self.handle.rect();
        RECT {
            left: left + part.left,
            top: top + part.top,
            right: left + part.right,
            bottom: top + part.bottom,
        }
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
                frame::union(there, slot.part(morph.from.size, scale))
            }
            None => there,
        };
        frame::around(all, (MARGIN * scale).round() as i32)
    }

    /// Limits the window to what is seen of it. Call while it is painted.
    fn limit(&mut self, window: &Window, cx: &App) {
        // It is drawn in two places, of which only the old one is to be seen.
        if self.second.is_some() || self.came.is_none() {
            return;
        }
        let scale = window.scale_factor();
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
        parts.extend(self.room.taken().into_iter().map(|it| {
            let physical = |at: Pixels| (at.as_f32() * scale).round() as i32;
            let part = RECT {
                left: physical(it.left()),
                top: physical(it.top()),
                right: physical(it.right()),
                bottom: physical(it.bottom()),
            };
            frame::around(part, (MARGIN * scale).round() as i32)
        }));
        if parts != self.parts {
            self.parts.clone_from(&parts);
            let handle = self.handle;
            later(cx, move || limit(handle, &parts));
        }
    }

    /// What of the window is on the screen, for menus to stay in.
    fn on_screen(&self, window: &Window) -> Bounds<Pixels> {
        let scale = window.scale_factor();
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

    // -------------------------------------------------------- another size

    /// Gives the card the form it is to have now.
    fn lay_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout_of(self.view, cx);
        // What a hand holds keeps its form until it is let go.
        if layout == self.next.unwrap_or(self.layout) || self.grip.is_some() {
            return;
        }
        let before = self.layout;
        hide_tip(window, cx);
        // Not shown yet: `place_first` does the rest.
        if self.came.is_none() {
            self.layout = layout;
            return;
        }
        let scale = window.scale_factor();
        let card = self.on_desktop(window, cx);
        let work = self.work(card);
        let size = Self::wanted(layout.shape, work, scale, cx);
        let to = frame::resized(card, size, work, scale);
        let slot = Slot::nearest(card, work);
        let (from, seen) = self.current(cx);
        let frame = Frame::new(layout, size);
        let stands = self.second.is_none()
            && slot.is_in_corner_of(self.slot)
            && self.hangs(slot.window(to, scale));
        if stands {
            self.morph = Some(Morph {
                from,
                before,
                offset: slot.away(card, to, scale),
                since: Instant::now(),
            });
            self.layout = layout;
            self.frame = frame;
            self.placed(to, cx);
        } else {
            // It waits where it is until the window has moved.
            self.morph = None;
            self.frame = from;
            self.slot = seen;
            self.next = Some(layout);
            self.move_window(slot, Some(to), window, cx, move |this, offset, cx| {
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
            });
        }
        cx.notify();
    }

    fn work(&self, card: RECT) -> RECT {
        work_area(POINT {
            x: (card.left + card.right) / 2,
            y: (card.top + card.bottom) / 2,
        })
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
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Size, &mut Context<Self>) + 'static,
    ) {
        let scale = window.scale_factor();
        let card = self.on_desktop(window, cx);
        let to = to.unwrap_or(card);
        let offset = slot.away(card, to, scale);
        let there = Slot { offset, ..slot };
        let size = self.frame.size;
        let (now, after) = (self.slot.part(size, scale), there.part(size, scale));
        let lies_over = frame::overlap(now, after);
        self.second = (!lies_over).then_some(there);
        cx.notify();
        let (handle, at) = (self.handle, slot.window(to, scale));
        let margin = (MARGIN * scale).round() as i32;
        self.moving = cx.spawn_in(window, async move |this, cx| {
            let arrive = |this: &mut Self, cx: &mut Context<Self>| {
                this.slot = slot;
                this.second = None;
                then(this, offset, cx);
                cx.notify();
            };
            if lies_over {
                limit(handle, &[frame::around(frame::union(now, after), margin)]);
                if this.update(cx, arrive).is_ok() {
                    put_drawn(handle, at);
                }
                return;
            }
            cx.background_executor().timer(DRAWN).await;
            put(handle, at);
            let parts = vec![frame::around(after, margin)];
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
        let preferences = services(cx).engine.preferences();
        preferences.update(|settings| settings.remembered.mini_player = Some(place));
        super::set_mini_place(Some(card), cx);
    }

    /// Has it hang in the corner it is to grow from next, after it was moved.
    fn settle(&mut self, window: &Window, cx: &mut Context<Self>) {
        let card = self.on_desktop(window, cx);
        self.placed(card, cx);
        let slot = Slot::nearest(card, self.work(card));
        if !slot.is_in_corner_of(self.slot) || self.second.is_some() {
            self.move_window(slot, None, window, cx, |_, _, _| {});
        }
    }

    /// Brings a card back that is not on any screen now.
    fn come_back(&mut self, window: &Window, cx: &mut Context<Self>) {
        let card = self.on_desktop(window, cx);
        let kept = kept_within(card, self.work(card));
        if kept != card {
            let (handle, at) = (self.handle, self.slot.window(kept, window.scale_factor()));
            later(cx, move || put(handle, at));
            self.placed(kept, cx);
        }
    }

    // ------------------------------------------------------------ by hand

    fn grab(&mut self, at: Point<Pixels>, count: usize, window: &Window, cx: &mut Context<Self>) {
        let is_quiet = std::mem::take(&mut self.is_quiet);
        if self.next.is_some() {
            return;
        }
        let at = self.handle.on_desktop(at, window.scale_factor());
        self.halt(cx);
        self.grip = Some(Grip::Moving {
            drag: Drag::begin(self.on_desktop(window, cx), at),
            is_second: count == 2 && !is_quiet,
        });
        cx.notify();
    }

    fn stretch(
        &mut self,
        edges: Edges,
        at: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.next.is_some() {
            return;
        }
        let at = self.handle.on_desktop(at, window.scale_factor());
        self.halt(cx);
        let slot = Slot::opposite(edges);
        let is_ready = slot.is_in_corner_of(self.slot) && self.second.is_none();
        self.grip = Some(Grip::Stretching {
            drag: Drag::begin(self.on_desktop(window, cx), at),
            edges,
            is_ready,
        });
        if !is_ready {
            self.move_window(slot, None, window, cx, |this, _, _| {
                if let Some(Grip::Stretching { is_ready, .. }) = &mut this.grip {
                    *is_ready = true;
                }
            });
        }
        cx.notify();
    }

    /// The card is where it was going.
    fn halt(&mut self, cx: &mut Context<Self>) {
        if self.morph.take().is_some() {
            cx.notify();
        }
    }

    fn pointer_moved(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.grip.is_none() {
            return self.pointer_at(event, window, cx);
        }
        // The button came up where nobody saw it.
        if event.pressed_button.is_none() {
            self.put_down(window, cx);
            return;
        }
        let scale = window.scale_factor();
        let at = self.handle.on_desktop(event.position, scale);
        let card = self.on_desktop(window, cx);
        let work = self.work(card);
        let (shape, layout) = (self.layout.shape, self.layout);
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
                let size = frame::stretched(shape, *edges, start, way, work, scale);
                if size != self.frame.size {
                    self.frame = Frame::new(layout, size);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    /// The end of what a hand did. Says whether that was more than a click.
    fn put_down(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if let Some(guide) = &self.guide {
            guide.hide();
        }
        let grip = self.grip.take();
        let is_done = match grip {
            Some(Grip::Moving { drag, is_second }) => {
                cx.notify();
                if drag.moves() {
                    self.settle(window, cx);
                } else if is_second {
                    self.go_to_main(window, cx);
                }
                drag.moves()
            }
            Some(Grip::Stretching { drag, .. }) => {
                if drag.moves() {
                    let (shape, size) = (self.layout.shape, self.frame.size);
                    let preferences = services(cx).engine.preferences();
                    preferences.update(|settings| shape.remember(size, &mut settings.remembered));
                }
                self.settle(window, cx);
                cx.notify();
                true
            }
            None => return false,
        };
        self.lay_out(window, cx);
        is_done
    }

    fn button_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.put_down(window, cx) {
            let scale = window.scale_factor();
            let at = self.handle.on_desktop(event.position, scale);
            self.set_over(contains(self.on_desktop(window, cx), at), cx);
            // The click that ends it is not one on what is below.
            cx.stop_propagation();
        }
    }

    /// Follows the pointer while no button is down.
    fn pointer_at(&mut self, event: &MouseMoveEvent, window: &Window, cx: &mut Context<Self>) {
        let at = self
            .handle
            .on_desktop(event.position, window.scale_factor());
        let is_over = contains(self.on_desktop(window, cx), at);
        self.set_over(is_over, cx);
        if !is_over && event.pressed_button.is_none() && !self.is_on_float(event.position) {
            self.let_through(window, cx);
        }
    }

    fn is_on_float(&self, at: Point<Pixels>) -> bool {
        self.room.taken().iter().any(|it| it.contains(&at))
    }

    fn set_over(&mut self, is_over: bool, cx: &mut Context<Self>) {
        if is_over {
            self.leaving = Task::ready(());
            if !std::mem::replace(&mut self.is_over, true) {
                cx.notify();
            }
        } else if self.is_over && self.leaving.is_ready() {
            self.leaving = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LINGER).await;
                let _ = this.update(cx, |this, cx| {
                    this.is_over = false;
                    cx.notify();
                });
            });
        }
    }

    /// The shadow is nothing to press on: the pointer goes through to what is
    /// below. The window hears nothing of it then, so it has to look when that
    /// is over.
    fn let_through(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.passing.is_some() {
            return;
        }
        let handle = self.handle;
        self.passing = Some(cx.spawn_in(window, async move |this, cx| {
            handle.set_click_through(true);
            loop {
                cx.background_executor().timer(LOOK).await;
                let is_passing = this.update_in(cx, |this, window, cx| {
                    let at = cursor();
                    let all = this.handle.rect();
                    let inside = POINT {
                        x: at.x - all.left,
                        y: at.y - all.top,
                    };
                    let scale = window.scale_factor();
                    let logical = |at: i32| px(at as f32 / scale);
                    let is_seen = this.parts.iter().any(|part| contains(*part, inside));
                    is_seen
                        && !contains(this.on_desktop(window, cx), at)
                        && !this.is_on_float(point(logical(inside.x), logical(inside.y)))
                });
                if !matches!(is_passing, Ok(true)) {
                    break;
                }
            }
            handle.set_click_through(false);
            let _ = this.update(cx, |this, _| {
                // This is the end of that task.
                this.passing.take().into_iter().for_each(Task::detach);
            });
        }));
    }

    /// Whether the buttons are there.
    fn is_awake(&self, window: &Window, cx: &App) -> bool {
        self.is_over || self.grip.is_some() || is_anything_open(window, cx)
    }

    // ------------------------------------------------------------ the rest

    /// Says something along the lower edge for a moment.
    fn say(&mut self, icon: IconName, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.said = Some(Said {
            icon,
            text: text.into(),
            since: Instant::now(),
            is_over: false,
        });
        self.saying = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAID).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(said) = &mut this.said {
                    (said.since, said.is_over) = (Instant::now(), true);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    fn go_to_main(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        super::show_main(cx);
        self.leave(window, cx);
    }

    /// Closes it and says that the music goes on, unless that is known.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx);
        let view = self.view;
        super::once(
            |it| &mut it.told_of_mini,
            cx,
            move |cx| {
                const GOES_ON: &str = "迷你播放器已关闭，歌继续放";
                let has_window = cx.global::<Desktop>().handle.is_shown();
                if has_window {
                    let said = Toast::new(GOES_ON).icon(IconName::PictureInPicture);
                    toast(cx, said.action("再打开", move |_, cx| open(view, cx)));
                } else {
                    super::say(GOES_ON, "点托盘里的图标打开主窗口。", cx);
                }
            },
        );
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.went.is_some() {
            return;
        }
        if is_anything_open(window, cx) {
            close_menu(window, cx);
        }
        self.went = Some(Instant::now());
        super::set_mini_place(None, cx);
        self.going = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(motion::paced(GO)).await;
            let _ = cx.update(|window, cx| {
                cx.global_mut::<Current>().0 = None;
                window.remove_window();
                super::tell_player(cx);
            });
        });
        cx.notify();
    }

    /// It was to go, and is wanted again.
    fn stay(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.went.take().is_some() {
            self.going = Task::ready(());
            let card = self.on_desktop(window, cx);
            super::set_mini_place(Some(card), cx);
        }
    }
}
