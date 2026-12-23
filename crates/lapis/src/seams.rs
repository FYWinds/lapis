//! Where a development build steps into the app. In a release none of it does
//! anything; what a development build has instead is in `dev/seams.rs`.

use std::path::PathBuf;

use async_channel::Receiver;
use gpui::{App, Empty, Task, Window, WindowBounds, WindowOptions};
use lapis_experiments::{Experiments, registry};
use lapis_files::Space;
use lapis_store::UnfinishedEpisode;

use crate::app::updates::Release;
use crate::desktop::discord::Place;
use crate::engine::Source;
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

pub fn saved_bounds(_: &App) -> Option<WindowBounds> {
    None
}

pub fn set_route(_: Route, _: &mut App) {}

pub fn window_options(options: WindowOptions, _: &App) -> WindowOptions {
    options
}

pub fn attach_main_window(_: &mut Window, _: &mut App) {}

pub fn name_window(_: &'static str, _: &Window, _: &mut App) {}

pub fn keep_frame(_: &Window, _: &mut App) {}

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
pub fn discord(application: Option<&str>, _: &App) -> Option<Place> {
    application.map(Place::usual)
}

/// What was heard on this machine, for a profile that has nothing yet.
pub fn past(_: &App) -> Option<(HomePast, Vec<UnfinishedEpisode>)> {
    None
}

/// Whether there is a place that new versions are published at.
pub fn has_releases(_: &App) -> bool {
    false
}

/// Asks for the newest version, if it is not this one. `None` as there is no
/// place yet that they are published at.
pub fn newest_release(_: &App) -> Option<Task<Result<Option<Release>, ()>>> {
    None
}

/// Loads a version. Says how much of it is there, from 0 to 1, until all is.
pub fn load_release(_: &Release, _: &App) -> Receiver<f32> {
    async_channel::bounded(1).1
}
