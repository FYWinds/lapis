//! The debug panel of the main window. It is available in developer mode, and
//! always in development builds.

use std::sync::Arc;

use gpui::{App, Bounds, Entity, Global, Pixels, Window, point, px, size};
use lapis_store::Settings;

use crate::services::services;

/// How the main window was changed to make room for the panel, in system pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Room {
    /// The left edge of the window before and after it was moved to stay on its
    /// screen.
    left: Pixels,
    moved_to: Pixels,
    /// How much wider it became.
    added: Pixels,
}

impl Room {
    /// Adds the width of the panel, or as much of it as fits on the screen.
    fn new(window: Bounds<Pixels>, panel: Pixels, screen: Bounds<Pixels>) -> Self {
        let zero = px(0.);
        let added = panel.min(screen.size.width - window.size.width).max(zero);
        let hidden = (window.right() + added - screen.right()).max(zero);
        let moved = hidden.min((window.left() - screen.left()).max(zero));
        Self {
            left: window.left(),
            moved_to: window.left() - moved,
            added,
        }
    }

    fn add(self, to: Bounds<Pixels>) -> Bounds<Pixels> {
        Bounds::new(
            point(self.moved_to, to.top()),
            to.size + size(self.added, px(0.)),
        )
    }

    /// Also moves the window back, unless the user has moved it since.
    fn remove(self, from: Bounds<Pixels>) -> Bounds<Pixels> {
        // Converting to whole pixels can change the position by a fraction.
        let is_unmoved = (from.left() - self.moved_to).abs() < px(1.);
        let left = if is_unmoved { self.left } else { from.left() };
        Bounds::new(
            point(left, from.top()),
            from.size - size(self.added, px(0.)),
        )
    }
}

/// The room the main window has now. `None` if the panel is closed, or was opened
/// while the window was maximized.
struct Made(Option<Room>);

impl Global for Made {}

/// Call once, while building the main window.
pub fn attach(window: &Window, cx: &mut App) {
    cx.set_global(Made(None));
    lapis_inspector::init(make_room, environment, window, cx);
}

/// Makes the panel available according to the settings. Call once the services
/// exist.
pub fn start(cx: &mut App) {
    let settings = services(cx).settings.clone();
    follow(settings.clone(), cx);
    cx.observe(&settings, follow).detach();
}

fn follow(settings: Entity<Arc<Settings>>, cx: &mut App) {
    let is_enabled = cfg!(feature = "devtools") || settings.read(cx).system.developer_mode;
    lapis_inspector::set_enabled(is_enabled, cx);
}

/// The program and the system, for bug reports. Contains nothing about the user.
fn environment(window: &Window) -> String {
    let gpu = window.gpu_specs().map_or_else(
        || "none".to_owned(),
        |gpu| format!("{} {}", gpu.device_name, gpu.driver_info),
    );
    let size = window.viewport_size();
    let scale = window.display_scale_factor();
    format!(
        "lapis {}\n{}\nGPU: {gpu}\nWindow: {} x {}, scale {scale} x {}",
        env!("CARGO_PKG_VERSION"),
        lapis_device::os_version(),
        size.width.as_f32(),
        size.height.as_f32(),
        window.scale_factor() / scale,
    )
}

/// Widens the window while the panel is open, so that the interface keeps its
/// size. Call this whenever the window has changed.
pub fn make_room(window: &mut Window, cx: &mut App) {
    // The window keeps its restored bounds in these states. This is called again
    // when it returns to them.
    if window.is_maximized() || window.is_fullscreen() {
        return;
    }
    let bounds = window.bounds();
    let made = cx.global::<Made>().0;
    let is_open = lapis_inspector::is_open(window);
    if let Some(room) = made.filter(|_| !is_open) {
        cx.set_global(Made(None));
        window.set_bounds(room.remove(bounds), None);
    } else if made.is_none()
        && is_open
        && let Some(screen) = window.display(cx)
    {
        // The width of the panel includes the scale of the interface.
        let scale = window.scale_factor() / window.display_scale_factor();
        let panel = lapis_inspector::width(window) * scale;
        let room = Room::new(bounds, panel, screen.visible_bounds());
        cx.set_global(Made(Some(room)));
        window.set_bounds(room.add(bounds), None);
    }
}

/// The bounds that the main window has without the panel.
pub fn without_room(bounds: Bounds<Pixels>, cx: &App) -> Bounds<Pixels> {
    let room = cx.global::<Made>().0;
    room.map_or(bounds, |room| room.remove(bounds))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_gets_room_on_its_screen_and_returns_to_where_it_was() {
        let bounds =
            |x: f32, width: f32| Bounds::new(point(px(x), px(80.)), size(px(width), px(700.)));
        let screen = bounds(-1000., 2000.);
        let widened = |window| {
            let room = Room::new(window, px(500.), screen);
            assert_eq!(room.remove(room.add(window)), window);
            room.add(window)
        };
        assert_eq!(widened(bounds(-900., 1200.)), bounds(-900., 1700.));
        // Near the right edge, and with less space than the panel needs.
        assert_eq!(widened(bounds(-300., 1200.)), bounds(-700., 1700.));
        assert_eq!(widened(bounds(-900., 1800.)), bounds(-1000., 2000.));
        // Already partly off the screen, or as wide as the screen.
        assert_eq!(widened(bounds(-1100., 1200.)), bounds(-1100., 1700.));
        assert_eq!(widened(bounds(-1000., 2000.)), bounds(-1000., 2000.));
        // Moved by the user while the panel was open.
        let room = Room::new(bounds(-300., 1200.), px(500.), screen);
        assert_eq!(room.remove(bounds(1500., 1700.)), bounds(1500., 1200.));
    }
}
