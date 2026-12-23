//! The logo wherever the system shows it: on the windows and the taskbar, in the
//! notification area, and beside what is said. The user can choose it, so it is
//! drawn anew whenever that, or the size it is needed in, is another one.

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

/// The small one and the large one.
type Pair = [Icon; 2];

/// Those of the windows.
#[derive(Default)]
pub struct WindowIcons {
    shown: Option<(LogoPaint, [i32; 2])>,
    /// What they have now, and what they had before: whoever has asked a window
    /// for its icon, as the taskbar does, may not have copied it yet.
    kept: Rc<RefCell<[Option<Pair>; 2]>>,
}

impl WindowIcons {
    /// Draws them, if they are to be others than there are.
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
                log::warn!("the windows keep the icon they have: {error}");
                None
            }
        }
    }

    /// For a window that is not there yet.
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

/// How large it is there. The notification area is on the first screen,
/// whatever the scale of the one that the window is on.
fn tray_side() -> i32 {
    unsafe {
        let screen = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
        let (mut dpi, mut same) = (96, 96);
        // Fails only for a screen that has just gone; another change follows.
        _ = GetDpiForMonitor(screen, MDT_EFFECTIVE_DPI, &mut dpi, &mut same);
        GetSystemMetricsForDpi(SM_CXSMICON, dpi)
    }
}

/// Puts the logo there, if it is not there like this already.
pub(super) fn show_in_tray(running: &mut Running, paint: LogoPaint) -> Result<()> {
    let wanted = (paint, tray_side());
    if running.tray != Some(wanted) {
        let icon = Icon::of_logo(paint, wanted.1)?;
        running.tray = Some(wanted);
        // Without a taskbar this fails, and it comes with that.
        running.system.set_icon(icon)?;
    }
    Ok(())
}

/// Call whenever the logo may have become another one, or a screen has.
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
        log::warn!("the icon in the notification area is out of date: {error}");
    }
    notices::show_logo(cx);
}

/// The main window is on a screen of this scale now.
pub fn rescaled(scale: f32, cx: &mut App) {
    if cx
        .try_global::<Desktop>()
        .is_some_and(|it| it.scale != scale)
    {
        cx.global_mut::<Desktop>().scale = scale;
        follow(cx);
    }
}

#[cfg(test)]
mod tests {
    use lapis_ui::Mark;

    use super::*;

    #[test]
    fn the_windows_get_others_for_another_scale_or_logo_only() {
        let paint = LogoPaint::new(Mark::Repeat, 0xf0556a);
        let mut icons = WindowIcons::default();
        for (scale, sides) in [(1., [16, 32]), (1.25, [20, 40]), (1.75, [28, 56])] {
            assert!(icons.next(paint, scale).is_some(), "{scale}");
            assert_eq!(icons.shown, Some((paint, sides)));
            assert!(icons.next(paint, scale).is_none(), "{scale}");
        }
        let other = LogoPaint::new(Mark::Rest, paint.ground);
        assert!(icons.next(other, 1.75).is_some());
    }
}
