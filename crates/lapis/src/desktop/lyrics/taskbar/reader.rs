//! Reads where the taskbar is and which parts of it are in use. All of this
//! waits for Explorer, so it runs on its own thread.

use std::{
    io,
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{POINT, RECT},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation8, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationCondition,
                TreeScope_Descendants, UIA_BoundingRectanglePropertyId, UIA_ButtonControlTypeId,
                UIA_ControlTypePropertyId, UIA_EditControlTypeId,
            },
            WindowsAndMessaging::{
                FindWindowExW, FindWindowW, GET_WINDOW_CMD, GW_CHILD, GW_HWNDNEXT, GW_HWNDPREV,
                GetWindow,
            },
        },
    },
    core::{PCWSTR, Result, w},
};

use super::place::Span;
use crate::desktop::{
    geometry::{contains, size_of_rect},
    window::{Handle, screen},
};

/// How often to look for new and removed buttons. One query takes Explorer
/// about 10 ms.
const LOOK: Duration = Duration::from_secs(2);
/// How often to check the taskbar itself while it is out of sight, to notice when
/// it comes back, and while the lyrics are in a window of their own, which does
/// not move along with it.
const FOLLOW: Duration = Duration::from_millis(250);
/// How long to wait for an Explorer that does not respond, in milliseconds.
const PATIENCE: u32 = 2_000;
/// How many queries for the buttons may fail in a row before the last known ones
/// are no longer used. They fail if a button disappears at the same time.
const FAILURES: u32 = 5;
/// The list of windows may change while it is read, so do not follow it forever.
const MOST_WINDOWS: usize = 1_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub taskbar: Handle,
    /// On the desktop, in physical pixels.
    pub rect: RECT,
    pub scale: f32,
    /// The parts that are in use, from the left edge of the taskbar. They may
    /// overlap.
    pub taken: Vec<Span>,
    /// The taskbar is out of sight, because it hides automatically or a program
    /// runs in full screen. The buttons are not updated in the meantime.
    pub is_away: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    /// Read again now and report the result even if it is the same.
    Look,
    /// Keep this window above the taskbar. The flag is set if it is a child of
    /// the taskbar.
    Raise(Handle, bool),
}

/// Reports changes of the taskbar until it is dropped.
pub struct Reader(mpsc::Sender<Ask>);

impl Reader {
    /// Sends `None` while there is no taskbar.
    pub fn start(readings: async_channel::Sender<Option<Reading>>) -> io::Result<Self> {
        let (asks, asked) = mpsc::channel();
        thread::Builder::new()
            .name("lapis taskbar".into())
            .spawn(move || run(&asked, &readings))?;
        Ok(Self(asks))
    }

    pub fn look(&self) {
        // The thread only ends early if nobody receives the readings.
        let _ = self.0.send(Ask::Look);
    }

    pub fn raise(&self, window: Handle, is_child: bool) {
        let _ = self.0.send(Ask::Raise(window, is_child));
    }
}

