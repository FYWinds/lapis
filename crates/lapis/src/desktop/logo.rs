//! The logo as the system shows it: on the windows and the taskbar, in the
//! notification area and in notifications. The user can choose it, so it is
//! redrawn whenever the choice or the required size changes.

use std::{cell::RefCell, rc::Rc};

use gpui::App;
use lapis_ui::LogoPaint;
use windows::{
    Win32::{
        Foundation::POINT,
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        UI::{
            HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::SM_CXSMICON,
        },
    },
    core::Result,
};

use super::{
    Desktop, Running,
    icon::Icon,
    notices,
    window::{Handle, later},
};
use crate::app::looks;

/// The small and the large icon.
type Pair = [Icon; 2];

/// The icons of the windows.
#[derive(Default)]
pub struct WindowIcons {
    shown: Option<(LogoPaint, [i32; 2])>,
    /// The current icons and the previous ones. A program that has asked a
    /// window for its icon, such as the taskbar, may not have copied it yet.
    kept: Rc<RefCell<[Option<Pair>; 2]>>,
}

impl WindowIcons {
    /// Draws new icons if the logo or the size has changed.
    fn next(&mut self, paint: LogoPaint, scale: f32) -> Option<Pair> {
        let sides = [16., 32.].map(|side| (side * scale).round() as i32);
        if self.shown == Some((paint, sides)) {
            return None;
        }
        let [small, large] = sides.map(|side| Icon::of_logo(paint, side));
        match small.and_then(|small| Ok([small, large?])) {
            Ok(pair) => {
                self.shown = Some((paint, sides));
                Some(pair)
            }
            Err(error) => {
                log::warn!("cannot update the window icons: {error}");
                None
            }
        }
    }

    /// Sets the icons of a window that is not visible yet.
    pub fn begin(&mut self, handle: Handle, paint: LogoPaint, scale: f32) {
        if let Some(pair) = self.next(paint, scale) {
            put(handle, pair, &self.kept);
        }
    }
}

fn put(handle: Handle, pair: Pair, kept: &RefCell<[Option<Pair>; 2]>) {
    let [small, large] = &pair;
    handle.set_icon(small, large);
    let mut kept = kept.borrow_mut();
    kept.rotate_right(1);
    kept[0] = Some(pair);
}

/// Size of the icon in the notification area, which is on the primary monitor
/// and does not depend on the scale of the window's monitor.
fn tray_side() -> i32 {
    unsafe {
        let screen = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let (mut dpi, mut same) = (96, 96);
        // Fails only if the monitor was just removed. Another change follows.
        _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    }
}

/// Updates the icon in the notification area if the logo or size has changed.
pub(super) fn show_in_tray(running: &mut Running, paint: LogoPaint) -> Result<()> {
    let wanted = (paint, tray_side());
    if running.tray != Some(wanted) {
        let icon = Icon::of_logo(paint, wanted.1)?;
        running.tray = Some(wanted);
        // Fails if there is no taskbar. The icon is added once there is one.
        running.system.set_icon(icon)?;
    }
    Ok(())
}

/// Call whenever the logo or a monitor may have changed.
pub fn follow(cx: &mut App) {
    let paint = looks::logo(cx);
    let Some(desktop) = cx.try_global::<Desktop>() else {
        return;
    };
    let (handle, scale) = (desktop.handle, desktop.scale);
    let desktop = cx.global_mut::<Desktop>();
    if let Some(pair) = desktop.icons.next(paint, scale) {
        let kept = desktop.icons.kept.clone();
        later(cx, move || put(handle, pair, &kept));
    }
    let desktop = cx.global_mut::<Desktop>();
    if let Some(running) = &mut desktop.running
        && let Err(error) = show_in_tray(running, paint)
    {
        log::warn!("cannot update the icon in the notification area: {error}");
    }
    notices::show_logo(cx);
}

/// Call when the main window may be on a monitor with another scale.
pub fn rescaled(scale: f32, cx: &mut App) {
    if cx
        .try_global::<Desktop>()
        .is_some_and(|it| it.scale != scale)
    {
        cx.global_mut::<Desktop>().scale = scale;
        follow(cx);
    }
}
