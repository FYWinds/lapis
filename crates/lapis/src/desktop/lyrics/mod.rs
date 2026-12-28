//! The desktop lyrics: a line with a smaller one below it. They either float on
//! top of all other windows, or are on the taskbar, see [`taskbar`].
//!
//! The floating lyrics have no background. When the pointer is over them, a
//! background appears, and a strip of controls beside it, which is a second
//! window. When the lyrics are locked, clicks pass through them.

mod hover;
pub mod ink;
mod lines;
pub mod names;
mod place;
#[cfg(feature = "devtools")]
mod report;
mod scene;
pub mod taskbar;
mod text;
mod tools;

#[cfg(feature = "devtools")]
pub use report::report;

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, Entity, Global, Pixels,
    Point, Size, Task, WeakEntity, px, size,
};
use lapis_model::{Phase, PlayState};
use lapis_store::settings::{self, LyricsPlace, LyricsStyle, SecondLine};
use lapis_ui::{ActiveTheme, motion};
use windows::Win32::Foundation::{POINT, RECT};

use self::{
    hover::{Hover, Pointer, Shown},
    place::Tools,
    text::TextView,
    tools::{Key, Panel, Strip, ToolsView},
};
use super::geometry::{Edges, contains, size_of_rect, union};
use super::window::{Drag, Guide, Handle, cursor, later, popup, work_area};
use crate::{seams, services::services};

/// How often the pointer position is polled while it matters.
const LOOK: Duration = Duration::from_millis(60);
/// How often to check whether another window fills the screen.
const LOOK_BEHIND: Duration = Duration::from_secs(1);
/// Time until everything that is fading out has disappeared.
const GONE: Duration = Duration::from_millis(200);
/// A panel closes when the pointer has been away from it for this long, because
/// clicks in other windows are not reported.
const PATIENCE: Duration = Duration::from_millis(1200);

struct Shared(Entity<DesktopLyrics>);

impl Global for Shared {}

/// Call once, after the services have been created.
pub fn start(cx: &mut App) {
    let desk = cx.new(DesktopLyrics::new);
    cx.set_global(Shared(desk.clone()));
    desk.update(cx, |desk, cx| desk.apply(cx));
    taskbar::start(cx);
}

/// Call when a screen was added, removed or resized, or when the mini player
/// has moved.
pub fn surroundings_changed(cx: &mut App) {
    if let Some(Shared(desk)) = cx.try_global() {
        desk.clone().update(cx, |desk, cx| {
            if desk.hold.is_none() {
                desk.arrange(cx);
            }
        });
    }
}

struct Windows {
    text: AnyWindowHandle,
    tools: AnyWindowHandle,
    text_handle: Handle,
    tools_handle: Handle,
}

/// A drag that started on the text, while the button is down.
struct Hold {
    drag: Drag,
    edges: Edges,
}

/// Position of the floating lyrics and state of the controls, shared by both
/// windows.
pub struct DesktopLyrics {
    look: settings::DesktopLyrics,
    /// The saved places for horizontal and for vertical text.
    places: [Option<LyricsPlace>; 2],
    windows: Option<Windows>,
    is_opening: bool,
    /// False as soon as the lyrics start to fade out.
    is_visible: bool,
    /// Another window fills the screen.
    is_covered: bool,
    /// The strip has a button for reloading the lyrics.
    has_retry: bool,
    scale: f32,
    /// Where the text window is, or is about to be moved to.
    text: RECT,
    tools: Tools,
    /// The visible region of the tools window.
    part: Option<RECT>,
    hover: Hover,
    hold: Option<Hold>,
    panel: Option<Panel>,
    /// When the pointer left the panel.
    panel_left: Option<Instant>,
    /// The control that has a tooltip open, and the size of the tooltip.
    tip: Option<(Key, Size<Pixels>)>,
    guide: Option<Rc<Guide>>,
    is_watching: bool,
    is_looking_behind: bool,
    hiding: Task<()>,
    trimming: Task<()>,
}

