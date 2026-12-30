//! The notification area icon, and other events that Windows only sends to a
//! window. That window is hidden and independent of the main window, so this
//! works while the main window is closed.

use std::{
    cell::{Cell, RefCell},
    mem::ManuallyDrop,
};

use async_channel::Sender;
use lapis_store::settings::Action;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_NOSOUND, NIM_ADD,
                NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4,
                NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA,
                GetWindowLongPtrW, RegisterClassW, RegisterWindowMessageW, SPI_SETWORKAREA,
                SetForegroundWindow, SetWindowLongPtrW, WINDOW_EX_STYLE, WM_APP, WM_CONTEXTMENU,
                WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_HOTKEY, WM_NCCREATE,
                WM_QUERYENDSESSION, WM_SETTINGCHANGE, WNDCLASSW, WS_POPUP,
            },
        },
    },
    core::{Result, w},
};

use super::{Event, icon::Icon};

const TRAY: u32 = WM_APP + 1;
/// `NIN_KEYSELECT`, which the crate does not define: Enter or Space on the icon.
const KEY_SELECT: u32 = NIN_SELECT | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    TrayPressed,
    /// The context menu was requested.
    TrayMenu,
    /// The taskbar may have switched between light and dark.
    Look,
    /// A global shortcut was pressed.
    Hotkey(Action),
    /// The monitors or the work area have changed.
    Screens,
    /// There is a new taskbar, because Explorer has restarted, or the scale of
    /// the taskbar has changed.
    Taskbar,
}

pub struct SystemWindow {
    hwnd: HWND,
    state: ManuallyDrop<Box<State>>,
}

struct State {
    events: Sender<Event>,
    tray: RefCell<Option<(Icon, String)>>,
    /// Whether the system has accepted the icon.
    is_there: Cell<bool>,
    /// Whether the user is signing out or shutting down the computer.
    is_ending: Cell<bool>,
    /// Message ID that announces a new taskbar. Explorer has restarted and has
    /// lost the icon.
    taskbar_created: u32,
}

impl SystemWindow {
    pub fn new(events: Sender<Event>) -> Result<Self> {
        unsafe {
            let state = Box::new(State {
                events,
                tray: RefCell::new(None),
                is_there: Cell::new(false),
                is_ending: Cell::new(false),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            });
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: w!("lapis.system"),
                ..Default::default()
            };
            // Fails if the class is already registered, which is fine.
            RegisterClassW(&class);
            // Not a message-only window: those do not get `TaskbarCreated`.
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class.lpszClassName,
                w!("lapis"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.hInstance),
                Some(std::ptr::from_ref::<State>(&state).cast()),
            )?;
            Ok(Self {
                hwnd,
                state: ManuallyDrop::new(state),
            })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Adds or replaces the icon. If there is no taskbar yet, which can happen
    /// at sign-in, the icon is added when the taskbar appears.
    pub fn set_icon(&self, icon: Icon) -> Result<()> {
        // `old` has to live until the system has the new icon.
        let old = self.state.tray.take();
        let tip = old.as_ref().map_or("lapis", |(_, tip)| tip).to_owned();
        self.state.tray.replace(Some((icon, tip)));
        self.state.show(self.hwnd)
    }

    /// Sets the tooltip.
    pub fn set_tip(&self, tip: &str) -> Result<()> {
        if let Some((_, old)) = &mut *self.state.tray.borrow_mut() {
            *old = tip.to_owned();
        }
        self.state.show(self.hwnd)
    }

    pub fn has_icon(&self) -> bool {
        self.state.is_there.get()
    }

    pub fn is_session_ending(&self) -> bool {
        self.state.is_ending.get()
    }

    /// Shows a silent notification from the icon.
    pub fn say(&self, title: &str, text: &str) -> Result<()> {
        let tray = self.state.tray.borrow();
        let Some((icon, tip)) = &*tray else {
            return Ok(());
        };
        let mut data = tray_data(self.hwnd, icon, tip);
        data.uFlags |= NIF_INFO;
        data.dwInfoFlags = NIIF_NOSOUND;
        copy_text(&mut data.szInfoTitle, title);
        copy_text(&mut data.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &data).ok() }
    }

    /// Bounds of the icon. If it is in the overflow area, those of the button
    /// that opens the area.
    pub fn tray_rect(&self) -> Result<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconGetRect(&id) }
    }

    /// Lets the menu window take the focus. Windows only allows that to the
    /// program that received the click, which went to this window.
    pub fn allow_menu(&self) {
        _ = unsafe { SetForegroundWindow(self.hwnd) };
    }
}

