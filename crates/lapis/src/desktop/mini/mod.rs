//! The mini player: a small card that stays above other windows. It is shown as
//! a strip, as the cover, or as the cover with the lyrics or the queue.

mod card;
mod frame;
mod ground;
mod menu;
mod placement;

use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, Context, Entity, FocusHandle, Global, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, SharedString, Subscription, Task, WeakEntity, Window, WindowOptions, prelude::*,
    px, size,
};
use gpui_base::Root;
use lapis_model::Track;
use lapis_store::settings::MiniView;
use lapis_ui::{
    FloatRegion, FloatRoom, IconName, Toast, close_menu, hide_tip, is_anything_open, motion,
    refresh_menu, toast,
};
use windows::Win32::Foundation::RECT;

use self::{
    frame::{Layout, ROOM, Shape},
    ground::Ground,
    placement::{LetGo, Placement, limit, put, put_drawn},
};
use super::{
    Desktop,
    geometry::{Edges, contains},
    window::{Handle, cursor, later, popup},
};
use crate::app::scale::{self, Scale};
use crate::data::library::LibraryEvent;
use crate::lyrics::{Island, LyricsView, Metrics};
use crate::playing::{controls::Controls, queue_pane::QueuePane};
use crate::seams;
use crate::services::services;
use crate::text::desktop_mini as text;

/// Duration of the opening and closing animations.
const COME: Duration = Duration::from_millis(300);
const GO: Duration = Duration::from_millis(160);
/// Delay before the buttons disappear after the pointer has left the card.
const LINGER: Duration = Duration::from_millis(220);
/// How long a message stays on the card.
const SAID: Duration = Duration::from_secs(2);
/// How often the pointer position is polled while the window is click-through.
const LOOK: Duration = Duration::from_millis(30);

struct Opened {
    window: AnyWindowHandle,
    mini: WeakEntity<Mini>,
}

#[derive(Default)]
struct Current {
    /// Set as soon as the window exists, even before it is in its place.
    opened: Option<Opened>,
    is_opening: bool,
}

impl Global for Current {}

/// The window of the mini player, if it is open.
pub fn window(cx: &App) -> Option<AnyWindowHandle> {
    let opened = cx.try_global::<Current>()?.opened.as_ref();
    opened.map(|opened| opened.window)
}

/// Redraws the entity when the mini player opens or closes.
pub fn observe<T: 'static>(cx: &mut Context<T>) -> Subscription {
    cx.observe_global::<Current>(|_, cx| cx.notify())
}

/// Opens the mini player in its last view, or closes it. Must not be called
/// from the mini player's own window.
pub fn toggle(cx: &mut App) {
    let current = cx.try_global::<Current>();
    let Some(Opened { window, mini }) = current.and_then(|it| it.opened.as_ref()) else {
        let view = services(cx).settings.read(cx).mini_player.view;
        return open(view, cx);
    };
    let (window, mini) = (*window, mini.clone());
    let _ = window.update(cx, |_, window, cx| {
        let _ = mini.update(cx, |mini, cx| mini.close(window, cx));
    });
}

/// Opens the mini player. If it is already open, switches it to this view and
/// brings it to the front.
pub fn open(view: MiniView, cx: &mut App) {
    crate::settings::change(cx, |settings| settings.mini_player.view = view);
    if cx.try_global::<Desktop>().is_none() {
        return;
    }
    let Current { opened, is_opening } = cx.default_global::<Current>();
    if *is_opening {
        return;
    }
    if let Some(Opened { window, mini }) = opened {
        let (window, mini) = (*window, mini.clone());
        // This may be called from one of the window's own event handlers.
        return cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = mini.update(cx, |mini, cx| {
                    mini.stay(window, cx);
                    mini.show(view, window, cx);
                    let scale = window.scale_factor();
                    (mini.placement).update(cx, |it, cx| it.come_back(scale, cx));
                    let handle = mini.handle;
                    later(cx, move || handle.show(!seams::is_in_background()));
                });
            });
        });
    }
    let scale = scale::now(cx);
    let options = WindowOptions {
        focus: !seams::is_in_background(),
        ..popup(scale.outside(size(px(ROOM.0), px(ROOM.1))))
    };
    let window = cx.open_window(options, move |window, cx| {
        window.set_content_scale(scale.factor(), cx);
        lapis_ui::prepare_window(window, cx);
        seams::name_window("mini", window, cx);
        let mini = cx.new(|cx| Mini::new(view, window, cx));
        cx.default_global::<Current>().opened = Some(Opened {
            window: window.window_handle(),
            mini: mini.downgrade(),
        });
        cx.new(|cx| Root::new(mini, window, cx))
    });
    cx.default_global::<Current>().is_opening = true;
    cx.spawn(async move |cx| {
        if let Err(error) = window.await {
            log::error!("failed to open the mini player: {error}");
        } else {
            place_first(cx).await;
        }
        cx.update(|cx| {
            cx.default_global::<Current>().is_opening = false;
            super::tell_player(cx);
        });
    })
    .detach();
}

