//! The desktop lyrics in the free space of the taskbar. Their window is a child
//! of the taskbar, so that it stays above it and moves along when the taskbar
//! hides. If Windows does not allow that, it is a window on top of the taskbar.

mod place;
mod reader;
mod view;

use std::mem;

use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, Global, Task, px, size,
};
use lapis_store::settings::{self, LyricsStyle};
use lapis_ui::motion;
use windows::Win32::Foundation::{POINT, RECT};

use self::{
    place::Span,
    reader::{Reader, Reading},
    view::TaskbarView,
};
use super::GONE;
use crate::desktop::{
    geometry::size_of_rect,
    window::{Handle, later, popup},
};
use crate::{seams, services::services};

pub use view::frame;

struct Shared(Entity<TaskbarLyrics>);

impl Global for Shared {}

/// Call once, after the services have been created.
pub fn start(cx: &mut App) {
    let lyrics = cx.new(TaskbarLyrics::new);
    cx.set_global(Shared(lyrics.clone()));
    lyrics.update(cx, TaskbarLyrics::apply);
}

/// `None` before [`start`].
pub fn shared(cx: &App) -> Option<&Entity<TaskbarLyrics>> {
    cx.try_global().map(|Shared(lyrics)| lyrics)
}

/// Call when the taskbar may have been moved, resized or created again, or when
/// its color has changed.
pub fn taskbar_changed(cx: &mut App) {
    if let Some(lyrics) = shared(cx).cloned() {
        lyrics.update(cx, |this, cx| {
            if let Some((reader, _)) = &this.reader {
                reader.look();
                cx.notify();
            }
        });
    }
}

/// Why the lyrics are turned on but not visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trouble {
    /// There is no taskbar.
    Missing,
    /// The taskbar is at the left or right edge of the screen.
    Vertical,
    /// There is not enough space.
    Full,
}

struct Open {
    window: AnyWindowHandle,
    handle: Handle,
    taskbar: Handle,
    /// Whether it is a child of the taskbar.
    is_child: bool,
}

pub struct TaskbarLyrics {
    look: settings::DesktopLyrics,
    /// Only while the lyrics are shown.
    reader: Option<(Reader, Task<()>)>,
    /// The latest reading. `None` until the first one, and `Some(None)` if there
    /// is no taskbar.
    reading: Option<Option<Reading>>,
    open: Option<Open>,
    is_opening: bool,
    /// A taskbar that does not accept child windows.
    refusing: Option<Handle>,
    /// False as soon as the lyrics start to fade out.
    is_visible: bool,
    /// Where the lyrics belong on the taskbar. `None` if there is no space.
    place: Option<Span>,
    /// The last `place`, where the lyrics fade out when there is no space.
    last_place: Span,
    /// How often the lyrics have moved to a different space.
    jumps: usize,
    /// The visible part of the window.
    region: RECT,
    hiding: Task<()>,
}

impl TaskbarLyrics {
    fn new(cx: &mut Context<Self>) -> Self {
        let (playback, settings) = {
            let services = services(cx);
            (services.playback.clone(), services.settings.clone())
        };
        cx.observe(&settings, |this, _, cx| this.apply(cx)).detach();
        cx.observe(&playback, |this, _, cx| this.attend(cx))
            .detach();
        // The window is destroyed along with the taskbar when Explorer exits.
        let this = cx.weak_entity();
        cx.on_window_closed(move |cx, closed| {
            let _ = this.update(cx, |this, cx| {
                let open = this.open.as_ref();
                if open.is_some_and(|open| open.window.window_id() == closed) {
                    this.forget_window();
                    this.read_again(cx);
                }
            });
        })
        .detach();
        Self {
            look: settings::DesktopLyrics::default(),
            reader: None,
            reading: None,
            open: None,
            is_opening: false,
            refusing: None,
            is_visible: false,
            place: None,
            last_place: Span { start: 0, end: 0 },
            jumps: 0,
            region: RECT::default(),
            hiding: Task::ready(()),
        }
    }

    pub fn look(&self) -> &settings::DesktopLyrics {
        &self.look
    }

    pub fn is_visible(&self) -> bool {
        self.is_visible
    }

    fn last_place(&self) -> Span {
        self.last_place
    }

    fn jumps(&self) -> usize {
        self.jumps
    }

    fn latest(&self) -> Option<&Reading> {
        self.reading.as_ref()?.as_ref()
    }

    pub fn trouble(&self) -> Option<Trouble> {
        let reading = self.reading.as_ref().filter(|_| self.reader.is_some())?;
        match reading {
            None => Some(Trouble::Missing),
            Some(reading) if is_vertical(reading) => Some(Trouble::Vertical),
            Some(_) if self.place.is_none() => Some(Trouble::Full),
            Some(_) => None,
        }
    }

