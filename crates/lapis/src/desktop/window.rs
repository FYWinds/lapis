//! Shows, hides and places windows where gpui has no API for it, and sets up
//! windows that stay on top without ever taking the focus. gpui opens those as
//! `WindowKind::PopUp`: on top and not on the taskbar.

use gpui::{
    App, Bounds, Pixels, Point, Size, Window, WindowBackgroundAppearance, WindowBounds, WindowKind,
    WindowOptions, point, px,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Dwm::DwmFlush,
            Gdi::{
                CombineRgn, CreateRectRgn, CreateSolidBrush, DeleteObject, GetMonitorInfoW,
                HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
                MonitorFromWindow, RDW_INVALIDATE, RDW_UPDATENOW, RGN_OR, RedrawWindow,
                SetWindowRgn,
            },
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Ole::RevokeDragDrop,
            Threading::{AttachThreadInput, GetCurrentThreadId},
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Shell::{
                DefSubclassProc, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
                RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GA_PARENT, GCLP_HICON,
                GCLP_HICONSM, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetCursorPos,
                GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
                HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IsIconic, IsWindow,
                IsWindowVisible, LWA_ALPHA, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_RESTORE,
                SW_SHOW, SW_SHOWNA, SWP_ASYNCWINDOWPOS, SWP_FRAMECHANGED, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
                SendMessageW, SetClassLongPtrW, SetForegroundWindow, SetLayeredWindowAttributes,
                SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE,
                WM_DESTROY, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_SETICON, WNDCLASSW, WS_CAPTION,
                WS_CHILD, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOPARENTNOTIFY, WS_EX_TOOLWINDOW,
                WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{Error, Result, w},
};

use super::{
    geometry::{kept_within, size_of_rect},
    icon::Icon,
};
use crate::seams;

const SUBCLASS: usize = 0x6c70_0001;

/// A native window. The methods send it messages that gpui handles, so call
/// them only through [`later`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handle(HWND);

// SAFETY: this is an identifier that the system checks in every call, not a
// pointer that anything here dereferences.
unsafe impl Send for Handle {}

/// Options for a window that floats above others and is not on the taskbar. It
/// stays hidden until it has been positioned.
pub fn popup(size: Size<Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::new(Point::default(), size))),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        // Visible while the user works in another window, so do not limit its
        // frame rate.
        inactive_frame_interval: None,
        ..WindowOptions::default()
    }
}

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

    /// A window that does not belong to gpui.
    pub fn foreign(hwnd: HWND) -> Self {
        Self(hwnd)
    }

    pub fn hwnd(self) -> HWND {
        self.0
    }

    pub fn exists(self) -> bool {
        unsafe { IsWindow(Some(self.0)).as_bool() }
    }

    pub fn scale(self) -> f32 {
        // Zero if the window is gone.
        unsafe { GetDpiForWindow(self.0) }.max(96) as f32 / 96.
    }

    /// The IDs of the thread and the process that the window belongs to.
    pub fn owner(self) -> (u32, u32) {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(self.0, Some(&mut process)) };
        (thread, process)
    }

    /// Sets the icon for the taskbar and the window switcher, also for all
    /// other gpui windows: they share one class and have no icons of their own.
    /// The icons have to live until they are replaced.
    pub fn set_icon(self, small: &Icon, large: &Icon) {
        let ways = [
            (ICON_SMALL, GCLP_HICONSM, small),
            (ICON_BIG, GCLP_HICON, large),
        ];
        for (which, of_class, icon) in ways {
            let icon = icon.handle().0 as isize;
            let which = WPARAM(which as usize);
            unsafe {
                SetClassLongPtrW(self.0, of_class, icon);
                SendMessageW(self.0, WM_SETICON, Some(which), Some(LPARAM(icon)));
            }
        }
    }

    /// Whether it is on the desktop, even if other windows cover it.
    pub fn is_shown(self) -> bool {
        unsafe { IsWindowVisible(self.0).as_bool() && !IsIconic(self.0).as_bool() }
    }

    pub fn hide(self) {
        _ = unsafe { ShowWindow(self.0, SW_HIDE) };
    }

    /// Shows the window and brings it to the front if `to_front` is set.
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

    /// Moves the window above the others without giving it the focus. Windows
    /// does not let a background program do that directly.
    pub fn raise(self) {
        for on_top in [true, false] {
            _ = self.set_on_top(on_top);
        }
    }

    /// Whether it is the foreground window.
    pub fn is_in_front(self) -> bool {
        unsafe { GetForegroundWindow() == self.0 }
    }

    /// Converts a point in the window to desktop coordinates. Input is handled
    /// immediately, before the window can have moved. The window must not have
    /// a frame.
    pub fn on_desktop(self, at: Point<Pixels>, scale: f32) -> POINT {
        let RECT { left, top, .. } = self.rect();
        POINT {
            x: left + (at.x.as_f32() * scale).round() as i32,
            y: top + (at.y.as_f32() * scale).round() as i32,
        }
    }

    /// Converts desktop coordinates to a point in the window.
    pub fn in_window(self, at: POINT, scale: f32) -> Point<Pixels> {
        let RECT { left, top, .. } = self.rect();
        let logical = |length: i32| px(length as f32 / scale);
        point(logical(at.x - left), logical(at.y - top))
    }

    pub fn rect(self) -> RECT {
        let mut rect = RECT::default();
        // Fails only if the window is gone. An empty rectangle is fine then.
        _ = unsafe { GetWindowRect(self.0, &mut rect) };
        rect
    }

    /// `at` and `size` are in physical pixels.
    pub fn place(self, at: POINT, size: POINT) -> Result<()> {
        let flags = SWP_NOZORDER | SWP_NOACTIVATE;
        unsafe { SetWindowPos(self.0, None, at.x, at.y, size.x, size.y, flags) }
    }

    /// Redraws the window and then places it. Both appear in the same frame if
    /// drawing takes less than one.
    pub fn place_drawn(self, at: POINT, size: POINT) -> Result<()> {
        unsafe {
            // If this fails, there is only less time left in the frame.
            let _ = DwmFlush();
            let _ = RedrawWindow(Some(self.0), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
        }
        self.place(at, size)
    }

    /// Keeps clicks from focusing the window. The style alone is not enough:
    /// gpui answers `WM_MOUSEACTIVATE` with `MA_ACTIVATE`.
    pub fn never_activate(self) -> Result<()> {
        self.make_layered()?;
        self.refuse_focus()
    }

    /// Like [`Self::never_activate`], for windows that are never click-through.
    pub fn refuse_focus(self) -> Result<()> {
        self.change_style(WS_EX_NOACTIVATE, true);
        unsafe { SetWindowSubclass(self.0, Some(quiet_proc), SUBCLASS, 0).ok() }
    }

    /// Makes a hidden popup a child of a window that may belong to another
    /// program. Returns whether that worked; otherwise it stays a popup.
    pub fn embed_into(self, parent: Self) -> bool {
        unsafe {
            // A child cannot be on top of all windows.
            _ = self.set_on_top(false);
            self.set_popup(false);
            self.change_style(WS_EX_NOPARENTNOTIFY, true);
            // The result of the call is not reliable, so check the parent.
            _ = SetParent(self.0, Some(parent.0));
            if !self.is_child_of(parent) {
                _ = SetParent(self.0, None);
                self.set_popup(true);
                _ = self.set_on_top(true);
                return false;
            }
            // The system now processes the input of both threads together, so
            // that each of them blocks the other when it does not respond.
            // Neither of them needs that.
            let detached = AttachThreadInput(GetCurrentThreadId(), parent.owner().0, false);
            if let Err(error) = detached.ok() {
                log::warn!("cannot separate the input from that of the parent window: {error}");
            }
        }
        self.raise_later(true);
        true
    }

    pub fn is_child_of(self, parent: Self) -> bool {
        unsafe { GetAncestor(self.0, GA_PARENT) == parent.0 }
    }

    fn set_popup(self, is_popup: bool) {
        let (on, off) = if is_popup {
            (WS_POPUP, WS_CHILD)
        } else {
            (WS_CHILD, WS_POPUP)
        };
        unsafe {
            let old = GetWindowLongPtrW(self.0, GWL_STYLE);
            let new = old & !(off.0 as isize) | on.0 as isize;
            SetWindowLongPtrW(self.0, GWL_STYLE, new);
        }
    }

    /// Moves the window above its siblings, or above all other windows if it is
    /// not a child. Returns immediately, so it can be called on any thread.
    pub fn raise_later(self, is_child: bool) {
        let after = if is_child { HWND_TOP } else { HWND_TOPMOST };
        let flags =
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
        // Fails only if the window is gone.
        _ = unsafe { SetWindowPos(self.0, Some(after), 0, 0, 0, 0, flags) };
    }

    /// Removes the frame of gpui's popups. The system draws a shadow and a line
    /// along the top for it, even if the window is transparent.
    /// Afterwards gpui's own `bounds` and `resize` are off by the frame until
    /// the scale changes. Use [`Self::rect`] and [`Self::place`] instead.
    pub fn remove_frame(self) -> Result<()> {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        unsafe {
            let old = GetWindowLongPtrW(self.0, GWL_STYLE);
            let bare = old & !(WS_CAPTION.0 as isize) | WS_POPUP.0 as isize;
            SetWindowLongPtrW(self.0, GWL_STYLE, bare);
            SetWindowPos(self.0, None, 0, 0, 0, 0, flags)
        }
    }

    /// Makes this a layered window, which [`Self::set_click_through`] requires.
    pub fn make_layered(self) -> Result<()> {
        self.change_style(WS_EX_LAYERED, true);
        // A layered window is invisible until its opacity is set.
        unsafe { SetLayeredWindowAttributes(self.0, COLORREF(0), 255, LWA_ALPHA) }
    }

    /// Whether clicks go through to the window below. Requires a layered
    /// window, so call [`Self::never_activate`] first.
    pub fn set_click_through(self, through: bool) {
        self.change_style(WS_EX_TRANSPARENT, through);
    }

    fn change_style(self, style: WINDOW_EX_STYLE, on: bool) {
        let style = style.0 as isize;
        unsafe {
            let old = GetWindowLongPtrW(self.0, GWL_EXSTYLE);
            let new = if on { old | style } else { old & !style };
            SetWindowLongPtrW(self.0, GWL_EXSTYLE, new);
        }
    }

    /// Puts the window above all others, or back among them.
    pub fn set_on_top(self, on_top: bool) -> Result<()> {
        let after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        unsafe { SetWindowPos(self.0, Some(after), 0, 0, 0, 0, flags) }
    }

    /// Limits the window to a part of itself, both on screen and for the
    /// pointer. `None` removes the limit. In physical pixels from the top left
    /// corner. Unlike resizing, this never shows a half-drawn frame.
    ///
    /// To put a window out of sight for a while, give it an empty region,
    /// `RECT::default()`, instead of hiding it. gpui requests a repaint when
    /// the size changes, and Windows repeats that request endlessly for a
    /// hidden window, which blocks all other windows.
    pub fn set_region(self, part: Option<RECT>) -> Result<()> {
        unsafe {
            let region = part.map(|it| CreateRectRgn(it.left, it.top, it.right, it.bottom));
            // The window owns the region now, unless this fails.
            if SetWindowRgn(self.0, region, false) == 0 {
                let error = Error::from_thread();
                if let Some(region) = region {
                    _ = DeleteObject(region.into());
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Like [`Self::set_region`], with several separate parts.
    pub fn set_parts(self, parts: &[RECT]) -> Result<()> {
        unsafe {
            let all = CreateRectRgn(0, 0, 0, 0);
            for part in parts {
                let part = CreateRectRgn(part.left, part.top, part.right, part.bottom);
                CombineRgn(Some(all), Some(all), Some(part), RGN_OR);
                _ = DeleteObject(part.into());
            }
            // The window owns the region now, unless this fails.
            if SetWindowRgn(self.0, Some(all), false) == 0 {
                let error = Error::from_thread();
                _ = DeleteObject(all.into());
                return Err(error);
            }
        }
        Ok(())
    }

    /// Whether a full-screen program, such as a video, a presentation or a
    /// game, covers the monitor of this window.
    pub fn is_behind_full_screen(self) -> bool {
        unsafe {
            let monitor = MonitorFromWindow(self.0, MONITOR_DEFAULTTONEAREST);
            let front = GetForegroundWindow();
            if front.is_invalid()
                || front == self.0
                || MonitorFromWindow(front, MONITOR_DEFAULTTONEAREST) != monitor
            {
                return false;
            }
            // The bounds alone are not enough: the desktop and maximized
            // windows fill the monitor as well.
            let is_busy = SHQueryUserNotificationState().is_ok_and(|state| {
                state == QUNS_BUSY
                    || state == QUNS_RUNNING_D3D_FULL_SCREEN
                    || state == QUNS_PRESENTATION_MODE
            });
            let (front, whole) = (Self(front).rect(), monitor_info(monitor).rcMonitor);
            is_busy
                && front.left <= whole.left
                && front.top <= whole.top
                && front.right >= whole.right
                && front.bottom >= whole.bottom
        }
    }
}

unsafe extern "system" fn quiet_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            // gpui only does this when it closes the window itself, not when the
            // window is destroyed along with its parent. That would leak it.
            WM_DESTROY => _ = RevokeDragDrop(hwnd),
            WM_NCDESTROY => {
                _ = RemoveWindowSubclass(hwnd, Some(quiet_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

/// The work area of the monitor at a point, or of the nearest monitor.
pub fn work_area(at: POINT) -> RECT {
    unsafe { monitor_info(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)) }.rcWork
}

/// The bounds of the monitor at a point, or of the nearest monitor.
pub fn screen(at: POINT) -> RECT {
    unsafe { monitor_info(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)) }.rcMonitor
}

unsafe fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // Fails only if the monitor was just removed, with no window left on it.
    _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info
}

/// The pointer position on the desktop.
pub fn cursor() -> POINT {
    if let Some((x, y)) = seams::cursor() {
        return POINT { x, y };
    }
    let mut at = POINT::default();
    // Fails on the secure desktop, where the position does not matter.
    _ = unsafe { GetCursorPos(&mut at) };
    at
}

/// How far the pointer has to move before a drag starts.
const SLACK: f32 = 3.;
/// Windows snap to this distance from the edges of the work area. They snap
/// when they come within `NEAR` of that, or of the horizontal center.
const EDGE: f32 = 12.;
const NEAR: f32 = 9.;

/// A window, or its visible part, being moved or resized with the mouse. The
/// system's own dragging by a caption does not work for a window that is never
/// activated and is resized by its edges.
pub struct Drag {
    start: RECT,
    from: POINT,
    /// Whether the pointer has moved far enough to start the drag.
    moves: bool,
}

/// The result of a drag.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dragged {
    pub rect: RECT,
    /// Whether it is snapped to the center of the screen, which shows a
    /// [`Guide`].
    pub is_centered: bool,
}

impl Drag {
    /// Starts a drag of `rect` with the pointer at `at` on the desktop.
    pub fn begin(rect: RECT, at: POINT) -> Self {
        Self {
            start: rect,
            from: at,
            moves: false,
        }
    }

    /// Whether this is a drag and not just a click.
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// The initial bounds and how far the pointer has moved since. `None` until
    /// the drag has started.
    pub fn way(&mut self, at: POINT, scale: f32) -> Option<(RECT, POINT)> {
        let way = POINT {
            x: at.x - self.from.x,
            y: at.y - self.from.y,
        };
        self.moves |= (way.x as f32).hypot(way.y as f32) >= SLACK * scale;
        self.moves.then_some((self.start, way))
    }

    /// The new bounds for the pointer position `at`. `now` is the current
    /// bounds, and `scale` the scale factor of the window.
    pub fn follow(&mut self, now: RECT, at: POINT, scale: f32) -> Option<Dragged> {
        if size_of_rect(now) != size_of_rect(self.start) {
            // The size changes on a monitor with a different scale.
            (self.start, self.from) = (now, at);
        }
        let (start, way) = self.way(at, scale)?;
        Some(dragged(start, way, work_area(at), scale))
    }
}

fn dragged(start: RECT, way: POINT, work: RECT, scale: f32) -> Dragged {
    let [edge, near] = [EDGE, NEAR].map(|it| (it * scale).round() as i32);
    // The offset to the nearby snap position, or 0.
    let held = |low: i32, high: i32, min: i32, max: i32| {
        [min + edge - low, max - edge - high]
            .into_iter()
            .find(|by| by.abs() < near)
            .unwrap_or(0)
    };
    let size = size_of_rect(start);
    let (left, top) = (start.left + way.x, start.top + way.y);
    let to_middle = (work.left + work.right - size.x) / 2 - left;
    let is_centered = to_middle.abs() < near;
    let left = left
        + if is_centered {
            to_middle
        } else {
            held(left, left + size.x, work.left, work.right)
        };
    let top = top + held(top, top + size.y, work.top, work.bottom);
    let rect = RECT {
        left,
        top,
        right: left + size.x,
        bottom: top + size.y,
    };
    Dragged {
        rect: kept_within(rect, work),
        is_centered,
    }
}

/// The vertical line shown while a window is snapped to the center.
pub struct Guide(Handle);

impl Guide {
    const OPACITY: u8 = 204;

    /// Hidden at first. All guides have the color of the first one, because
    /// they share a window class.
    pub fn new(color: gpui::Hsla) -> Result<Self> {
        let gpui::Rgba { r, g, b, .. } = color.into();
        let [r, g, b] = [r, g, b].map(|part| (part * 255.).round() as u32);
        unsafe {
            let brush = CreateSolidBrush(COLORREF(r | g << 8 | b << 16));
            let class = WNDCLASSW {
                lpfnWndProc: Some(guide_proc),
                hInstance: GetModuleHandleW(None)?.into(),
                hbrBackground: brush,
                lpszClassName: w!("lapis.guide"),
                ..Default::default()
            };
            // The class owns the brush, unless it was already registered.
            if RegisterClassW(&class) == 0 {
                _ = DeleteObject(brush.into());
            }
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                class.lpszClassName,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(class.hInstance),
                None,
            )?;
            let guide = Self(Handle(hwnd));
            SetLayeredWindowAttributes(hwnd, COLORREF(0), Self::OPACITY, LWA_ALPHA)?;
            Ok(guide)
        }
    }

    /// Shows, moves or hides the line for a window that is being dragged.
    pub fn follow(&self, dragged: Dragged, scale: f32) {
        if !dragged.is_centered {
            return self.hide();
        }
        let RECT { left, top, .. } = dragged.rect;
        let work = work_area(POINT { x: left, y: top });
        let width = scale.round().max(1.) as i32;
        let left = (work.left + work.right - width) / 2;
        let height = work.bottom - work.top;
        let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW;
        // Snapping works without the line as well.
        _ = unsafe { SetWindowPos(self.0.0, None, left, work.top, width, height, flags) };
    }

    pub fn hide(&self) {
        self.0.hide();
    }
}

impl Drop for Guide {
    fn drop(&mut self) {
        _ = unsafe { DestroyWindow(self.0.0) };
    }
}

unsafe extern "system" fn guide_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
