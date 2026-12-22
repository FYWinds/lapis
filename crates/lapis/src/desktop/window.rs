//! Showing, hiding and placing windows, where gpui has no way to.

use gpui::{App, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowRect, ICON_BIG, ICON_SMALL, IsIconic, SW_HIDE, SW_RESTORE,
        SW_SHOW, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
        SetWindowPos, ShowWindow, WM_SETICON,
    },
};
use windows::core::Result;

use super::icon::Icon;

/// A window of the system. The functions send it messages, which gpui answers:
/// call them only through [`later`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Handle(HWND);

/// Runs `f` once the `App` is not borrowed any more.
pub fn later(cx: &App, f: impl FnOnce() + 'static) {
    cx.foreground_executor().spawn(async move { f() }).detach();
}

impl Handle {
    pub fn of(window: &Window) -> Option<Self> {
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(Self(HWND(handle.hwnd.get() as *mut _))),
            _ => None,
        }
    }

    pub fn hwnd(self) -> HWND {
        self.0
    }

    /// What stands for it on the taskbar and between windows. The icons have
    /// to live as long as the window.
    pub fn set_icon(self, small: &Icon, large: &Icon) {
        for (which, icon) in [(ICON_SMALL, small), (ICON_BIG, large)] {
            let icon = LPARAM(icon.handle().0 as isize);
            unsafe { SendMessageW(self.0, WM_SETICON, Some(WPARAM(which as usize)), Some(icon)) };
        }
    }

    pub fn hide(self) {
        _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Brings it to the front, or only shows it.
    pub fn show(self, to_front: bool) {
        unsafe {
            let how = if IsIconic(self.0).as_bool() {
                SW_RESTORE
            } else if to_front {
                SW_SHOW
            } else {
                SW_SHOWNA
            };
            _ = ShowWindow(self.0, how);
            if to_front {
                _ = SetForegroundWindow(self.0);
            }
        }
    }

    /// Whether the user works with it.
    pub fn is_in_front(self) -> bool {
        unsafe { GetForegroundWindow() == self.0 }
    }

    #[cfg(feature = "devtools")]
    pub fn is_shown(self) -> bool {
        unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(self.0).as_bool() }
    }

    pub fn rect(self) -> RECT {
        let mut rect = RECT::default();
        // Fails only for a window that is gone, which covers nothing.
        _ = unsafe { GetWindowRect(self.0, &mut rect) };
        rect
    }

    /// In physical pixels.
    pub fn place(self, at: POINT, size: POINT) -> Result<()> {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe { SetWindowPos(self.0, None, at.x, at.y, size.x, size.y, flags) }
    }
}

/// The part of the screen at a point that the taskbar leaves free.
pub fn work_area(at: POINT) -> RECT {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // Fails only for a monitor that has just gone, which nothing is on.
    _ = unsafe { GetMonitorInfoW(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST), &mut info) };
    info.rcWork
}