    fn is_on(&self) -> bool {
        self.look.shown && self.look.style == LyricsStyle::Taskbar
    }

    /// Applies the current settings.
    fn apply(&mut self, cx: &mut Context<Self>) {
        let look = services(cx).settings.read(cx).desktop_lyrics.clone();
        if self.look != look {
            self.look = look;
            self.arrange();
            self.attend(cx);
            cx.notify();
        }
    }

    /// Shows or hides the lyrics as needed.
    fn attend(&mut self, cx: &mut Context<Self>) {
        let is_playing = services(cx).playback.read(cx).is_playing();
        let wanted = self.is_on() && (is_playing || !self.look.hide_when_paused);
        if wanted != self.reader.is_some() {
            // The taskbar may change while nothing reads it.
            self.reading = None;
            self.reader = if wanted { self.read(cx) } else { None };
            cx.notify();
        }
        let on = self
            .latest()
            .filter(|reading| wanted && !reading.is_away && self.place.is_some())
            .filter(|_| !seams::is_covered(cx))
            .map(|reading| (reading.taskbar, reading.rect));
        let Some(open) = &self.open else {
            if let Some((taskbar, rect)) = on
                && !self.is_opening
            {
                self.open(taskbar, rect, cx);
            }
            return;
        };
        if on.is_some() != self.is_visible {
            if self.is_visible {
                self.conceal(cx);
            } else {
                if let Some((reader, _)) = &self.reader {
                    reader.raise(open.handle, open.is_child);
                }
                self.hiding = Task::ready(());
                self.is_visible = true;
                cx.notify();
            }
        } else if !self.is_on() && !self.is_visible {
            // Already hidden when it was turned off, but still open.
            self.conceal(cx);
        }
    }

    /// Call when the taskbar is gone.
    fn read_again(&mut self, cx: &mut Context<Self>) {
        self.reading = None;
        if let Some((reader, _)) = &self.reader {
            reader.look();
        }
        cx.notify();
    }

    fn read(&self, cx: &Context<Self>) -> Option<(Reader, Task<()>)> {
        let (sender, readings) = async_channel::unbounded();
        let reader = match Reader::start(sender) {
            Ok(reader) => reader,
            Err(error) => {
                log::error!("failed to start the taskbar thread: {error}");
                return None;
            }
        };
        let receiving = cx.spawn(async move |this, cx| {
            while let Ok(reading) = readings.recv().await {
                if this.update(cx, |this, cx| this.take(reading, cx)).is_err() {
                    return;
                }
            }
        });
        Some((reader, receiving))
    }

    fn take(&mut self, reading: Option<Reading>, cx: &mut Context<Self>) {
        let taskbar = reading.as_ref().map(|reading| reading.taskbar);
        let of = |reading: Option<&Reading>| reading.map(|it| (it.rect, it.scale));
        let before = of(self.latest());
        let is_resized = before != of(reading.as_ref());
        self.reading = Some(reading);
        if let Some(open) = &self.open {
            if taskbar != Some(open.taskbar) {
                // If Explorer has crashed, the window is already gone, but gpui
                // does not know that.
                self.close(cx);
            } else if is_resized {
                self.fit(cx);
            }
        }
        self.arrange();
        self.attend(cx);
        cx.notify();
    }

    fn arrange(&mut self) {
        let reading = self.latest().filter(|reading| !is_vertical(reading));
        let place = reading.and_then(|reading| {
            place::place(
                size_of_rect(reading.rect).x,
                &reading.taken,
                self.look.taskbar_position,
                self.place,
                reading.scale,
            )
        });
        self.place = place;
        if let Some(place) = place {
            let before = mem::replace(&mut self.last_place, place);
            if !before.overlaps(place) {
                self.jumps += 1;
            }
        }
    }

    // The window.