fn run(asked: &mpsc::Receiver<Ask>, readings: &async_channel::Sender<Option<Reading>>) {
    let buttons = Buttons::new();
    if let Err(error) = &buttons {
        log::warn!("cannot read the taskbar buttons: {error}");
    }
    let mut taskbar = Taskbar {
        buttons: buttons.ok(),
        found: None,
    };
    let mut raised = None;
    let mut last = None;
    loop {
        let reading = taskbar.read();
        if last.as_ref() != Some(&reading) {
            if readings.send_blocking(reading.clone()).is_err() {
                return;
            }
            last = Some(reading);
        }
        if let (Some((window, is_child)), Some(Some(reading))) = (raised, &last)
            && !reading.is_away
            && is_below(window, reading.taskbar, is_child)
        {
            window.raise_later(is_child);
        }
        let is_apart = matches!(raised, Some((_, false)));
        let is_away = matches!(&last, Some(Some(reading)) if reading.is_away);
        match asked.recv_timeout(if is_apart || is_away { FOLLOW } else { LOOK }) {
            Ok(Ask::Look) => {
                last = None;
                taskbar.found = None;
            }
            Ok(Ask::Raise(window, is_child)) => raised = Some((window, is_child)),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn child(of: Handle, class: PCWSTR) -> Option<Handle> {
    let child = unsafe { FindWindowExW(Some(of.hwnd()), None, class, None) };
    child.ok().map(Handle::foreign)
}

/// The window next to `from`, and those after it in the same direction.
fn windows(
    from: Handle,
    first: GET_WINDOW_CMD,
    next: GET_WINDOW_CMD,
) -> impl Iterator<Item = Handle> {
    let step = |from: Handle, way| {
        let window = unsafe { GetWindow(from.hwnd(), way) };
        window.ok().map(Handle::foreign)
    };
    std::iter::successors(step(from, first), move |last| step(*last, next)).take(MOST_WINDOWS)
}

/// Whether something of the taskbar is above the window with the lyrics.
fn is_below(window: Handle, taskbar: Handle, is_child: bool) -> bool {
    let mut above = windows(window, GW_HWNDPREV, GW_HWNDPREV);
    if is_child {
        let explorer = taskbar.owner().1;
        above.any(|other| other.is_shown() && other.owner().1 == explorer)
    } else {
        above.any(|other| other == taskbar)
    }
}

/// The windows on the taskbar that take up space: the notification area, and
/// what other programs have put there. The other windows of Explorer do not
/// match what is visible.
fn parts(taskbar: Handle) -> impl Iterator<Item = Handle> {
    let known = [taskbar.owner().1, std::process::id()];
    let notifications = child(taskbar, w!("TrayNotifyWnd"));
    windows(taskbar, GW_CHILD, GW_HWNDNEXT).filter(move |window| {
        let is_foreign = !known.contains(&window.owner().1);
        window.is_shown() && (is_foreign || Some(*window) == notifications)
    })
}

/// Whether the taskbar hides automatically or a program in full screen covers it.
fn is_out_of_sight(taskbar: Handle, rect: RECT) -> bool {
    // Only a thin line of a hidden taskbar is still on the screen.
    let middle = POINT {
        x: (rect.left + rect.right) / 2,
        y: (rect.top + rect.bottom) / 2,
    };
    !taskbar.is_shown() || !contains(screen(middle), middle) || taskbar.is_behind_full_screen()
}

struct Taskbar {
    buttons: Option<Buttons>,
    found: Option<Found>,
}

/// The result of the last query for the buttons.
struct Found {
    at: Instant,
    /// The taskbar, its left edge and its size at that time. It may have moved up
    /// or down since, which does not matter for the buttons.
    on: (Handle, i32, POINT),
    /// `None` if they are not known.
    buttons: Option<Vec<RECT>>,
    /// The number of queries that failed since `buttons` were found.
    failures: u32,
}

impl Taskbar {
    fn read(&mut self) -> Option<Reading> {
        let taskbar = unsafe { FindWindowW(w!("Shell_TrayWnd"), None) };
        let taskbar = Handle::foreign(taskbar.ok()?);
        let rect = taskbar.rect();
        let is_away = is_out_of_sight(taskbar, rect);
        let buttons = if is_away {
            self.found.as_ref().and_then(|found| found.buttons.clone())
        } else {
            self.buttons_on(taskbar, rect)
        };
        let width = size_of_rect(rect).x;
        let buttons = buttons.unwrap_or_else(|| {
            // The buttons may be anywhere, but rarely extend this far.
            vec![RECT {
                right: rect.left + width * 2 / 3,
                ..rect
            }]
        });
        let taken = buttons
            .into_iter()
            .chain(parts(taskbar).map(Handle::rect))
            .map(|part| Span {
                start: (part.left - rect.left).max(0),
                end: (part.right - rect.left).min(width),
            })
            .filter(|span| span.length() > 0)
            .collect();
        Some(Reading {
            taskbar,
            rect,
            scale: taskbar.scale(),
            taken,
            is_away,
        })
    }

    /// The rectangles of the buttons, or `None` if they are not known. Only looks
    /// for them if the last result is too old.
    fn buttons_on(&mut self, taskbar: Handle, rect: RECT) -> Option<Vec<RECT>> {
        let on = (taskbar, rect.left, size_of_rect(rect));
        let last = self.found.take().filter(|found| found.on == on);
        let found = match last {
            Some(found) if found.at.elapsed() < LOOK => found,
            last => match (self.query(taskbar), last) {
                (None, Some(last)) if last.failures < FAILURES => Found {
                    at: Instant::now(),
                    failures: last.failures + 1,
                    ..last
                },
                (buttons, _) => Found {
                    at: Instant::now(),
                    on,
                    buttons,
                    failures: 0,
                },
            },
        };
        self.found.insert(found).buttons.clone()
    }

    /// `None` if they cannot be read, for example because the taskbar has only
    /// just been created or is not the one of Windows 11.
    fn query(&self, taskbar: Handle) -> Option<Vec<RECT>> {
        // The query must not start at the taskbar itself: that would include the
        // lyrics, whose window would then have to answer it.
        let content = w!("Windows.UI.Composition.DesktopWindowContentBridge");
        let content = child(taskbar, content)?;
        match self.buttons.as_ref()?.on(content) {
            Ok(buttons) => (!buttons.is_empty()).then_some(buttons),
            Err(error) => {
                log::info!("cannot read the taskbar buttons: {error}");
                None
            }
        }
    }
}

/// Finds the buttons of the taskbar. They are not windows, only UI Automation
/// knows where they are.
struct Buttons {
    automation: IUIAutomation2,
    condition: IUIAutomationCondition,
    cached: IUIAutomationCacheRequest,
    /// Dropped last.
    _com: Com,
}

impl Buttons {
    fn new() -> Result<Self> {
        let com = Com::new()?;
        unsafe {
            let automation: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
            automation.SetConnectionTimeout(PATIENCE)?;
            automation.SetTransactionTimeout(PATIENCE)?;
            let kind = |id| {
                automation.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(id))
            };
            // The search box may be a text field.
            let condition = automation.CreateOrCondition(
                &kind(UIA_ButtonControlTypeId.0)?,
                &kind(UIA_EditControlTypeId.0)?,
            )?;
            // Without a cache, every rectangle would be a request to Explorer.
            let cached = automation.CreateCacheRequest()?;
            cached.AddProperty(UIA_BoundingRectanglePropertyId)?;
            Ok(Self {
                automation,
                condition,
                cached,
                _com: com,
            })
        }
    }

    fn on(&self, content: Handle) -> Result<Vec<RECT>> {
        unsafe {
            let content = self.automation.ElementFromHandle(content.hwnd())?;
            let buttons =
                content.FindAllBuildCache(TreeScope_Descendants, &self.condition, &self.cached)?;
            (0..buttons.Length()?)
                .map(|index| buttons.GetElement(index)?.CachedBoundingRectangle())
                .collect()
        }
    }
}

/// COM on this thread.
struct Com;

impl Com {
    fn new() -> Result<Self> {
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}
