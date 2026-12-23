//! How large the whole interface is: what the user has chosen, on top of the
//! scale of the system, as far as the screen has room for it. The main window,
//! the mini player and the menu of the icon follow. The lyrics on the desktop do
//! not: they are no part of the interface, and have a size of their own.

use gpui::{App, Bounds, Global, Pixels, Size, Window, point, px, size};
use lapis_ui::{ShownToast, Toast, show_toast};

use crate::services::services;
use crate::settings;
use crate::text::app as text;

/// What there is to choose from, in percent.
pub const STEPS: [u8; 7] = [75, 80, 90, 100, 110, 125, 150];
const USUAL: u8 = 100;
/// The smallest main window that everything has a place in.
pub const LEAST: Size<Pixels> = size(px(960.), px(600.));

/// The scale that everything has now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scale {
    pub percent: u8,
    /// The largest that the screen of the main window has room for.
    pub most: u8,
}

impl Global for Scale {}

/// The largest step that will do, or else the smallest there is.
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
    /// `screen` is what a window can have of it.
    fn on(screen: Size<Pixels>, chosen: u8) -> Self {
        let room = screen.map(|side| side.as_f32() * 100.);
        // Not divided: 110 % of a length is not exact.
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

    /// How large something of the interface is in pixels of the system, which
    /// windows are placed in.
    pub fn outside(self, size: Size<Pixels>) -> Size<Pixels> {
        size.map(|side| side * self.factor())
    }

    /// Whether there are larger ones, but not on this screen.
    pub fn is_limited(self) -> bool {
        STEPS.last().is_some_and(|last| self.most < *last)
    }
}

pub fn now(cx: &App) -> Scale {
    *cx.global()
}

/// Call before there is any window. `room` is what the main window can have of
/// its screen.
pub fn begin(chosen: u8, room: Option<Size<Pixels>>, cx: &mut App) -> Scale {
    let scale = Scale::on(room.unwrap_or(LEAST), chosen);
    cx.set_global(scale);
    scale
}

/// Gives the main window the scale it is to have, and the size it needs for
/// that. Call whenever the setting, the window or the screen has changed.
pub fn follow(window: &mut Window, cx: &mut App) {
    let chosen = services(cx).settings.read(cx).appearance.scale;
    // Without a screen it keeps the one it has.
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
        // Whoever has called hears of the window as well, and is busy now.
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

/// Where the main window goes if it is too small for what is in it.
fn grown(scale: Scale, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    // It keeps its place under these, and is asked again when it returns there.
    if window.is_maximized() || window.is_fullscreen() {
        return None;
    }
    let screen = window.display(cx)?.visible_bounds();
    with_room(window.bounds(), scale.outside(LEAST), screen)
}

/// `None` if it has the room already. It grows to the right and down, and moves
/// only where the screen ends.
fn with_room(
    now: Bounds<Pixels>,
    least: Size<Pixels>,
    screen: Bounds<Pixels>,
) -> Option<Bounds<Pixels>> {
    let along = |start: Pixels, length: Pixels, least: Pixels, from: Pixels, to: Pixels| {
        let least = least.min(to - from);
        // On the way through whole pixels a part of one gets lost.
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

/// What the keys do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Up,
    Down,
    Back,
}

/// The step after a scale; `None` at the end.
fn next(scale: Scale, turn: Turn) -> Option<u8> {
    let mut steps = STEPS.into_iter().filter(|step| *step <= scale.most);
    match turn {
        Turn::Up => steps.find(|step| *step > scale.percent),
        Turn::Down => steps.rfind(|step| *step < scale.percent),
        Turn::Back => Some(USUAL),
    }
}

/// Goes on to another scale, and says to which.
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

/// The note, which the next one takes the place of.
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
        // What was chosen counts where there is room for it.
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

        // Large enough, but for a rounding.
        assert_eq!(grow(bounds(-300., 60., 1439.5, 899.5)), None);
        let low_right = bounds(700., 300., 960., 600.);
        assert_eq!(grow(low_right), Some(bounds(266., 28., 1440., 900.)));
        // Only the way that is too short.
        let wide = bounds(-50., 20., 1800., 700.);
        assert_eq!(grow(wide), Some(bounds(-50., 20., 1800., 900.)));
    }
}
