//! The lyrics on the desktop: a line and a smaller one under it, above all
//! windows and without any ground of their own. Under the pointer they get
//! one, and a strip of controls beside it, which is a second window. Locked,
//! the pointer goes through both.

#[cfg(feature = "devtools")]
pub mod dev;
mod hover;
pub mod ink;
mod lines;
mod place;
mod scene;
mod tools;

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, Entity, Global, Pixels,
    Point, Size, Task, WeakEntity, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, px, size,
};
use lapis_model::{Phase, PlayState};
use lapis_store::settings::{self, LyricsPlace, SecondLine};
use lapis_ui::{ActiveTheme, motion};
use windows::Win32::Foundation::{POINT, RECT};

use self::{
    hover::{Hover, Pointer, Shown},
    lines::Lines,
    place::Tools,
    tools::{Key, Panel, Strip, ToolsView},
};
use super::window::{Drag, Edges, Guide, Handle, contains, cursor, later, size_of_rect, work_area};
use crate::services::services;

/// How often it is looked where the pointer is, while that matters.
const LOOK: Duration = Duration::from_millis(60);
/// How often it is looked whether something fills the screen.
const LOOK_BEHIND: Duration = Duration::from_secs(1);
/// What is on its way out is gone after this.
const GONE: Duration = Duration::from_millis(200);
/// A panel closes when the pointer has left it for so long: a press on another
/// window is not heard of.
const PATIENCE: Duration = Duration::from_millis(1200);

struct Shared(Entity<DesktopLyrics>);

impl Global for Shared {}

/// Call once, when there are services.
pub fn start(cx: &mut App) {
    let desk = cx.new(DesktopLyrics::new);
    cx.set_global(Shared(desk.clone()));
    desk.update(cx, |desk, cx| desk.apply(cx));
}

/// A screen has come or gone, or has another size, or the mini player is
/// somewhere else.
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

/// The button is down on the text.
struct Hold {
    drag: Drag,
    edges: Edges,
}

/// Where the lyrics are and what is up beside them. Both windows show it.
pub struct DesktopLyrics {
    look: settings::DesktopLyrics,
    /// Horizontal and vertical.
    places: [Option<LyricsPlace>; 2],
    windows: Option<Windows>,
    is_opening: bool,
    /// Whether they are to be seen, or are on their way out.
    is_visible: bool,
    /// Something else fills the screen.
    is_covered: bool,
    /// The strip has a button for getting the words again.
    has_retry: bool,
    scale: f32,
    /// Where the text is, or will be in a moment.
    text: RECT,
    tools: Tools,
    /// The part of the other window that is not cut away.
    part: Option<RECT>,
    hover: Hover,
    hold: Option<Hold>,
    panel: Option<Panel>,
    /// Since when the pointer is away from the panel.
    panel_left: Option<Instant>,
    /// The control that says something, and how large that is.
    tip: Option<(Key, Size<Pixels>)>,
    guide: Option<Rc<Guide>>,
    is_watching: bool,
    is_looking_behind: bool,
    hiding: Task<()>,
    trimming: Task<()>,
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

    fn change(&self, change: impl FnOnce(&mut settings::DesktopLyrics), cx: &App) {
        let preferences = services(cx).engine.preferences();
        preferences.update(|settings| change(&mut settings.desktop_lyrics));
    }

