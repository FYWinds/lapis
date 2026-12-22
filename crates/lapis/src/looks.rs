//! How the interface looks and moves, from what the settings say.

use gpui::{App, Global};
use gpui_base::ReduceMotionPreference;
use lapis_store::settings::{Accent, Appearance, Motion, TextSize, Theme};
use lapis_ui::{AppearanceMode, ColorScheme, Looks};

use crate::services::services;
use crate::{onboarding, settings};

/// Has things move as much as the user wants them to, or as the system says.
/// It does not tell when that changes, so call this whenever it may have.
pub fn apply_motion(cx: &mut App) {
    let preference = match services(cx).settings.read(cx).appearance.motion {
        Motion::System => ReduceMotionPreference::System,
        Motion::Full => ReduceMotionPreference::Allow,
        Motion::Reduced => ReduceMotionPreference::Reduce,
    };
    gpui_base::set_reduce_motion_preference(preference, cx);
}

/// The colours and the size of words the user has chosen.
pub fn of(settings: &Appearance) -> Looks {
    let mode = match settings.theme {
        Theme::System => AppearanceMode::System,
        Theme::Light => AppearanceMode::Light,
        Theme::Dark => AppearanceMode::Dark,
    };
    let scheme = match settings.accent {
        Accent::Coral => ColorScheme::CORAL,
        Accent::Orange => ColorScheme::ORANGE,
        Accent::Amber => ColorScheme::AMBER,
        Accent::Green => ColorScheme::GREEN,
        Accent::Teal => ColorScheme::TEAL,
        Accent::Blue => ColorScheme::BLUE,
        Accent::Violet => ColorScheme::VIOLET,
        Accent::Pink => ColorScheme::PINK,
        Accent::Graphite => ColorScheme::GRAPHITE,
    };
    let text_scale = match settings.text_size {
        TextSize::Small => 0.93,
        TextSize::Standard => 1.,
        TextSize::Large => 1.09,
        TextSize::ExtraLarge => 1.18,
    };
    Looks {
        mode,
        scheme,
        text_scale,
    }
}

struct Applied(Looks);

impl Global for Applied {}

/// Has everything look as the user has chosen.
pub fn apply(cx: &mut App) {
    let looks = of(&services(cx).engine.preferences().get().appearance);
    // Most changes of the settings are none of the looks.
    if cx.try_global::<Applied>().is_some_and(|it| it.0 == looks) {
        return;
    }
    let is_first = !cx.has_global::<Applied>();
    cx.set_global(Applied(looks));
    let is_chosen_now = settings::is_open(cx) || onboarding::is_open(cx);
    if is_chosen_now && !is_first {
        lapis_ui::fade_to_looks(cx, looks);
    } else {
        lapis_ui::set_looks(cx, looks);
    }
}

/// Changes the colours of the whole interface, from now on.
pub fn set_mode(mode: AppearanceMode, cx: &mut App) {
    let theme = match mode {
        AppearanceMode::System => Theme::System,
        AppearanceMode::Dark => Theme::Dark,
        AppearanceMode::Light => Theme::Light,
    };
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| settings.appearance.theme = theme);
    // The menu is drawn again before anybody is told of the change.
    apply(cx);
}