/// Runs `work` on the mini player from outside its window.
fn with<R>(
    cx: &mut gpui::AsyncApp,
    work: impl FnOnce(&mut Mini, &mut Window, &mut Context<Mini>) -> R,
) -> Option<R> {
    cx.update(|cx| {
        let Opened { window, mini } = cx.try_global::<Current>()?.opened.as_ref()?;
        let (window, mini) = (*window, mini.clone());
        let done = window.update(cx, |_, window, cx| {
            mini.update(cx, |mini, cx| work(mini, window, cx)).ok()
        });
        done.ok().flatten()
    })
}

/// Moves the new window to where the card was when it was last closed, and
/// shows it.
async fn place_first(cx: &mut gpui::AsyncApp) {
    let Some(handle) = with(cx, |mini, _, _| mini.handle) else {
        return;
    };
    if let Err(error) = handle.make_layered().and_then(|()| handle.remove_frame()) {
        log::warn!("failed to remove the frame of the mini player: {error}");
    }
    // Show it with an empty region instead of hiding it: a hidden window keeps
    // repainting endlessly after its size has changed.
    limit(handle, &[]);
    handle.show(false);
    // On a screen with a different scale, the window only gets that scale once
    // it is there, so the placement has to be done twice.
    for _ in 0..2 {
        let Some((at, parts)) = with(cx, |mini, window, cx| {
            let scale = window.scale_factor();
            (mini.placement).update(cx, |it, cx| it.first(scale, cx))
        }) else {
            return;
        };
        put(handle, at);
        limit(handle, &parts);
    }
    let is_on_top = with(cx, |mini, _, cx| {
        mini.came = Some(Instant::now());
        mini.placement.update(cx, |it, _| it.show());
        cx.notify();
        services(cx).settings.read(cx).mini_player.on_top
    });
    if is_on_top == Some(false) {
        set_on_top(handle, false);
    }
    handle.show(!seams::is_in_background());
}

fn set_on_top(handle: Handle, on_top: bool) {
    if let Err(error) = handle.set_on_top(on_top) {
        log::warn!("failed to change whether the mini player is on top: {error}");
    }
}

/// A message about an action that was just carried out.
struct Said {
    icon: IconName,
    text: SharedString,
    since: Instant,
    is_over: bool,
}

pub struct Mini {
    handle: Handle,
    view: MiniView,
    placement: Entity<Placement>,
    /// The last press was on an element where a double click must not open the
    /// main window.
    is_quiet: bool,
    /// The pointer is on the card.
    is_over: bool,
    leaving: Task<()>,
    /// The window is click-through because the pointer is over the shadow.
    is_passing: bool,
    /// When the card was first shown, and when it started to close.
    came: Option<Instant>,
    going: Option<(Instant, Task<()>)>,
    said: Option<Said>,
    saying: Task<()>,
    ticking: Task<()>,

    focus: FocusHandle,
    room: FloatRoom,
    /// The bounds of the whole card, and of the row of buttons on it.
    whole: FloatRegion,
    row: FloatRegion,
    ground: Entity<Ground>,
    controls: Entity<Controls>,
    verses: Entity<LyricsView>,
    island: Entity<Island>,
    queue: Entity<QueuePane>,
    /// The size at which the cover was last requested.
    picture: f32,
    on_top: bool,
    _watching: Vec<Subscription>,
}

