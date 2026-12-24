//! Applies the appearance and motion settings to the interface.

use gpui::{App, Global};
use gpui_base::ReduceMotionPreference;
use lapis_store::settings::{
    Accent, AppIcon, Appearance, Color, IconColor, Motion, SongRows, TextSize, Theme,
};
use lapis_ui::{AppearanceMode, ColorScheme, LogoPaint, LogoStyle, Looks, Mark};

use crate::services::{Services, services};
use crate::{onboarding, settings};

/// Applies the user's motion setting. The system does not notify us when its own
/// setting changes, so call this whenever it may have changed.
pub fn apply_motion(cx: &mut App) {
    let preference = match services(cx).settings.read(cx).appearance.motion {
        Motion::System => ReduceMotionPreference::System,
        Motion::Full => ReduceMotionPreference::Allow,
        Motion::Reduced => ReduceMotionPreference::Reduce,
    };
    gpui_base::set_reduce_motion_preference(preference, cx);
}

/// Converts the appearance settings to colors and sizes.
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
        dense_rows: settings.song_rows == SongRows::Compact,
        logo: LogoStyle {
            mark: mark(settings.icon),
            ground: match settings.icon_color {
                IconColor::Accent => None,
                IconColor::Coral => Some(ColorScheme::CORAL.accent),
                IconColor::Custom => Some(settings.icon_custom.0),
            },
        },
    }
}

pub fn mark(icon: AppIcon) -> Mark {
    match icon {
        AppIcon::Repeat => Mark::Repeat,
        AppIcon::BassClef => Mark::BassClef,
        AppIcon::Flat => Mark::Flat,
        AppIcon::Rest => Mark::Rest,
    }
}

struct Applied(Looks);

impl Global for Applied {}

/// Call once, before opening the first window.
pub fn init(settings: &Appearance, cx: &mut App) {
    let looks = of(settings);
    lapis_ui::init(cx, looks);
    cx.set_global(Applied(looks));
}

/// Applies the current appearance settings.
pub fn apply(cx: &mut App) {
    let looks = of(&services(cx).settings.read(cx).appearance);
    // Most settings changes do not affect the appearance.
    if cx.global::<Applied>().0 == looks {
        return;
    }
    cx.set_global(Applied(looks));
    if settings::is_open(cx) || onboarding::is_open(cx) {
        lapis_ui::fade_to_looks(cx, looks);
    } else {
        lapis_ui::set_looks(cx, looks);
    }
}

/// Previews a logo color while the user is still picking one. Only affects the
/// windows of lapis; the system icons change once the color is saved in the
/// settings.
pub fn try_logo(ground: Color, cx: &mut App) {
    let mut looks = cx.global::<Applied>().0;
    looks.logo.ground = Some(ground.0);
    cx.set_global(Applied(looks));
    lapis_ui::set_looks(cx, looks);
}

/// The logo for the system icons. Uses the saved color, not the previewed one.
pub fn logo(cx: &App) -> LogoPaint {
    let looks = match cx.try_global::<Services>() {
        Some(services) => of(&services.settings.read(cx).appearance),
        None => cx.global::<Applied>().0,
    };
    looks.logo()
}

/// Saves the light or dark mode in the settings.
pub fn set_mode(mode: AppearanceMode, cx: &mut App) {
    let theme = match mode {
        AppearanceMode::System => Theme::System,
        AppearanceMode::Dark => Theme::Dark,
        AppearanceMode::Light => Theme::Light,
    };
    settings::change(cx, |settings| settings.appearance.theme = theme);
}
