//! Saves and restores the position of the main window.
//!
//! All numbers are system pixels, independent of the interface scale.

use std::{rc::Rc, time::Duration};

use gpui::{
    AnyWindowHandle, App, Bounds, Global, Pixels, PlatformDisplay, Size, Task, Window,
    WindowBounds, point, px, size,
};
use lapis_store::settings::MainWindow;

use super::scale::{LEAST, Scale};
use crate::seams;
use crate::services::Services;
use crate::settings;

/// The position is saved once the window has not moved for this long. Dragging
/// reports a new position at every step.
const SETTLED: Duration = Duration::from_millis(600);

/// The default size.
const USUAL: Size<Pixels> = size(px(1180.), px(760.));

type Screen = Rc<dyn PlatformDisplay>;

/// The screen to open the window on.
pub fn screen(saved: Option<&MainWindow>, cx: &App) -> Option<Screen> {
    let primary = cx.primary_display();
    let Some(saved) = saved else {
        return primary;
    };
    let screens = cx.displays();
    let same = |screen: &&Screen| name(screen) == *saved.screen;
    // A screen may get another name after it was unplugged.
    let middle = bounds_of(saved).center();
    let there = |screen: &&Screen| screen.bounds().contains(&middle);
    let found = screens.iter().find(same);
    let found = found.or_else(|| screens.iter().find(there));
    found.cloned().or(primary)
}

/// The initial position on that screen.
pub fn first(
    saved: Option<&MainWindow>,
    screen: Option<&Screen>,
    scale: Scale,
    cx: &App,
) -> WindowBounds {
    let (Some(saved), Some(screen)) = (saved, screen) else {
        let id = screen.map(|screen| screen.id());
        return WindowBounds::centered(id, scale.outside(USUAL), cx);
    };
    let bounds = within(
        bounds_of(saved),
        scale.outside(LEAST),
        screen.visible_bounds(),
    );
    if saved.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    }
}

fn bounds_of(place: &MainWindow) -> Bounds<Pixels> {
    Bounds::new(
        point(px(place.x), px(place.y)),
        size(px(place.width), px(place.height)),
    )
}

/// The UUID of a screen. Unlike its ID, this is the same after a restart.
fn name(screen: &Screen) -> String {
    let id = screen.uuid();
    id.map_or_else(|_| String::new(), |id| id.to_string())
}

/// Fits the window on the screen, moving and shrinking it only as far as
/// necessary.
fn within(now: Bounds<Pixels>, least: Size<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = now.size.max(&least).min(&screen.size);
    let last = screen.bottom_right() - point(size.width, size.height);
    Bounds::new(now.origin.min(&last).max(&screen.origin), size)
}

struct Kept {
    window: AnyWindowHandle,
    /// The saved position, or the one at startup. If the window was only moved
    /// to fit the current screens, the new position is not saved until the user
    /// moves the window, because the old screen may come back.
    place: MainWindow,
    settling: Task<()>,
}

impl Global for Kept {}

/// Call this once the window and the services exist.
pub fn begin(window: &Window, cx: &mut App) {
    let kept = Kept {
        window: window.window_handle(),
        place: of(window, cx),
        settling: Task::ready(()),
    };
    cx.set_global(kept);
    cx.on_app_quit(|cx| {
        if let Some(window) = cx.try_global::<Kept>().map(|kept| kept.window) {
            // Fails if the program quits because the window was closed.
            let _ = window.update(cx, |_, window, cx| keep(window, cx));
        }
        async {}
    })
    .detach();
}

/// Call this whenever the window may have moved.
pub fn follow(window: &Window, cx: &mut App) {
    let place = of(window, cx);
    let Some(kept) = cx.try_global::<Kept>() else {
        return;
    };
    let settling = if kept.place == place {
        Task::ready(())
    } else {
        let handle = kept.window;
        cx.spawn(async move |cx| {
            cx.background_executor().timer(SETTLED).await;
            let _ = handle.update(cx, |_, window, cx| keep(window, cx));
        })
    };
    // Replacing the task cancels the previous timer.
    cx.global_mut::<Kept>().settling = settling;
}

/// Saves the position to the settings if it has changed. Also call this when the
/// window closes, because it may have been moved just before.
pub fn keep(window: &Window, cx: &mut App) {
    let place = of(window, cx);
    let is_other = cx
        .try_global::<Kept>()
        .is_some_and(|kept| kept.place != place);
    if is_other && cx.has_global::<Services>() {
        cx.global_mut::<Kept>().place = place.clone();
        settings::change(cx, |settings| settings.remembered.main_window = Some(place));
    }
}

/// The current position. For a minimized or hidden window, this is the position
/// it will be restored to.
fn of(window: &Window, cx: &App) -> MainWindow {
    let (bounds, maximized) = match window.window_bounds() {
        WindowBounds::Windowed(bounds) | WindowBounds::Fullscreen(bounds) => (bounds, false),
        WindowBounds::Maximized(bounds) => (bounds, true),
    };
    let added = if maximized {
        px(0.)
    } else {
        seams::added_width(window, cx)
    };
    MainWindow {
        x: bounds.origin.x.as_f32(),
        y: bounds.origin.y.as_f32(),
        width: (bounds.size.width - added).as_f32(),
        height: bounds.size.height.as_f32(),
        maximized,
        screen: window
            .display(cx)
            .map(|screen| name(&screen))
            .unwrap_or_default()
            .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_is_all_on_the_screen_and_otherwise_where_it_was() {
        let bounds = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
        };
        let work = bounds(-1920., 0., 1920., 1040.);
        let place = |now| within(now, LEAST, work);

        // A window that fits is not changed, not even by rounding.
        for same in [bounds(-1753.3334, 71.6, 1181.2, 760.4), work] {
            assert_eq!(place(same), same);
        }
        // From a screen that no longer exists, and from a larger one.
        let gone = bounds(2600., -900., 1000., 700.);
        assert_eq!(place(gone), bounds(-1000., 0., 1000., 700.));
        assert_eq!(place(bounds(-1900., 10., 2500., 1400.)), work);
        // If the minimum size does not fit, the title bar stays reachable.
        let tiny = bounds(0., 0., 800., 500.);
        assert_eq!(within(gone, LEAST, tiny), tiny);
    }
}
