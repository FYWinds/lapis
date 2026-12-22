//! Showing, hiding and placing windows, where gpui has no way to; and what
//! makes one float above all others without ever taking the focus. gpui opens
//! such a window as a `WindowKind::PopUp`: on top, and not on the taskbar.

use gpui::{App, Pixels, Point, Window, point, px};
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
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                DefSubclassProc, QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
                RemoveWindowSubclass, SHQueryUserNotificationState, SetWindowSubclass,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE, GWL_STYLE,
                GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect,
                HWND_NOTOPMOST, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IsIconic, IsWindowVisible,
                LWA_ALPHA, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNA,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
                SWP_NOZORDER, SWP_SHOWWINDOW, SendMessageW, SetForegroundWindow,
                SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
                WINDOW_EX_STYLE, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_SETICON, WNDCLASSW, WS_CAPTION,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::{Error, Result, w},
};

use super::icon::Icon;

const SUBCLASS: usize = 0x6c70_0001;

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

    /// Whether it is on the desktop, if only behind others.
    pub fn is_shown(self) -> bool {
        unsafe { IsWindowVisible(self.0).as_bool() && !IsIconic(self.0).as_bool() }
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

    /// Above the other windows, without the focus. Windows does not let a
    /// program in the background go there by the straight way.
    #[cfg(feature = "devtools")]
    pub fn raise(self) {
        for on_top in [true, false] {
            _ = self.set_on_top(on_top);
        }
    }

    /// Whether the user works with it.
    pub fn is_in_front(self) -> bool {
        unsafe { GetForegroundWindow() == self.0 }
    }

    /// Where on the desktop a point of the window is. Input is handled as it
    /// comes, before the window can have moved. The window must have no frame.
    pub fn on_desktop(self, at: Point<Pixels>, scale: f32) -> POINT {
        let RECT { left, top, .. } = self.rect();
        POINT {
            x: left + (at.x.as_f32() * scale).round() as i32,
            y: top + (at.y.as_f32() * scale).round() as i32,
        }
    }

    /// The other way round.
    pub fn in_window(self, at: POINT, scale: f32) -> Point<Pixels> {
        let RECT { left, top, .. } = self.rect();
        let logical = |length: i32| px(length as f32 / scale);
        point(logical(at.x - left), logical(at.y - top))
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

    /// The same together with what the window is to show there: both are in the
    /// next picture of the screen, if drawing takes less than one.
    pub fn place_drawn(self, at: POINT, size: POINT) -> Result<()> {
        unsafe {
            // Without it there is less time, and that is all.
            let _ = DwmFlush();
            let _ = RedrawWindow(Some(self.0), None, None, RDW_INVALIDATE | RDW_UPDATENOW);
        }
        self.place(at, size)
    }

    /// Keeps clicks from giving it the focus. The style alone does not: gpui
    /// answers `WM_MOUSEACTIVATE` with `MA_ACTIVATE`.
    pub fn never_activate(self) -> Result<()> {
        self.change_style(WS_EX_NOACTIVATE, true);
        self.make_layered()?;
        unsafe { SetWindowSubclass(self.0, Some(quiet_proc), SUBCLASS, 0).ok() }
    }

    /// Takes away the frame that gpui's popups have: around a transparent
    /// window the system draws its shadow, and a line along the top.
    /// Afterwards gpui's own `bounds` and `resize` are off by the frame until
    /// the scale changes; use [`Self::rect`] and [`Self::place`].
    pub fn remove_frame(self) -> Result<()> {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        unsafe {
            let old = GetWindowLongPtrW(self.0, GWL_STYLE);
            let bare = old & !(WS_CAPTION.0 as isize) | WS_POPUP.0 as isize;
            SetWindowLongPtrW(self.0, GWL_STYLE, bare);
            SetWindowPos(self.0, None, 0, 0, 0, 0, flags)
        }
    }

    /// Has the system put the window together from layers, which
    /// [`Self::set_click_through`] needs.
    pub fn make_layered(self) -> Result<()> {
        self.change_style(WS_EX_LAYERED, true);
        // It shows nothing until it has an opacity.
        unsafe { SetLayeredWindowAttributes(self.0, COLORREF(0), 255, LWA_ALPHA) }
    }

    /// Lets the pointer through to whatever is below, or not. Only after
    /// [`Self::never_activate`]: a window has to be layered for that.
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

    /// Above all other windows, or among them.
    pub fn set_on_top(self, on_top: bool) -> Result<()> {
        let after = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        unsafe { SetWindowPos(self.0, Some(after), 0, 0, 0, 0, flags) }
    }

    /// Limits it to a part of itself, on screen and for the pointer; `None` is
    /// all of it. In physical pixels from its top left corner. Unlike a new
    /// size this never shows a frame that is half done.
    ///
    /// A window that is only out of sight for now should have no part at all,
    /// `RECT::default()`, instead of being hidden. gpui wants one painted anew
    /// when its size changes, and Windows asks a hidden one for that without
    /// an end: no other window gets its turn any more.
    pub fn set_region(self, part: Option<RECT>) -> Result<()> {
        unsafe {
            let region = part.map(|it| CreateRectRgn(it.left, it.top, it.right, it.bottom));
            // The window owns the region from here on, unless this fails.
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

    /// The same with several parts, for what hangs together loosely.
    pub fn set_parts(self, parts: &[RECT]) -> Result<()> {
        unsafe {
            let all = CreateRectRgn(0, 0, 0, 0);
            for part in parts {
                let part = CreateRectRgn(part.left, part.top, part.right, part.bottom);
                CombineRgn(Some(all), Some(all), Some(part), RGN_OR);
                _ = DeleteObject(part.into());
            }
            // The window owns the region from here on, unless this fails.
            if SetWindowRgn(self.0, Some(all), false) == 0 {
                let error = Error::from_thread();
                _ = DeleteObject(all.into());
                return Err(error);
            }
        }
        Ok(())
    }

    /// Whether something else fills the screen this is on: a video, a
    /// presentation or a game.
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
            // The shell tells the desktop and maximized windows, which fill
            // the screen as well, from what is full screen.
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
            WM_NCDESTROY => {
                _ = RemoveWindowSubclass(hwnd, Some(quiet_proc), id);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

/// The part of the screen at a point that the taskbar leaves free; of the
/// nearest one if there is no screen.
pub fn work_area(at: POINT) -> RECT {
    unsafe { monitor_info(MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST)) }.rcWork
}

unsafe fn monitor_info(monitor: HMONITOR) -> MONITORINFO {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // Fails only for a monitor that has just gone, which nothing is on.
    _ = unsafe { GetMonitorInfoW(monitor, &mut info) };
    info
}

/// Where the pointer is on the desktop.
pub fn cursor() -> POINT {
    #[cfg(feature = "devtools")]
    if let Some((x, y)) = lapis_devtools::cursor() {
        return POINT { x, y };
    }
    let mut at = POINT::default();
    // Fails on the secure desktop, where nothing is pointed at.
    _ = unsafe { GetCursorPos(&mut at) };
    at
}

pub fn contains(rect: RECT, at: POINT) -> bool {
    (rect.left..rect.right).contains(&at.x) && (rect.top..rect.bottom).contains(&at.y)
}

pub fn size_of_rect(rect: RECT) -> POINT {
    POINT {
        x: rect.right - rect.left,
        y: rect.bottom - rect.top,
    }
}

/// The same rectangle, moved into the work area as far as it fits.
pub fn kept_within(rect: RECT, work: RECT) -> RECT {
    let size = size_of_rect(rect);
    let left = (rect.left).clamp(work.left, (work.right - size.x).max(work.left));
    let top = (rect.top).clamp(work.top, (work.bottom - size.y).max(work.top));
    RECT {
        left,
        top,
        right: left + size.x,
        bottom: top + size.y,
    }
}

/// So far the pointer moves before a window follows it.
const SLACK: f32 = 3.;
/// A window is held at this distance from the edges of the work area. It is
/// caught when it comes so near to that, or to the middle.
const EDGE: f32 = 12.;
const NEAR: f32 = 9.;

/// Something being moved or stretched by hand: a window, or the part of one
/// that can be seen. The system's own way, by a caption, does not suit a window
/// that is never activated and is held by edges.
pub struct Drag {
    start: RECT,
    from: POINT,
    /// The pointer has gone far enough to mean it.
    moves: bool,
}

/// Where something is dragged to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dragged {
    pub rect: RECT,
    /// The middle of the screen holds it: worth a [`Guide`].
    pub is_centered: bool,
}

impl Drag {
    /// The button went down on `rect`, at `at` on the desktop.
    pub fn begin(rect: RECT, at: POINT) -> Self {
        Self {
            start: rect,
            from: at,
            moves: false,
        }
    }

    /// Whether this was more than a click.
    pub fn moves(&self) -> bool {
        self.moves
    }

    /// What it was like at the beginning, and how far the pointer has come
    /// since; `None` before that means anything.
    pub fn way(&mut self, at: POINT, scale: f32) -> Option<(RECT, POINT)> {
        let way = POINT {
            x: at.x - self.from.x,
            y: at.y - self.from.y,
        };
        self.moves |= (way.x as f32).hypot(way.y as f32) >= SLACK * scale;
        self.moves.then_some((self.start, way))
    }

    /// Where it belongs now that the pointer is at `at`. `now` is where it is,
    /// and `scale` that of its window.
    pub fn follow(&mut self, now: RECT, at: POINT, scale: f32) -> Option<Dragged> {
        if size_of_rect(now) != size_of_rect(self.start) {
            // On a screen of another scale it has got another size.
            (self.start, self.from) = (now, at);
        }
        let (start, way) = self.way(at, scale)?;
        Some(dragged(start, way, work_area(at), scale))
    }
}

fn dragged(start: RECT, way: POINT, work: RECT, scale: f32) -> Dragged {
    let [edge, near] = [EDGE, NEAR].map(|it| (it * scale).round() as i32);
    // How far it is from the place that holds it, if one does.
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

/// The edges that a hand has hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Edges {
    pub left: bool,
    pub top: bool,
    pub right: bool,
    pub bottom: bool,
}

/// `start` with those edges moved by `way`, between two sizes. The opposite
/// ones stay where they are.
pub fn stretched(edges: Edges, start: RECT, way: POINT, least: POINT, most: POINT) -> RECT {
    let size = size_of_rect(start);
    let mut rect = start;
    if edges.right {
        rect.right = start.left + (size.x + way.x).clamp(least.x, most.x);
    } else if edges.left {
        rect.left = start.right - (size.x - way.x).clamp(least.x, most.x);
    }
    if edges.bottom {
        rect.bottom = start.top + (size.y + way.y).clamp(least.y, most.y);
    } else if edges.top {
        rect.top = start.bottom - (size.y - way.y).clamp(least.y, most.y);
    }
    rect
}

/// The line down the middle of the screen while that holds a window.
pub struct Guide(Handle);

impl Guide {
    const OPACITY: u8 = 204;

    /// Not shown yet. All of them have the colour of the first.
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
            // The class owns the brush, unless there is one already.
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

    /// Follows a window that is being dragged.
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
        // Without the line the window is held all the same.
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

#[cfg(test)]
mod tests {
    use super::*;

    const WORK: RECT = RECT {
        left: 0,
        top: 0,
        right: 1000,
        bottom: 800,
    };
    const START: RECT = RECT {
        left: 100,
        top: 100,
        right: 400,
        bottom: 200,
    };

    fn drag(x: i32, y: i32) -> (i32, i32, bool) {
        let Dragged { rect, is_centered } = dragged(START, POINT { x, y }, WORK, 1.);
        assert_eq!(size_of_rect(rect), size_of_rect(START));
        (rect.left, rect.top, is_centered)
    }

    #[test]
    fn a_dragged_window_is_held_near_edges_and_in_the_middle() {
        assert_eq!(drag(40, 0), (140, 100, false));
        assert_eq!(drag(-80, -96), (12, 12, false));
        assert_eq!(drag(590, 592), (688, 688, false));
        assert_eq!(drag(258, 40), (350, 140, true));
        assert_eq!(drag(259, 40), (359, 140, false));
        // Past what holds it, up to the edge itself and no further.
        assert_eq!(drag(-97, 0), (3, 100, false));
        assert_eq!(drag(-500, 5000), (0, 700, false));
    }

    #[test]
    fn stretching_leaves_the_opposite_edges() {
        let (least, most) = (POINT { x: 200, y: 50 }, POINT { x: 500, y: 150 });
        let corner = Edges {
            left: true,
            bottom: true,
            ..Edges::default()
        };
        let stretch = |x, y| {
            let rect = stretched(corner, START, POINT { x, y }, least, most);
            assert_eq!((rect.right, rect.top), (START.right, START.top));
            (rect.left, rect.bottom)
        };
        assert_eq!(stretch(-50, 20), (50, 220));
        assert_eq!(stretch(900, 900), (200, 250));
        assert_eq!(stretch(-900, -900), (-100, 150));
    }

    #[test]
    fn a_window_from_a_screen_that_is_gone_comes_back() {
        let gone = RECT {
            left: 2500,
            top: -300,
            right: 2800,
            bottom: -200,
        };
        let kept = kept_within(gone, WORK);
        assert_eq!((kept.left, kept.top), (700, 0));
        // What is too large begins where the screen does.
        let large = RECT {
            left: 50,
            top: 50,
            right: 1450,
            bottom: 150,
        };
        assert_eq!(kept_within(large, WORK).left, 0);
    }
}