impl Drop for SystemWindow {
    fn drop(&mut self) {
        unsafe {
            if let Some((icon, tip)) = &*self.state.tray.borrow() {
                _ = Shell_NotifyIconW(NIM_DELETE, &tray_data(self.hwnd, icon, tip));
            }
            _ = DestroyWindow(self.hwnd);
            // The window no longer points to the state.
            ManuallyDrop::drop(&mut self.state);
        }
    }
}

fn tray_data(hwnd: HWND, icon: &Icon, tip: &str) -> NOTIFYICONDATAW {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: TRAY,
        hIcon: icon.handle(),
        ..Default::default()
    };
    data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    copy_text(&mut data.szTip, tip);
    data
}

/// Copies a text into a fixed buffer and cuts it at a character if too long.
pub(crate) fn copy_text(buffer: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        // The last unit stays zero as the terminator.
        if at + c.len_utf16() >= buffer.len() {
            break;
        }
        at += c.encode_utf16(&mut buffer[at..]).len();
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        if message == WM_NCCREATE {
            let create = &*(lparam.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const State;
        if let Some(state) = state.as_ref()
            && state.handle(hwnd, message, wparam, lparam)
        {
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, message, wparam, lparam)
    }
}

impl State {
    fn show(&self, hwnd: HWND) -> Result<()> {
        let tray = self.tray.borrow();
        let Some((icon, tip)) = &*tray else {
            return Ok(());
        };
        let data = tray_data(hwnd, icon, tip);
        let tell = |message| unsafe { Shell_NotifyIconW(message, &data).ok() };
        if self.is_there.get() {
            tell(NIM_MODIFY)?;
        } else {
            // A busy system may report a failure although it added the icon.
            tell(NIM_ADD).or_else(|error| tell(NIM_MODIFY).map_err(|_| error))?;
            self.is_there.set(true);
        }
        tell(NIM_SETVERSION)
    }

    fn handle(&self, hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let low = |value: usize| (value & 0xffff) as u16;
        let event = match message {
            // Sent to all windows before `WM_ENDSESSION`. gpui may exit the process
            // before `WM_ENDSESSION` gets here.
            WM_QUERYENDSESSION => {
                self.is_ending.set(true);
                return false;
            }
            // Zero if the shutdown was canceled.
            WM_ENDSESSION => {
                self.is_ending.set(wparam.0 != 0);
                return false;
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => SystemEvent::Screens,
            WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => SystemEvent::Screens,
            WM_SETTINGCHANGE => SystemEvent::Look,
            WM_HOTKEY => match Action::ALL.get(wparam.0) {
                Some(action) => SystemEvent::Hotkey(*action),
                None => return true,
            },
            TRAY => match u32::from(low(lparam.0 as usize)) {
                NIN_SELECT | KEY_SELECT => SystemEvent::TrayPressed,
                WM_CONTEXTMENU => SystemEvent::TrayMenu,
                _ => return true,
            },
            _ if message == self.taskbar_created => {
                self.is_there.set(false);
                if let Err(error) = self.show(hwnd) {
                    log::warn!("cannot add the icon to the new taskbar: {error}");
                }
                SystemEvent::Taskbar
            }
            _ => return false,
        };
        // The receiver is dropped only when the program exits.
        _ = self.events.try_send(Event::System(event));
        true
    }
}

/// The position for a menu of the given size: above the icon with a gap, within
/// the work area, or below the icon if the taskbar is at the top.
pub fn menu_place(icon: RECT, size: POINT, gap: i32, work: RECT) -> POINT {
    let x = (icon.left + icon.right - size.x) / 2;
    let above = icon.top.min(work.bottom) - gap - size.y;
    let y = if above >= work.top {
        above
    } else {
        icon.bottom.max(work.top) + gap
    };
    POINT {
        x: x.clamp(work.left, (work.right - size.x).max(work.left)),
        y: y.clamp(work.top, (work.bottom - size.y).max(work.top)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_end_of_the_session_is_known_until_it_is_called_off() {
        let state = State {
            events: async_channel::unbounded().0,
            tray: RefCell::new(None),
            is_there: Cell::new(false),
            is_ending: Cell::new(false),
            taskbar_created: 0,
        };
        let told = |message, wparam| {
            let is_answered = state.handle(HWND::default(), message, WPARAM(wparam), LPARAM(0));
            // Only the default answer lets the session end.
            assert!(!is_answered);
            state.is_ending.get()
        };
        assert!(told(WM_QUERYENDSESSION, 0));
        assert!(!told(WM_ENDSESSION, 0));
        assert!(told(WM_QUERYENDSESSION, 0));
        assert!(told(WM_ENDSESSION, 1));
    }

    #[test]
    fn long_tips_are_cut_between_characters() {
        let mut buffer = [0u16; 4];
        copy_text(&mut buffer, "ab\u{1f3b5}");
        assert_eq!(buffer, [97, 98, 0, 0]);
    }
}
