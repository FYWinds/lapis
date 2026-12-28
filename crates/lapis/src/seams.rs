//! Hooks for development builds. In a release build they do nothing; the
//! development versions are in `dev/seams.rs`.

use std::path::PathBuf;

use gpui::{App, Empty, Task, Window, WindowOptions};
use lapis_experiments::{Experiments, registry};
use lapis_files::Space;
use lapis_store::UnfinishedEpisode;

use crate::app::updates::Load;
use crate::desktop::discord::Place;
use crate::engine::{
    Source,
    releases::{Found, Package, Trouble},
    setup::{Home, is_from_source},
};
use crate::pages::HomePast;
use crate::shell::route::Route;

pub fn source() -> Source {
    Source::Service
}

pub fn init(_: &Source, cx: &mut App) {
    cx.set_global(lapis_ui::ActiveExperiments(Experiments::new(registry::ALL)));
}

pub fn saved_route(_: &Source, _: &App) -> Option<Route> {
    None
}

pub fn set_route(_: Route, _: &mut App) {}

pub fn window_options(options: WindowOptions, _: &App) -> WindowOptions {
    options
}

pub fn attach_main_window(_: &mut Window, _: &mut App) {}

pub fn name_window(_: &'static str, _: &Window, _: &mut App) {}

pub fn begin_frame(_: &Window, _: &mut App) {}

pub fn count_frame(_: &Window, _: &mut App) {}

pub fn overlay(_: &App) -> Option<Empty> {
    None
}

/// Whether to redraw all views instead of using cached ones.
pub fn draws_all(_: &Window, _: &App) -> bool {
    false
}

/// Whether windows must stay in the background.
pub fn is_in_background() -> bool {
    false
}

/// The pointer position on the desktop to use instead of the real one.
pub fn cursor() -> Option<(i32, i32)> {
    None
}

pub fn takes_hotkeys() -> bool {
    true
}

/// The color of the taskbar to use instead of the one in the system settings.
pub fn is_taskbar_light(_: &App) -> Option<bool> {
    None
}

/// Whether to act as if a program were running in full screen.
pub fn is_covered(_: &App) -> bool {
    false
}

/// Whether this target must not be opened in another program.
pub fn keeps_inside(_: &str, _: &App) -> bool {
    false
}

/// The files to use instead of showing the system's file dialog.
pub fn picks(_: &App) -> Option<Task<Vec<PathBuf>>> {
    None
}

pub fn space(real: Space, _: &App) -> Space {
    real
}

/// Where to send the current track to Discord, for this application ID. `None`
/// disables it.
pub fn discord(application: &str, _: &App) -> Option<Place> {
    Some(Place::usual(application))
}

/// Mock listening history for a profile that has none yet.
pub fn past(_: &App) -> Option<(HomePast, Vec<UnfinishedEpisode>)> {
    None
}

/// The base URL of the GitHub API for update checks. `None` disables them.
pub fn releases() -> Option<String> {
    (!is_from_source()).then(|| "https://api.github.com".into())
}

/// Whether this copy can update itself.
pub fn updates_itself(_: &App) -> bool {
    Home::here().is_some()
}

/// A simulated result of the update check.
pub fn newest_release(_: &App) -> Option<Task<Result<Found, Trouble>>> {
    None
}

/// A simulated download of a release.
pub fn load_release(_: &Package, _: &App) -> Option<Load> {
    None
}

/// Whether updates are simulated, so that there is no new version to start.
pub fn is_update_made_up(_: &App) -> bool {
    false
}