/// Whether the queue can be shown. While roaming, the user does not get to see
/// the queue, and a podcast has its own page.
fn has_queue(cx: &App) -> bool {
    let playback = services(cx).playback.read(cx);
    let is_plain = matches!(playback.track(), Some(Track::Song(_) | Track::File(_)));
    is_plain && !playback.snapshot().queue.is_roaming()
}

impl Mini {
    fn new(view: MiniView, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let handle = Handle::of(window).expect("windows on this platform have a handle");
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
        let layout = Self::layout_of(view, cx);
        let size = layout.shape.size(&settings.read(cx).remembered);
        let placement = cx.new(|_| Placement::new(handle, layout, size));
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
            // The menu shows which playlists contain the current song.
            cx.subscribe_in(&library, window, |_, _, event, window, cx| {
                if matches!(event, LibraryEvent::Contents) {
                    window.defer(cx, refresh_menu);
                }
            }),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe(&controls, |_, _, cx| cx.notify()),
            cx.observe(&ground, |_, _, cx| cx.notify()),
            cx.observe_global::<Scale>(Self::rescale),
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
                // Leave menus in other windows open; opening one there may be
                // why this window lost the focus.
                if !window.is_window_active() && is_anything_open(window, cx) {
                    close_menu(window, cx);
                }
            }),
            cx.observe(&placement, |_, _, cx| cx.notify()),
        ];
        let on_top = settings.read(cx).mini_player.on_top;
        Self {
            handle,
            view,
            placement,
            is_quiet: false,
            is_over: false,
            leaving: Task::ready(()),
            is_passing: false,
            came: None,
            going: None,
            said: None,
            saying: Task::ready(()),
            ticking: Task::ready(()),
            focus,
            room: FloatRoom::new(),
            whole: FloatRegion::new(),
            row: FloatRegion::new(),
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

    /// Falls back to the lyrics if there is no queue to show.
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

    /// Switches to another view.
    fn show(&mut self, view: MiniView, window: &mut Window, cx: &mut Context<Self>) {
        if Self::seen(view, cx) == MiniView::Lyrics && Self::seen(self.view, cx) != MiniView::Lyrics
        {
            self.verses.update(cx, |verses, _| verses.settle());
        }
        self.view = view;
        self.lay_out(window, cx);
        cx.notify();
    }

    /// Switches to another view and saves the choice.
    fn choose(&mut self, view: MiniView, window: &mut Window, cx: &mut Context<Self>) {
        crate::settings::change(cx, |settings| settings.mini_player.view = view);
        self.show(view, window, cx);
    }

    /// The rectangle of the card on the desktop.
    fn on_desktop(&self, window: &Window, cx: &App) -> RECT {
        let placement = self.placement.read(cx);
        placement.on_desktop(window.scale_factor(), cx)
    }

    /// Updates the layout of the card for the current view and track.
    fn lay_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let layout = Self::layout_of(self.view, cx);
        let scale = window.scale_factor();
        if (self.placement).update(cx, |it, cx| it.lay_out(layout, scale, cx)) {
            hide_tip(window, cx);
        }
    }

    /// Applies a change of the interface scale. The window is moved in the same
    /// step, because the next change starts from its position.
    fn rescale(&mut self, cx: &mut Context<Self>) {
        let handle = self.handle;
        cx.spawn(async move |_, cx| {
            let placed = with(cx, |mini, window, cx| {
                let before = window.scale_factor();
                window.set_content_scale(scale::now(cx).factor(), cx);
                let scale = window.scale_factor();
                if scale == before {
                    return None;
                }
                hide_tip(window, cx);
                (mini.placement).update(cx, |it, cx| it.rescale(before, scale, cx))
            });
            if let Some((at, parts)) = placed.flatten() {
                put_drawn(handle, at);
                limit(handle, &parts);
            }
        })
        .detach();
    }

    // ----------------------------------------------------------- dragging

    fn grab(&mut self, at: Point<Pixels>, count: usize, window: &Window, cx: &mut Context<Self>) {
        let is_second = !std::mem::take(&mut self.is_quiet) && count == 2;
        let scale = window.scale_factor();
        (self.placement).update(cx, |it, cx| it.grab(at, is_second, scale, cx));
    }

    fn pointer_moved(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.placement.read(cx).is_held() {
            self.pointer_at(event, window, cx);
        } else if event.pressed_button.is_none() {
            // The button was released, but the mouse-up event never arrived.
            self.put_down(window, cx);
        } else {
            let scale = window.scale_factor();
            (self.placement).update(cx, |it, cx| it.follow(event.position, scale, cx));
        }
    }

    /// Ends a click, drag or resize. Returns whether the card was changed.
    fn put_down(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let scale = window.scale_factor();
        let done = (self.placement).update(cx, |placement, cx| placement.put_down(scale, cx));
        if done == LetGo::ClickedTwice {
            self.go_to_main(window, cx);
        }
        if done != LetGo::Nothing {
            self.lay_out(window, cx);
        }
        done == LetGo::Changed
    }

    fn button_up(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.put_down(window, cx) {
            let scale = window.scale_factor();
            let at = self.handle.on_desktop(event.position, scale);
            self.set_over(contains(self.on_desktop(window, cx), at), cx);
            // Releasing the card must not click the element under the pointer.
            cx.stop_propagation();
        }
    }

    /// Tracks the pointer while the card is not being dragged or resized.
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

    /// Makes the window click-through while the pointer is over the shadow. The
    /// window gets no mouse events during that time, so it polls the pointer
    /// position to find out when that is over.
    fn let_through(&mut self, window: &Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.is_passing, true) {
            return;
        }
        let handle = self.handle;
        cx.spawn_in(window, async move |this, cx| {
            handle.set_click_through(true);
            loop {
                cx.background_executor().timer(LOOK).await;
                let is_passing = this.update_in(cx, |this, window, cx| {
                    let at = cursor();
                    this.placement.read(cx).takes(at)
                        && !contains(this.on_desktop(window, cx), at)
                        && !this.is_on_float(handle.in_window(at, window.scale_factor()))
                });
                if !matches!(is_passing, Ok(true)) {
                    break;
                }
            }
            // Skip this if the window is gone.
            if this.update(cx, |this, _| this.is_passing = false).is_ok() {
                handle.set_click_through(false);
            }
        })
        .detach();
    }

    /// Whether the buttons are shown.
    fn is_awake(&self, window: &Window, cx: &App) -> bool {
        self.is_over || self.placement.read(cx).is_held() || is_anything_open(window, cx)
    }

    // ------------------------------------------------------------ the rest

    /// Shows a message along the lower edge for a moment.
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

    /// Closes the mini player. The first time, tells the user that playback
    /// continues.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx);
        let view = self.view;
        super::once(
            |it| &mut it.told_of_mini,
            cx,
            move |cx| {
                let has_window = cx.global::<Desktop>().handle.is_shown();
                if has_window {
                    let said = Toast::new(text::closed()).icon(IconName::PictureInPicture);
                    toast(
                        cx,
                        said.action(text::closed_reopen(), move |_, cx| open(view, cx)),
                    );
                } else {
                    super::say(text::closed(), text::closed_text(), cx);
                }
            },
        );
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.going.is_some() {
            return;
        }
        if is_anything_open(window, cx) {
            close_menu(window, cx);
        }
        super::set_mini_place(None, cx);
        let going = cx.spawn_in(window, async move |_, cx| {
            cx.background_executor().timer(motion::paced(GO)).await;
            let _ = cx.update(|window, cx| {
                cx.global_mut::<Current>().opened = None;
                window.remove_window();
                super::tell_player(cx);
            });
        });
        self.going = Some((Instant::now(), going));
        cx.notify();
    }

    /// Cancels closing, because the mini player was opened again.
    fn stay(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.going.take().is_some() {
            let card = self.on_desktop(window, cx);
            super::set_mini_place(Some(card), cx);
        }
    }
}