    /// Takes the settings over.
    fn apply(&mut self, cx: &mut Context<Self>) {
        // The latest: what was changed here must not come back as it was.
        let now = services(cx).engine.preferences().get();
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
            // A panel may say more or less now.
            self.trim(cx);
        }
        self.attend(cx);
        self.look_behind(cx);
        cx.notify();
    }

    // Coming and going.

    /// Whether they are to be seen now.
    fn is_wanted(&self, cx: &App) -> bool {
        let is_playing = services(cx).playback.read(cx).is_playing();
        self.look.shown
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
        } else if !self.look.shown && !self.is_visible {
            // It was hidden already when it was turned off.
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
                    Err(error) => log::error!("the lyrics on the desktop do not open: {error}"),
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
                    log::warn!("the lyrics are not above other windows: {error}");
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
                if this.look.shown {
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

    /// Follows whether something fills the screen, for as long as anybody
    /// wants to know.
    fn look_behind(&mut self, cx: &mut Context<Self>) {
        let asks = |this: &Self| {
            let look = &this.look;
            let asks = look.shown && look.hide_in_full_screen && this.windows.is_some();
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
                    #[cfg(feature = "devtools")]
                    let is_covered = dev::is_covered() || handle.is_behind_full_screen();
                    #[cfg(not(feature = "devtools"))]
                    let is_covered = handle.is_behind_full_screen();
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

    // Where they are.

    fn set_scale(&mut self, scale: f32, cx: &mut Context<Self>) {
        if self.scale == scale || self.windows.is_none() {
            return;
        }
        if self.hold.is_some() {
            // It goes on from where the hand has brought it.
            let place = place::place_of(self.text, self.is_vertical(), self.scale);
            self.places[usize::from(self.is_vertical())] = Some(place);
        }
        self.scale = scale;
        self.arrange(cx);
    }

    /// Puts the text where it was left, on a screen that is there.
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

    /// Brings both windows to where the text belongs.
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
                    log::warn!("the lyrics are in the wrong place: {error}");
                }
            }
        });
        if before != self.tools {
            self.trim(cx);
            cx.notify();
        }
    }

    /// A failure brings another button.
    fn fit_strip(&mut self, cx: &mut Context<Self>) {
        if self.hold.is_none() && self.has_failed(cx) != self.has_retry {
            self.put(cx);
        }
    }

    /// Whether the words can be asked for again. While the song itself does
    /// not play, there is something else to try first.
    fn has_failed(&self, cx: &App) -> bool {
        let services = services(cx);
        let state = &services.playback.read(cx).snapshot().state;
        matches!(services.lyrics.read(cx).load().phase(), Phase::Failed(_))
            && !matches!(state, PlayState::Failed(_))
    }

    /// The part of the second window that is used, seen from its corner.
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

    /// Cuts away what is not used of the second window: at once what is
    /// needed now, and later what is still on its way out.
    fn trim(&mut self, cx: &mut Context<Self>) {
        let used = self.used(cx);
        let now = match (self.part, used) {
            (Some(before), Some(used)) => Some(RECT {
                left: before.left.min(used.left),
                top: before.top.min(used.top),
                right: before.right.max(used.right),
                bottom: before.bottom.max(used.bottom),
            }),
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

    /// Follows the pointer for as long as something depends on it. Windows
    /// that it goes through do not hear of it, and one that it leaves only
    /// hears that it is gone, not where to.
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

    /// The button went down on the text.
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

    /// The pointer is somewhere on the text, or beyond it while it is held.
    fn drag(&mut self, at: Point<Pixels>, is_held: bool, cx: &mut Context<Self>) {
        let Some(at) = self.on_desktop(at).filter(|_| self.is_visible) else {
            return;
        };
        if self.hold.is_some() && !is_held {
            // Whatever took the button has not said so.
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
                Err(error) => log::warn!("there is no line down the middle: {error}"),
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
        services(cx).engine.preferences().update(|settings| {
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

    // What the controls do.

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

/// Leaves this part of a window, or all of it.
fn uncover(handle: Handle, part: Option<RECT>) {
    if let Err(error) = handle.set_region(part) {
        log::warn!("the lyrics cover too much or too little: {error}");
    }
}

/// Opens both windows without anything to see of them.
async fn open_windows(
    desk: &WeakEntity<DesktopLyrics>,
    cx: &mut AsyncApp,
) -> Result<(Windows, f32), Box<dyn std::error::Error>> {
    let options = || WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
            point(px(0.), px(0.)),
            size(px(780.), px(109.)),
        ))),
        titlebar: None,
        focus: false,
        // Not before all of it is cut away.
        show: false,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        // They are never active; the default would slow them down for that.
        inactive_frame_interval: None,
        ..WindowOptions::default()
    };
    let desk = desk.upgrade().ok_or("nobody wants them any more")?;
    let for_text = desk.clone();
    let text = cx.update(|cx| {
        cx.open_window(options(), move |window, cx| {
            #[cfg(feature = "devtools")]
            lapis_devtools::name_window("lyrics", window, cx);
            cx.new(|cx| Lines::new(&for_text, window, cx))
        })
    });
    let text = text.await?;
    let tools = cx.update(|cx| {
        cx.open_window(options(), move |window, cx| {
            #[cfg(feature = "devtools")]
            lapis_devtools::name_window("lyrics-tools", window, cx);
            #[cfg(not(feature = "devtools"))]
            let _ = window;
            cx.new(|cx| ToolsView::new(&desk, cx))
        })
    });
    let tools = tools.await?;
    let of = |window: &mut gpui::Window| Handle::of(window).ok_or("a window without a handle");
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
