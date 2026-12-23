//! The icon in the notification area: what Windows reports to a window rather
//! than to a program. That window is hidden and lives as long as this, so it
//! works while the main one is not there.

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
                WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_NCCREATE, WM_SETTINGCHANGE,
                WNDCLASSW, WS_POPUP,
            },
        },
    },
    core::{Result, w},
};

use super::{Event, icon::Icon};

const TRAY: u32 = WM_APP + 1;
/// `NIN_KEYSELECT`, which the crate leaves out: Enter or Space on the icon.
const KEY_SELECT: u32 = NIN_SELECT | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemEvent {
    TrayPressed,
    /// The menu is wanted.
    TrayMenu,
    /// The taskbar may have become light or dark.
    Look,
    /// One of the shortcuts that work everywhere.
    Hotkey(Action),
    /// A screen, or the part of it that the taskbar leaves, is another one now.
    Screens,
}

pub struct SystemWindow {
    hwnd: HWND,
    state: ManuallyDrop<Box<State>>,
}

struct State {
    events: Sender<Event>,
    tray: RefCell<Option<(Icon, String)>>,
    /// Whether the system has taken that.
    is_there: Cell<bool>,
    /// Explorer has started again and has forgotten the icon.
    taskbar_created: u32,
}

impl SystemWindow {
    pub fn new(events: Sender<Event>) -> Result<Self> {
        unsafe {
            let state = Box::new(State {
                events,
                tray: RefCell::new(None),
                is_there: Cell::new(false),
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            });
            let class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: w!("lapis.system"),
                ..Default::default()
            };
            // Fails when this is the second window of the class, which is fine.
            RegisterClassW(&class);
            // Not a message-only window: those miss `TaskbarCreated`.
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

    /// Puts the icon into the tray, or changes it. Where there is no tray yet,
    /// as may be while the user signs in, it comes with that.
    pub fn set_icon(&self, icon: Icon) -> Result<()> {
        // Kept until the system has the new one.
        let old = self.state.tray.take();
        let tip = old.as_ref().map_or("lapis", |(_, tip)| tip).to_owned();
        self.state.tray.replace(Some((icon, tip)));
        self.state.show(self.hwnd)
    }

    /// What is said when the pointer rests on it.
    pub fn set_tip(&self, tip: &str) -> Result<()> {
        if let Some((_, old)) = &mut *self.state.tray.borrow_mut() {
            *old = tip.to_owned();
        }
        self.state.show(self.hwnd)
    }

    pub fn has_icon(&self) -> bool {
        self.state.is_there.get()
    }

    /// Lets the system say something beside the icon, without a sound.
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

    /// Where the icon is. For an icon in the overflow this is the button that
    /// opens it.
    pub fn tray_rect(&self) -> Result<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconGetRect(&id) }
    }

    /// Lets the menu window take the focus: only the program the click went to
    /// may, and that is this window's.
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
            // Only now does nothing point to it.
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

/// Fills a fixed buffer, cutting the text between characters if it is too long.
pub(crate) fn copy_text(buffer: &mut [u16], text: &str) {
    let mut at = 0;
    for c in text.chars() {
        // The last unit stays zero.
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
            // A busy system may say it has not added an icon that it has.
            tell(NIM_ADD).or_else(|error| tell(NIM_MODIFY).map_err(|_| error))?;
            self.is_there.set(true);
        }
        tell(NIM_SETVERSION)
    }

    fn handle(&self, hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
        let low = |value: usize| (value & 0xffff) as u16;
        let event = match message {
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
                    log::warn!("the new taskbar does not take the icon: {error}");
                }
                return true;
            }
            _ => return false,
        };
        // The receiver is gone only while the program ends.
        _ = self.events.try_send(Event::System(event));
        true
    }
}

/// Where a menu of this size goes: above the icon with a gap, as far as the
/// work area allows, or below it when the taskbar is on top.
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
    fn the_menu_stays_in_the_work_area() {
        let size = POINT { x: 300, y: 400 };
        let work = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        };
        let icon = RECT {
            left: 1800,
            top: 1040,
            right: 1824,
            bottom: 1072,
        };
        assert_eq!(menu_place(icon, size, 9, work), POINT { x: 1620, y: 623 });
        let work = RECT {
            left: 0,
            top: 48,
            right: 1920,
            bottom: 1080,
        };
        let icon = RECT {
            left: 900,
            top: 8,
            right: 924,
            bottom: 40,
        };
        assert_eq!(menu_place(icon, size, 9, work), POINT { x: 762, y: 57 });
    }

    #[test]
    fn long_tips_are_cut_between_characters() {
        let mut buffer = [0u16; 4];
        copy_text(&mut buffer, "ab\u{1f3b5}");
        assert_eq!(buffer, [97, 98, 0, 0]);
    }
}