fn change(cx: &mut App, change: impl FnOnce(&mut settings::DesktopLyrics)) {
    crate::settings::change(cx, |settings| change(&mut settings.desktop_lyrics));
}

impl DesktopLyrics {
    fn new(cx: &mut Context<Self>) -> Self {
        let (playback, lyrics, settings) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.lyrics.clone(),
                services.settings.clone(),
            )
        };
        cx.observe(&settings, |this, _, cx| this.apply(cx)).detach();
        cx.observe(&playback, |this, _, cx| {
            this.attend(cx);
            this.fit_strip(cx);
        })
        .detach();
        cx.observe(&lyrics, |this, _, cx| this.fit_strip(cx))
            .detach();
        Self {
            look: settings::DesktopLyrics::default(),
            places: [None, None],
            windows: None,
            is_opening: false,
            is_visible: false,
            is_covered: false,
            has_retry: false,
            scale: 1.,
            text: RECT::default(),
            tools: Tools::default(),
            part: None,
            hover: Hover::default(),
            hold: None,
            panel: None,
            panel_left: None,
            tip: None,
            guide: None,
            is_watching: false,
            is_looking_behind: false,
            hiding: Task::ready(()),
            trimming: Task::ready(()),
        }
    }

    fn look(&self) -> &settings::DesktopLyrics {
        &self.look
    }

    fn is_visible(&self) -> bool {
        self.is_visible
    }

    fn shown(&self) -> Shown {
        self.hover.shown()
    }

    fn is_vertical(&self) -> bool {
        place::is_vertical(self.look.direction)
    }

    fn has_second(&self) -> bool {
        self.look.second_line != SecondLine::None
    }

    /// Applies the current settings.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let now = services(cx).settings.read(cx).clone();
        let mut look = now.desktop_lyrics.clone();
        if self.hold.is_some() {
            look.size = self.look.size;
        }
        let places = [
            now.remembered.horizontal_lyrics.clone(),
            now.remembered.vertical_lyrics.clone(),
        ];
        let before = std::mem::replace(&mut self.look, look);
        let has_moved = self.places != places;
        self.places = places;
        if before.direction != self.look.direction {
            self.panel = None;
        }
        if before.locked != self.look.locked {
            self.set_lock(cx);
        }
        let shape = |look: &settings::DesktopLyrics| {
            let has_second = look.second_line != SecondLine::None;
            (look.size, look.direction, has_second)
        };
        if self.hold.is_none() && (has_moved || shape(&before) != shape(&self.look)) {
            self.arrange(cx);
        } else {
            // The size of an open panel may have changed.
            self.trim(cx);
        }
        self.attend(cx);
        self.look_behind(cx);
        cx.notify();
    }

    // Showing and hiding.

    fn is_on(&self) -> bool {
        self.look.shown && self.look.style == LyricsStyle::Floating
    }

    /// Whether the lyrics should be visible now.
    fn is_wanted(&self, cx: &App) -> bool {
        let is_playing = services(cx).playback.read(cx).is_playing();
        self.is_on()
            && !(self.look.hide_in_full_screen && self.is_covered)
            && !(self.look.hide_when_paused && !is_playing)
    }

    fn attend(&mut self, cx: &mut Context<Self>) {
        let wanted = self.is_wanted(cx);
        if self.windows.is_none() {
            if wanted && !self.is_opening {
                self.open(cx);
            }
        } else if wanted != self.is_visible {
            if wanted {
                self.reveal(cx);
            } else {
                self.conceal(cx);
            }
        } else if !self.is_on() && !self.is_visible {
            // Already hidden when it was turned off, but still open.
            self.conceal(cx);
        }
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.is_opening = true;
        cx.spawn(async move |this, cx| {
            let opened = open_windows(&this, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.is_opening = false;
                match opened {
                    Ok((windows, scale)) => {
                        this.windows = Some(windows);
                        this.scale = scale;
                        if this.look.locked {
                            this.hover.lock(cursor(), false, Instant::now());
                            this.pass_through(cx);
                        }
                        this.arrange(cx);
                        this.look_behind(cx);
                        this.attend(cx);
                    }
                    Err(error) => log::error!("failed to open the desktop lyrics: {error}"),
                }
            });
        })
        .detach();
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Some(windows) = &self.windows else {
            return;
        };
        self.hiding = Task::ready(());
        self.is_visible = true;
        let (text, tools) = (windows.text_handle, windows.tools_handle);
        later(cx, move || {
            uncover(text, None);
            for handle in [text, tools] {
                if let Err(error) = handle.set_on_top(true) {
                    log::warn!("failed to keep the desktop lyrics on top: {error}");
                }
            }
        });
        self.watch(cx);
        cx.notify();
    }

    fn conceal(&mut self, cx: &mut Context<Self>) {
        self.is_visible = false;
        self.hold = None;
        self.panel = None;
        self.tip = None;
        if self.look.locked {
            self.hover.lock(cursor(), false, Instant::now());
        } else {
            self.hover.reset();
        }
        self.hide_guide(cx);
        self.trim(cx);
        self.hiding = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::paced(GONE)).await;
            let _ = this.update(cx, |this, cx| {
                if this.is_on() {
                    if let Some(windows) = &this.windows {
                        let handle = windows.text_handle;
                        later(cx, move || uncover(handle, Some(RECT::default())));
                    }
                } else if let Some(windows) = this.windows.take() {
                    this.part = None;
                    for window in [windows.text, windows.tools] {
                        cx.defer(move |cx| {
                            let _ = window.update(cx, |_, window, _| window.remove_window());
                        });
                    }
                }
            });
        });
        cx.notify();
    }

    /// Checks regularly whether another window fills the screen, for as long as
    /// the settings require it.
    fn look_behind(&mut self, cx: &mut Context<Self>) {
        let asks = |this: &Self| {
            let asks = this.is_on() && this.look.hide_in_full_screen && this.windows.is_some();
            asks.then(|| this.windows.as_ref().map(|it| it.text_handle))
                .flatten()
        };
        if self.is_looking_behind || asks(self).is_none() {
            return;
        }
        self.is_looking_behind = true;
        cx.spawn(async move |this, cx| {
            loop {
                let goes_on = this.update(cx, |this, cx| {
                    let Some(handle) = asks(this) else {
                        this.is_looking_behind = false;
                        this.is_covered = false;
                        return false;
                    };
                    let is_covered = seams::is_covered(cx) || handle.is_behind_full_screen();
                    if std::mem::replace(&mut this.is_covered, is_covered) != is_covered {
                        this.attend(cx);
                    }
                    true
                });
                if !matches!(goes_on, Ok(true)) {
                    return;
                }
                cx.background_executor().timer(LOOK_BEHIND).await;
            }
        })
        .detach();
    }

    // Placement.

    fn set_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.scale == scale || self.windows.is_none() {
            return;
        }
        if self.hold.is_some() {
            // Continue from where the user has dragged it.
            let place = place::place_of(self.text, self.is_vertical(), self.scale);
            self.places[usize::from(self.is_vertical())] = Some(place);
        }
        self.scale = scale;
        self.arrange(cx);
    }

    /// Puts the text at its saved place, or on the nearest screen if that one
    /// is gone.
    fn arrange(&mut self, cx: &mut Context<Self>) {
        let is_vertical = self.is_vertical();
        let place = self.places[usize::from(is_vertical)].as_ref();
        let on = place.map_or(POINT::default(), |place| POINT {
            x: place.x as i32,
            y: place.y as i32,
        });
        let thickness = place::thickness(self.look.size, self.has_second());
        let mini = super::mini_place(cx);
        let work = work_area(on);
        self.text = place::text(place, mini, thickness, is_vertical, work, self.scale);
        self.put(cx);
    }

    /// Moves both windows to match `self.text`.
    fn put(&mut self, cx: &mut Context<Self>) {
        self.has_retry = self.has_failed(cx);
        let Some(windows) = &self.windows else {
            return;
        };
        let middle = POINT {
            x: (self.text.left + self.text.right) / 2,
            y: (self.text.top + self.text.bottom) / 2,
        };
        let strip = Strip::new(self.has_retry);
        let tools = Tools::beside(
            self.text,
            strip.length,
            self.is_vertical(),
            work_area(middle),
            self.scale,
        );
        let before = std::mem::replace(&mut self.tools, tools);
        let places = [
            (windows.text_handle, self.text),
            (windows.tools_handle, self.tools.window),
        ];
        later(cx, move || {
            for (handle, rect) in places {
                let at = POINT {
                    x: rect.left,
                    y: rect.top,
                };
                if let Err(error) = handle.place(at, size_of_rect(rect)) {
                    log::warn!("failed to position the desktop lyrics: {error}");
                }
            }
        });
        if before != self.tools {
            self.trim(cx);
            cx.notify();
        }
    }

    /// Adds or removes the retry button when the loading state changes.
    fn fit_strip(&mut self, cx: &mut Context<Self>) {
        if self.hold.is_none() && self.has_failed(cx) != self.has_retry {
            self.put(cx);
        }
    }

    /// Whether to offer reloading the lyrics. If the song itself failed to
    /// play, that has to be fixed first.
    fn has_failed(&self, cx: &App) -> bool {
        let services = services(cx);
        let state = &services.playback.read(cx).snapshot().state;
        matches!(services.lyrics.read(cx).load().phase(), Phase::Failed(_))
            && !matches!(state, PlayState::Failed(_))
    }

    /// The part of the tools window that is in use, relative to the window.
    fn used(&self, cx: &App) -> Option<RECT> {
        let shadow = |bounds: Bounds<Pixels>| bounds.dilate(px(place::SHADOW));
        let main = match self.shown() {
            Shown::Nothing => return None,
            Shown::Controls => self.tools.strip,
            Shown::Unlock { tells } => self.tools.instead(tools::unlock_size(tells)),
        };
        let panel = self.panel.map(|panel| self.panel_bounds(panel, cx));
        let used = [panel, self.tip_bounds()]
            .into_iter()
            .flatten()
            .map(shadow)
            .fold(shadow(main), |all, part| all.union(&part));
        Some(self.tools.part(used, self.scale))
    }

    fn panel_bounds(&self, panel: Panel, cx: &App) -> Bounds<Pixels> {
        let strip = Strip::new(self.has_retry);
        let button = strip.key(panel.key(), &self.tools, self.is_vertical());
        let button = button.unwrap_or(self.tools.strip);
        self.tools
            .beyond(button, panel.size(tools::hint(self, cx).is_some()), 8.)
    }

    fn tip_bounds(&self) -> Option<Bounds<Pixels>> {
        let (key, size) = self.tip?;
        let strip = Strip::new(self.has_retry);
        let button = strip.key(key, &self.tools, self.is_vertical())?;
        Some(self.tools.beyond(button, size, 6.))
    }

    /// Limits the tools window to the part that is in use. New parts are added
    /// immediately; parts that are fading out are removed later.
    fn trim(&mut self, cx: &mut Context<Self>) {
        let used = self.used(cx);
        let now = match (self.part, used) {
            (Some(before), Some(used)) => Some(union(before, used)),
            (before, used) => before.or(used),
        };
        self.cut(now, cx);
        self.trimming = if now == used {
            Task::ready(())
        } else {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::paced(GONE)).await;
                let _ = this.update(cx, |this, cx| {
                    let used = this.used(cx);
                    this.cut(used, cx);
                });
            })
        };
    }

    fn cut(&mut self, part: Option<RECT>, cx: &App) {
        let Some(windows) = &self.windows else {
            return;
        };
        if std::mem::replace(&mut self.part, part) != part {
            let handle = windows.tools_handle;
            later(cx, move || uncover(handle, Some(part.unwrap_or_default())));
        }
    }

    // The pointer.

    fn set_lock(&mut self, cx: &mut Context<Self>) {
        self.hold = None;
        self.panel = None;
        self.tip = None;
        if self.look.locked {
            self.hover.lock(cursor(), true, Instant::now());
        } else {
            self.hover.unlock();
        }
        self.pass_through(cx);
        self.trim(cx);
        self.watch(cx);
    }

    fn pass_through(&self, cx: &App) {
        if let Some(windows) = &self.windows {
            let (handle, locked) = (windows.text_handle, self.look.locked);
            later(cx, move || handle.set_click_through(locked));
        }
    }

    /// Polls the pointer position for as long as it matters. A click-through
    /// window gets no mouse events, and a window that the pointer leaves is
    /// told that it left, but not where it went.
    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.is_watching || !self.watches() {
            return;
        }
        self.is_watching = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK).await;
                let goes_on = this.update(cx, |this, cx| {
                    this.is_watching = this.watches();
                    if this.is_watching {
                        let at = cursor();
                        this.follow(at, contains(this.text, at), cx);
                    }
                    this.is_watching
                });
                if !matches!(goes_on, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn watches(&self) -> bool {
        self.is_visible && self.windows.is_some() && self.hover.is_watching()
    }

    fn follow(&mut self, at: POINT, on_text: bool, cx: &mut Context<Self>) {
        let window = self.tools.window;
        let on_tools = self.used(cx).is_some_and(|part| {
            let from = POINT {
                x: at.x - window.left,
                y: at.y - window.top,
            };
            contains(part, from)
        });
        let now = Instant::now();
        if self.panel.is_none() || on_text || on_tools {
            self.panel_left = None;
        } else if now - *self.panel_left.get_or_insert(now) >= PATIENCE {
            self.close_panel(cx);
        }
        let pointer = Pointer {
            at,
            on_text,
            on_tools,
        };
        let held = self.hold.is_some() || self.panel.is_some();
        let before = self.shown();
        self.hover.follow(pointer, held, now);
        if self.shown() != before {
            if self.shown() == Shown::Nothing {
                self.tip = None;
            }
            self.trim(cx);
            cx.notify();
        }
    }

    fn on_desktop(&self, at: Point<Pixels>) -> Option<POINT> {
        let handle = self.windows.as_ref()?.text_handle;
        Some(handle.on_desktop(at, self.scale))
    }

    /// Handles a press of the left button on the text.
    fn press(&mut self, edges: Edges, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.close_panel(cx);
        if self.look.locked {
            return;
        }
        self.hold = self.on_desktop(at).map(|at| Hold {
            drag: Drag::begin(self.text, at),
            edges,
        });
    }

    /// Handles pointer movement over the text, or anywhere during a drag.
    fn drag(&mut self, at: Point<Pixels>, is_held: bool, cx: &mut Context<Self>) {
        let Some(at) = self.on_desktop(at).filter(|_| self.is_visible) else {
            return;
        };
        if self.hold.is_some() && !is_held {
            // The mouse-up event never arrived.
            self.release(cx);
        }
        self.follow(at, true, cx);
        self.watch(cx);
        let (is_vertical, has_second, scale) = (self.is_vertical(), self.has_second(), self.scale);
        let Some(hold) = &mut self.hold else {
            return;
        };
        if hold.edges != Edges::default() {
            let Some(way) = hold.drag.way(at, scale) else {
                return;
            };
            let work = work_area(at);
            let (rect, size) = place::pulled(hold.edges, way, has_second, is_vertical, work, scale);
            if self.look.size != size {
                self.look.size = size;
                cx.notify();
            }
            self.text = rect;
            return self.put(cx);
        }
        let Some(dragged) = hold.drag.follow(self.text, at, scale) else {
            return;
        };
        self.text = dragged.rect;
        self.put(cx);
        if self.guide.is_none() && dragged.is_centered {
            match Guide::new(cx.theme().accent) {
                Ok(guide) => self.guide = Some(Rc::new(guide)),
                Err(error) => log::warn!("failed to create the guide: {error}"),
            }
        }
        if let Some(guide) = self.guide.clone() {
            later(cx, move || guide.follow(dragged, scale));
        }
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        let Some(hold) = self.hold.take() else {
            return;
        };
        self.hide_guide(cx);
        self.fit_strip(cx);
        if !hold.drag.moves() {
            return;
        }
        let is_vertical = self.is_vertical();
        let place = place::place_of(self.text, is_vertical, self.scale);
        self.places[usize::from(is_vertical)] = Some(place.clone());
        let size = self.look.size;
        crate::settings::change(cx, |settings| {
            settings.desktop_lyrics.size = size;
            let remembered = &mut settings.remembered;
            if is_vertical {
                remembered.vertical_lyrics = Some(place);
            } else {
                remembered.horizontal_lyrics = Some(place);
            }
        });
    }

    fn hide_guide(&self, cx: &App) {
        if let Some(guide) = self.guide.clone() {
            later(cx, move || guide.hide());
        }
    }

    // Actions of the controls.

    fn toggle_panel(&mut self, panel: Panel, cx: &mut Context<Self>) {
        self.panel = (self.panel != Some(panel)).then_some(panel);
        self.panel_left = None;
        self.tip = None;
        self.trim(cx);
        cx.notify();
    }

    fn close_panel(&mut self, cx: &mut Context<Self>) {
        if self.panel.take().is_some() {
            self.trim(cx);
            cx.notify();
        }
    }

    fn set_tip(&mut self, tip: Option<(Key, Size<Pixels>)>, cx: &mut Context<Self>) {
        if self.tip != tip {
            self.tip = tip;
            self.trim(cx);
        }
    }
}

