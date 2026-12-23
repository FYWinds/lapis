//! Where a development build steps into the app. In a release none of it does
//! anything; what a development build has instead is in `dev/seams.rs`.

use std::path::PathBuf;

use gpui::{App, Empty, Pixels, Task, Window, WindowOptions, px};
use lapis_experiments::{Experiments, registry};
use lapis_files::Space;
use lapis_store::UnfinishedEpisode;

use crate::app::updates::Load;
use crate::desktop::discord::Place;
use crate::engine::{
    Source,
    releases::{Found, Package, Trouble},
    setup::Home,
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

/// How much wider the main window is than the user has made it.
pub fn added_width(_: &Window, _: &App) -> Pixels {
    px(0.)
}

pub fn begin_frame(_: &Window, _: &mut App) {}

pub fn count_frame(_: &Window, _: &mut App) {}

pub fn overlay(_: &App) -> Option<Empty> {
    None
}

/// Whether every view is to be drawn again with the window.
pub fn draws_all(_: &App) -> bool {
    false
}

/// Whether nothing may come to the front.
pub fn is_in_background() -> bool {
    false
}

/// Where the pointer is to be taken for on the desktop.
pub fn cursor() -> Option<(i32, i32)> {
    None
}

pub fn takes_hotkeys() -> bool {
    true
}

/// Whether something is to be taken to fill the screen.
pub fn is_covered(_: &App) -> bool {
    false
}

/// Whether this must not open outside of the window.
pub fn keeps_inside(_: &str, _: &App) -> bool {
    false
}

/// What was chosen, if the system is not to be asked.
pub fn picks(_: &App) -> Option<Task<Vec<PathBuf>>> {
    None
}

pub fn space(real: Space, _: &App) -> Space {
    real
}

/// Where Discord is told what plays, as this application. `None` if nowhere.
pub fn discord(application: &str, _: &App) -> Option<Place> {
    Some(Place::usual(application))
}

/// What was heard on this machine, for a profile that has nothing yet.
pub fn past(_: &App) -> Option<(HomePast, Vec<UnfinishedEpisode>)> {
    None
}

/// Where new versions are asked for, if anywhere.
pub fn releases() -> Option<String> {
    Some("https://api.github.com".into())
}

/// Whether this copy gets new versions by itself.
pub fn updates_itself(_: &App) -> bool {
    Home::here().is_some()
}

/// What to take for the answer to that.
pub fn newest_release(_: &App) -> Option<Task<Result<Found, Trouble>>> {
    None
}

/// What to take for loading one.
pub fn load_release(_: &Package, _: &App) -> Option<Load> {
    None
}

/// Whether there is no other version to go over to.
pub fn is_update_made_up(_: &App) -> bool {
    false
}