    fn open(&mut self, taskbar: Handle, rect: RECT, cx: &mut Context<Self>) {
        self.is_opening = true;
        let embeds = self.refusing != Some(taskbar);
        cx.spawn(async move |this, cx| {
            let Some(lyrics) = this.upgrade() else {
                return;
            };
            let opened = open_window(&lyrics, (taskbar, rect), embeds, cx).await;
            lyrics.update(cx, |this, cx| {
                this.is_opening = false;
                match opened {
                    Ok(open) => {
                        if !open.is_child {
                            this.refusing = Some(taskbar);
                        }
                        this.open = Some(open);
                        if this.latest().is_some_and(|reading| reading.rect != rect) {
                            this.fit(cx);
                        }
                        this.attend(cx);
                    }
                    Err(error) => {
                        log::warn!("cannot open the taskbar lyrics: {error}");
                        if !taskbar.exists() {
                            this.read_again(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }

    /// Makes the window as large as the taskbar.
    fn fit(&self, cx: &App) {
        let (Some(open), Some(reading)) = (&self.open, self.latest()) else {
            return;
        };
        let (handle, is_child, rect) = (open.handle, open.is_child, reading.rect);
        later(cx, move || {
            if let Err(error) = cover(handle, is_child, rect) {
                log::warn!("failed to position the taskbar lyrics: {error}");
            }
        });
    }

    /// Limits the window to the part with the text, so that clicks beside it go
    /// to the taskbar.
    fn uncover(&mut self, start: i32, end: i32, cx: &App) {
        if let Some(reading) = self.latest().filter(|_| self.is_visible) {
            let region = RECT {
                left: start,
                top: 0,
                right: end,
                bottom: size_of_rect(reading.rect).y,
            };
            self.set_region(region, cx);
        }
    }

    fn set_region(&mut self, region: RECT, cx: &App) {
        if let Some(open) = &self.open
            && mem::replace(&mut self.region, region) != region
        {
            let handle = open.handle;
            later(cx, move || super::uncover(handle, Some(region)));
        }
    }

    fn conceal(&mut self, cx: &mut Context<Self>) {
        self.is_visible = false;
        self.hiding = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(motion::paced(GONE)).await;
            let _ = this.update(cx, |this, cx| {
                if this.is_on() {
                    this.set_region(RECT::default(), cx);
                } else {
                    this.close(cx);
                }
            });
        });
        cx.notify();
    }

    fn close(&mut self, cx: &App) {
        if let Some(open) = self.open.take() {
            cx.spawn(async move |cx| {
                let _ = open
                    .window
                    .update(cx, |_, window, _| window.remove_window());
            })
            .detach();
        }
        self.forget_window();
    }

    fn forget_window(&mut self) {
        self.open = None;
        self.region = RECT::default();
        self.is_visible = false;
    }

    #[cfg(feature = "devtools")]
    pub fn report(&self) -> String {
        let open = self.open.as_ref();
        format!(
            "taskbar reads={} open={} child={} visible={} refusing={} real={:?} place={:?} \
             region={:?} trouble={:?} reading={:?}",
            self.reader.is_some(),
            open.is_some(),
            open.is_some_and(|open| open.handle.is_child_of(open.taskbar)),
            self.is_visible,
            self.refusing.is_some(),
            open.map(|open| open.handle.rect()),
            self.place,
            self.region,
            self.trouble(),
            self.reading,
        )
    }
}

fn is_vertical(reading: &Reading) -> bool {
    let size = size_of_rect(reading.rect);
    size.y > size.x
}

/// Places the window over the whole taskbar, which has this rectangle.
fn cover(window: Handle, is_child: bool, rect: RECT) -> windows::core::Result<()> {
    let at = if is_child {
        POINT::default()
    } else {
        POINT {
            x: rect.left,
            y: rect.top,
        }
    };
    window.place(at, size_of_rect(rect))
}

/// Opens the window with an empty region, so that nothing is visible yet.
async fn open_window(
    lyrics: &Entity<TaskbarLyrics>,
    (taskbar, rect): (Handle, RECT),
    embeds: bool,
    cx: &mut AsyncApp,
) -> Result<Open, Box<dyn std::error::Error>> {
    let lyrics = lyrics.clone();
    let window = cx.update(|cx| {
        cx.open_window(popup(size(px(480.), px(48.))), move |window, cx| {
            seams::name_window("taskbar-lyrics", window, cx);
            cx.new(|cx| TaskbarView::new(&lyrics, window, cx))
        })
    });
    let window = window.await?;
    let handle = window.update(cx, |_, window, _| Handle::of(window))?;
    let handle = handle.ok_or("the window has no handle")?;
    let prepare = || -> Result<bool, Box<dyn std::error::Error>> {
        handle.remove_frame()?;
        handle.refuse_focus()?;
        handle.set_region(Some(RECT::default()))?;
        let is_child = embeds && handle.embed_into(taskbar);
        if !taskbar.exists() {
            return Err("the taskbar is gone".into());
        }
        cover(handle, is_child, rect)?;
        Ok(is_child)
    };
    let is_child = match prepare() {
        Ok(is_child) => is_child,
        Err(error) => {
            window.update(cx, |_, window, _| window.remove_window())?;
            return Err(error);
        }
    };
    if embeds && !is_child {
        log::warn!("the taskbar does not accept the lyrics, showing them on top of it");
    }
    handle.show(false);
    Ok(Open {
        window: window.into(),
        handle,
        taskbar,
        is_child,
    })
}
