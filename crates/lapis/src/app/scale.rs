//! How large the whole interface is: what the user has chosen, on top of the
//! scale of the system, as far as the screen has room for it. The main window,
//! the mini player and the menu of the icon follow. The lyrics on the desktop do
//! not: they are no part of the interface, and have a size of their own.

use gpui::{App, Bounds, Global, Pixels, Size, Window, WindowBounds, point, px, size};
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

/// Call before there is any window. `saved` is where the main window will be, if
/// that is known.
pub fn begin(chosen: u8, saved: Option<&WindowBounds>, cx: &mut App) -> Scale {
    let there = saved.and_then(|saved| {
        let middle = saved.get_bounds().center();
        let mut screens = cx.displays().into_iter();
        screens.find(|screen| screen.bounds().contains(&middle))
    });
    let screen = there.or_else(|| cx.primary_display());
    let scale = Scale::on(screen.map_or(LEAST, |it| it.visible_bounds().size), chosen);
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

    fn screen(width: f32, height: f32) -> Size<Pixels> {
        size(px(width), px(height))
    }

    #[test]
    fn a_screen_has_room_for_so_much() {
        for (width, height, most) in [
            (2560., 1392., 150),
            (1440., 900., 150),
            (1440., 899., 125),
            (1056., 660., 110),
            (1366., 720., 110),
            (960., 600., 100),
            (910., 560., 90),
            // It does not get any smaller.
            (640., 480., 75),
        ] {
            let scale = Scale::on(screen(width, height), 150);
            assert_eq!(
                (scale.percent, scale.most),
                (most, most),
                "{width}×{height}"
            );
        }
        let small = screen(1100., 700.);
        assert_eq!(Scale::on(small, 90).percent, 90);
        assert!(Scale::on(small, 90).is_limited());
        assert!(!Scale::on(screen(2560., 1392.), 90).is_limited());
    }

    #[test]
    fn a_scale_somebody_wrote_into_the_file_becomes_a_step() {
        let large = screen(2560., 1392.);
        for (chosen, percent) in [(76, 75), (99, 90), (120, 110), (149, 125)] {
            assert_eq!(Scale::on(large, chosen).percent, percent);
        }
    }

    #[test]
    fn the_keys_go_through_the_steps_and_back() {
        let at = |percent, most| Scale { percent, most };
        let mut seen = vec![75];
        while let Some(step) = next(at(seen[seen.len() - 1], 150), Turn::Up) {
            seen.push(step);
        }
        assert_eq!(seen, STEPS);
        assert_eq!(next(at(75, 150), Turn::Down), None);
        assert_eq!(next(at(125, 150), Turn::Down), Some(110));
        assert_eq!(next(at(125, 125), Turn::Up), None);
        for scale in [at(75, 150), at(150, 150), at(80, 80)] {
            assert_eq!(next(scale, Turn::Back), Some(USUAL));
        }
    }

    #[test]
    fn a_window_grows_only_as_far_as_it_has_to_and_stays_on_the_screen() {
        let bounds = |x: f32, y: f32, width: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
        };
        let work = bounds(0., 0., 1706., 928.);
        let least = Scale::on(work.size, 150).outside(LEAST);
        let grow = |now| with_room(now, least, work);

        assert_eq!(grow(bounds(-300., 60., 1440., 900.)), None);
        assert_eq!(grow(bounds(-300., 60., 1439.5, 899.5)), None);
        let small = bounds(100., 10., 960., 600.);
        assert_eq!(grow(small), Some(bounds(100., 10., 1440., 900.)));
        let low_right = bounds(700., 300., 960., 600.);
        assert_eq!(grow(low_right), Some(bounds(266., 28., 1440., 900.)));
        // Only the way that is too short.
        let wide = bounds(-50., 20., 1800., 700.);
        assert_eq!(grow(wide), Some(bounds(-50., 20., 1800., 900.)));

        let tiny = bounds(1706., 0., 800., 500.);
        let now = bounds(1800., 100., 700., 400.);
        assert_eq!(with_room(now, LEAST, tiny), Some(tiny));
    }

    #[cfg(feature = "devtools")]
    #[gpui::test]
    fn the_keys_work_from_the_first_steps_on_and_the_window_makes_room(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::shell::{Shell, route::Route};

        let _world = crate::made_up::start(cx);
        cx.update(|cx| {
            let settings = services(cx).settings.read(cx).clone();
            crate::app::keys::bind(settings, cx);
        });
        // The first steps lie over the shell.
        let (_shell, cx) = cx.add_window_view(|window, cx| Shell::new(Route::Home, window, cx));
        cx.simulate_resize(LEAST);
        let display = cx.update(|window, _| window.display_scale_factor());
        let mut pressed = |keys: &str| {
            cx.simulate_keystrokes(keys);
            cx.run_until_parked();
            cx.update(|window, cx| {
                let chosen = services(cx).settings.read(cx).appearance.scale;
                assert_eq!(window.scale_factor(), display * now(cx).factor());
                assert_eq!(chosen, now(cx).percent);
                (chosen, window.bounds().size, window.viewport_size())
            })
        };
        let large = size(px(1200.), px(750.));
        assert_eq!(pressed("ctrl-= ctrl-+"), (125, large, LEAST));
        assert_eq!(pressed("ctrl--").0, 110);
        // The window stays as large as it has become.
        assert_eq!(pressed("ctrl-0"), (USUAL, large, large));
    }
}
