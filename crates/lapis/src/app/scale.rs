//! The interface scale: the user's setting, applied on top of the system scale
//! and limited by the size of the screen. It applies to the main window, the
//! mini player and the tray menu. The desktop lyrics have their own size
//! setting.

use gpui::{App, Bounds, Global, Pixels, Size, Window, point, px, size};
use lapis_ui::{ShownToast, Toast, show_toast};

use crate::services::services;
use crate::settings;
use crate::text::app as text;

/// The available scales, in percent.
pub const STEPS: [u8; 7] = [75, 80, 90, 100, 110, 125, 150];
const USUAL: u8 = 100;
/// The smallest main window that fits the whole interface.
pub const LEAST: Size<Pixels> = size(px(960.), px(600.));

/// The current scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub percent: u8,
    /// The largest scale that fits on the screen of the main window.
    pub most: u8,
}

impl Global for Scale {}

/// The largest step that satisfies `will_do`, or else the smallest step.
fn largest(will_do: impl Fn(u8) -> bool) -> u8 {
    let mut steps = STEPS.into_iter().rev();
    steps.find(|step| will_do(*step)).unwrap_or(STEPS[0])
}

#[cfg(all(test, feature = "devtools"))]
impl Default for Scale {
    fn default() -> Self {
        let most = STEPS[STEPS.len() - 1];
        Self {
            percent: USUAL,
            most,
        }
    }
}

impl Scale {
    /// `screen` is the usable size of the screen.
    fn on(screen: Size<Pixels>, chosen: u8) -> Self {
        let room = screen.map(|side| side.as_f32() * 100.);
        // Compare without dividing: 110 % of a length is not exact.
        let most = largest(|step| {
            let least = LEAST.map(|side| side.as_f32() * f32::from(step));
            least.width <= room.width && least.height <= room.height
        });
        Self {
            percent: largest(|step| step <= chosen.min(most)),
            most,
        }
    }

    pub fn factor(self) -> f32 {
        f32::from(self.percent) / 100.
    }

    /// Converts a size from interface pixels to system pixels, which are used to
    /// place windows.
    pub fn outside(self, size: Size<Pixels>) -> Size<Pixels> {
        size.map(|side| side * self.factor())
    }

    /// Whether the screen is too small for some of the larger scales.
    pub fn is_limited(self) -> bool {
        STEPS.last().is_some_and(|last| self.most < *last)
    }
}

pub fn now(cx: &App) -> Scale {
    *cx.global()
}

/// Call this before opening any window. `room` is the usable size of the main
/// window's screen.
pub fn begin(chosen: u8, room: Option<Size<Pixels>>, cx: &mut App) -> Scale {
    let scale = Scale::on(room.unwrap_or(LEAST), chosen);
    cx.set_global(scale);
    scale
}

/// Applies the scale to the main window and enlarges the window if necessary.
/// Call this whenever the setting, the window or the screen has changed.
pub fn follow(window: &mut Window, cx: &mut App) {
    let chosen = services(cx).settings.read(cx).appearance.scale;
    // Without a screen, keep the current scale.
    let Some(screen) = window.display(cx) else {
        return;
    };
    let scale = Scale::on(screen.visible_bounds().size, chosen);
    let is_new = now(cx) != scale;
    if is_new {
        cx.set_global(scale);
    }
    let is_small = grown(scale, window, cx).is_some();
    if is_new || is_small {
        // The caller also observes the window and is being updated right now.
        window.defer(cx, |window, cx| {
            let scale = now(cx);
            window.set_content_scale(scale.factor(), cx);
            window.set_min_size(Some(scale.outside(LEAST)));
            if let Some(bounds) = grown(scale, window, cx) {
                window.set_bounds(bounds, None);
            }
        });
    }
}

/// The new bounds of the main window if it is too small for the interface.
fn grown(scale: Scale, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    // The window keeps its restored bounds in these states. This is called again
    // when it returns to them.
    if window.is_maximized() || window.is_fullscreen() {
        return None;
    }
    let screen = window.display(cx)?.visible_bounds();
    with_room(window.bounds(), scale.outside(LEAST), screen)
}

/// Returns `None` if the window is large enough. Otherwise it grows to the right
/// and down, and only moves if it would leave the screen.
fn with_room(
    now: Bounds<Pixels>,
    least: Size<Pixels>,
    screen: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let along = |start: Pixels, length: Pixels, least: Pixels, from: Pixels, to: Pixels| {
        let least = least.min(to - from);
        // Converting to whole pixels can lose a fraction of a pixel.
        if length + px(1.) >= least {
            (start, length)
        } else {
            (start.min(to - least).max(from), least)
        }
    };
    let (left, width) = along(
        now.left(),
        now.size.width,
        least.width,
        screen.left(),
        screen.right(),
    );
    let (top, height) = along(
        now.top(),
        now.size.height,
        least.height,
        screen.top(),
        screen.bottom(),
    );
    let grown = Bounds::new(point(left, top), size(width, height));
    (grown != now).then_some(grown)
}

/// What the zoom shortcuts do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Up,
    Down,
    Back,
}

/// The next scale in that direction, or `None` at the end.
fn next(scale: Scale, turn: Turn) -> Option<u8> {
    let mut steps = STEPS.into_iter().filter(|step| *step <= scale.most);
    match turn {
        Turn::Up => steps.find(|step| *step > scale.percent),
        Turn::Down => steps.rfind(|step| *step < scale.percent),
        Turn::Back => Some(USUAL),
    }
}

/// Changes the scale and shows the new value in a toast.
pub fn turn(turn: Turn, cx: &mut App) {
    let mut scale = now(cx);
    if let Some(chosen) = next(scale, turn) {
        settings::change(cx, |settings| settings.appearance.scale = chosen);
        scale.percent = chosen.min(scale.most);
    }
    let said = if scale.is_limited() && scale.percent == scale.most {
        text::scale_most(scale.percent)
    } else {
        text::scale(scale.percent)
    };
    let said = Toast::new(said);
    let before = cx.try_global::<Said>().map(|said| said.0);
    if !before.is_some_and(|before| before.replace(said.clone(), cx)) {
        let said = Said(show_toast(cx, said));
        cx.set_global(said);
    }
}

/// The last toast. The next one replaces it.
struct Said(ShownToast);

impl Global for Said {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_has_its_place_on_the_screen_at_any_scale() {
        for (width, height) in [(2560., 1392.), (1440., 899.), (960., 600.)] {
            let screen = size(px(width), px(height));
            let scale = Scale::on(screen, 150);
            let least = scale.outside(LEAST);
            assert_eq!(least.min(&screen), least, "{width}×{height}");
        }
        // The chosen scale is used if the screen is large enough.
        let small = size(px(1100.), px(700.));
        assert_eq!(Scale::on(small, 90).percent, 90);
    }

    #[test]
    fn a_window_grows_only_as_far_as_it_has_to_and_stays_on_the_screen() {
        let bounds = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
        };
        let work = bounds(0., 0., 1706., 928.);
        let least = size(px(1440.), px(900.));
        let grow = |now| with_room(now, least, work);

        // Large enough except for rounding.
        assert_eq!(grow(bounds(-300., 60., 1439.5, 899.5)), None);
        let low_right = bounds(700., 300., 960., 600.);
        assert_eq!(grow(low_right), Some(bounds(266., 28., 1440., 900.)));
        // Only the side that is too short grows.
        let wide = bounds(-50., 20., 1800., 700.);
        assert_eq!(grow(wide), Some(bounds(-50., 20., 1800., 900.)));
    }
}
