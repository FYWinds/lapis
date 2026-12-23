//! Where the main window is, from one start to the next.
//!
//! The numbers are pixels of the system, which the scale of the interface has no
//! part in.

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

/// So long the window stays as it is before that is kept. While it is dragged
/// there is a new place with every step.
const SETTLED: Duration = Duration::from_millis(600);

/// How large it is before anybody changes that.
const USUAL: Size<Pixels> = size(px(1180.), px(760.));

type Screen = Rc<dyn PlatformDisplay>;

/// The screen that the window is to open on.
pub fn screen(saved: Option<&MainWindow>, cx: &App) -> Option<Screen> {
    let primary = cx.primary_display();
    let Some(saved) = saved else {
        return primary;
    };
    let screens = cx.displays();
    let same = |screen: &&Screen| name(screen) == *saved.screen;
    // One that was plugged in again may have another name.
    let middle = bounds_of(saved).center();
    let there = |screen: &&Screen| screen.bounds().contains(&middle);
    let found = screens.iter().find(same);
    let found = found.or_else(|| screens.iter().find(there));
    found.cloned().or(primary)
}

/// Where the window opens on that screen.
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

/// The number of a screen is another one after every start, this is not.
fn name(screen: &Screen) -> String {
    let id = screen.uuid();
    id.map_or_else(|_| String::new(), |id| id.to_string())
}

/// The whole window on the screen, moved and made smaller only as far as it has
/// to be.
fn within(now: Bounds<Pixels>, least: Size<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = now.size.max(&least).min(&screen.size);
    let last = screen.bottom_right() - point(size.width, size.height);
    Bounds::new(now.origin.min(&last).max(&screen.origin), size)
}

struct Kept {
    window: AnyWindowHandle,
    /// As it is in the settings, or was at the start. A place that was only
    /// changed for the screens there are now is not kept before the user moves
    /// the window: the old screen may come back.
    place: MainWindow,
    settling: Task<()>,
}

impl Global for Kept {}

/// Call once the window is there and there are services.
pub fn begin(window: &Window, cx: &mut App) {
    let kept = Kept {
        window: window.window_handle(),
        place: of(window, cx),
        settling: Task::ready(()),
    };
    cx.set_global(kept);
    cx.on_app_quit(|cx| {
        if let Some(window) = cx.try_global::<Kept>().map(|kept| kept.window) {
            // It is gone already if closing it was what ended the program.
            let _ = window.update(cx, |_, window, cx| keep(window, cx));
        }
        async {}
    })
    .detach();
}

/// Call whenever the window may be somewhere else.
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
    // The one before starts anew with every step.
    cx.global_mut::<Kept>().settling = settling;
}

/// Puts the place among the settings, if it is another one. Call as well when
/// the window goes: it may have been moved right before.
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

/// While it is minimized or hidden this is where it comes back to.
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

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn the_window_is_all_on_the_screen_and_otherwise_where_it_was() {
        let work = bounds(-1920., 0., 1920., 1040.);
        let place = |now| within(now, LEAST, work);

        // Up to the edges nothing changes, not even by a rounding.
        for same in [bounds(-1753.3334, 71.6, 1181.2, 760.4), work] {
            assert_eq!(place(same), same);
        }
        // Over the edges, and from a screen that is gone.
        let over = bounds(-2000., 900., 1000., 700.);
        assert_eq!(place(over), bounds(-1920., 340., 1000., 700.));
        let gone = bounds(2600., -900., 1000., 700.);
        assert_eq!(place(gone), bounds(-1000., 0., 1000., 700.));
        // From a larger screen, and from a smaller scale.
        let large = bounds(-1900., 10., 2500., 1400.);
        assert_eq!(place(large), work);
        let small = bounds(-900., 500., 720., 450.);
        assert_eq!(place(small), bounds(-960., 440., 960., 600.));
        // Not even the smallest has room: the title bar stays in reach.
        let tiny = bounds(0., 0., 800., 500.);
        assert_eq!(within(gone, LEAST, tiny), tiny);
    }

    #[cfg(feature = "devtools")]
    #[gpui::test]
    fn a_place_is_kept_once_the_window_rests_there(cx: &mut gpui::TestAppContext) {
        use crate::services::services;

        let _world = crate::made_up::start(cx);
        let cx = cx.add_empty_window();
        let kept = |cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let settings = services(cx).settings.read(cx);
                settings.remembered.main_window.clone()
            })
        };
        let step = |to: Bounds<Pixels>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                window.set_bounds(to, None);
                follow(window, cx);
            });
            cx.run_until_parked();
        };

        cx.update(|window, cx| begin(window, cx));
        cx.executor().advance_clock(SETTLED * 2);
        assert_eq!(kept(cx), None);
        for at in 1..=5 {
            step(bounds(at as f32 * 10., 20., 1000., 700.), cx);
            cx.executor().advance_clock(SETTLED / 2);
            cx.run_until_parked();
            assert_eq!(kept(cx), None);
        }
        cx.executor().advance_clock(SETTLED);
        cx.run_until_parked();
        let place = kept(cx).expect("it rests now");
        assert_eq!(bounds_of(&place), bounds(50., 20., 1000., 700.));

        cx.update(|_, cx| {
            let screen = screen(Some(&place), cx).expect("there is one");
            assert_eq!(name(&screen), *place.screen);
            let again = first(Some(&place), Some(&screen), Scale::default(), cx);
            assert_eq!(again, WindowBounds::Windowed(bounds_of(&place)));
        });
        // Right before the end there is no time to rest.
        step(bounds(70., 20., 1000., 700.), cx);
        cx.update(|window, cx| keep(window, cx));
        assert_eq!(kept(cx).map(|place| place.x), Some(70.));
    }
}