/// Limits a window to this part, or shows all of it if there is none.
fn uncover(handle: Handle, part: Option<RECT>) {
    if let Err(error) = handle.set_region(part) {
        log::warn!("failed to set the visible region of the desktop lyrics: {error}");
    }
}

/// Opens both windows with an empty region, so that nothing is visible yet.
async fn open_windows(
    desk: &WeakEntity<DesktopLyrics>,
    cx: &mut AsyncApp,
) -> Result<(Windows, f32), Box<dyn std::error::Error>> {
    let options = || popup(size(px(780.), px(109.)));
    let desk = desk.upgrade().ok_or("the desktop lyrics no longer exist")?;
    let for_text = desk.clone();
    let text = cx.update(|cx| {
        cx.open_window(options(), move |window, cx| {
            seams::name_window("lyrics", window, cx);
            cx.new(|cx| TextView::new(&for_text, window, cx))
        })
    });
    let text = text.await?;
    let tools = cx.update(|cx| {
        cx.open_window(options(), move |window, cx| {
            lapis_ui::center_exactly(window);
            seams::name_window("lyrics-tools", window, cx);
            cx.new(|cx| ToolsView::new(&desk, cx))
        })
    });
    let tools = tools.await?;
    let of = |window: &mut gpui::Window| Handle::of(window).ok_or("the window has no handle");
    let (text_handle, scale) =
        text.update(cx, |_, window, _| (of(window), window.scale_factor()))?;
    let tools_handle = tools.update(cx, |_, window, _| of(window))?;
    let (text_handle, tools_handle) = (text_handle?, tools_handle?);
    for handle in [text_handle, tools_handle] {
        handle.remove_frame()?;
        handle.never_activate()?;
        handle.set_region(Some(RECT::default()))?;
        handle.show(false);
    }
    let windows = Windows {
        text: text.into(),
        tools: tools.into(),
        text_handle,
        tools_handle,
    };
    Ok((windows, scale))
}
