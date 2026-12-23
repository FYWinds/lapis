//! Where a development build steps into the app. A release has the same
//! functions, in `seams.rs` beside `main.rs`, and there they do nothing.

use std::{path::PathBuf, time::Duration};

use async_channel::Receiver;
use gpui::{App, AppContext as _, Task, WindowBounds};
use lapis_files::Space;
use lapis_store::UnfinishedEpisode;

pub use lapis_devtools::{
    attach_main_window, begin_frame, count_frame, cursor, is_in_background, keep_frame,
    name_window, overlay, watches_components as draws_all, window_options,
};

use super::{
    MadeUp,
    machine::{Releases, pretend},
};
use crate::app::updates::Release;
use crate::desktop::discord::Place;
use crate::engine::Source;
use crate::pages::HomePast;
use crate::services::services;
use crate::shell::route::Route;

pub use super::{init, source};

/// The page that was open when the last run ended.
pub fn saved_route(source: &Source, cx: &App) -> Option<Route> {
    // Made-up pages mean nothing to the service, and the other way round.
    let is_made_up = matches!(source, Source::MadeUp { .. });
    let saved = lapis_devtools::saved_route(cx).filter(|_| is_made_up)?;
    Route::from_id(&saved)
}

pub fn saved_bounds(cx: &App) -> Option<WindowBounds> {
    lapis_devtools::saved_window_bounds(cx)
}

pub fn set_route(route: Route, cx: &mut App) {
    lapis_devtools::set_route(cx, &route.id());
}

/// Whoever uses the computer meanwhile wants their keys for themselves.
pub fn takes_hotkeys() -> bool {
    !is_in_background() || std::env::var_os("LAPIS_DEV_HOTKEYS").is_some()
}

/// Whether something is to be taken to fill the screen.
pub fn is_covered(cx: &App) -> bool {
    pretend(cx).is_covered
}

/// Writes down what would leave the window, if nothing is to.
pub fn keeps_inside(target: &str, cx: &App) -> bool {
    use std::io::Write as _;

    if !pretend(cx).stays_inside {
        return false;
    }
    let notes = services(cx).engine.dir().join("opened.txt");
    let notes = std::fs::File::options()
        .create(true)
        .append(true)
        .open(notes);
    if let Err(error) = notes.and_then(|mut notes| writeln!(notes, "{target}")) {
        log::warn!("what would open cannot be noted: {error}");
    }
    true
}

/// What was chosen, if the system is not to be asked.
pub fn picks(cx: &App) -> Option<Task<Vec<PathBuf>>> {
    if !pretend(cx).stays_inside {
        return None;
    }
    let note = services(cx).engine.dir().join("pick.txt");
    Some(cx.background_spawn(async move {
        let text = std::fs::read_to_string(note).unwrap_or_default();
        let lines = text.lines().filter(|line| !line.is_empty());
        lines.map(PathBuf::from).collect()
    }))
}

pub fn space(real: Space, cx: &App) -> Space {
    let free = if pretend(cx).disk_is_full {
        800 << 20
    } else {
        real.free
    };
    Space { free, ..real }
}

/// Where Discord is told what plays, as this application. `None` if nowhere.
/// `LAPIS_DEV_DISCORD_ID` names another application, and
/// `LAPIS_DEV_DISCORD_PIPE` what the pipe is called before its number. What is
/// made up only goes to a pipe that was named.
pub fn discord(application: Option<&str>, cx: &App) -> Option<Place> {
    let named = std::env::var("LAPIS_DEV_DISCORD_ID").ok();
    let usual = Place::usual(named.or_else(|| application.map(Into::into))?);
    match std::env::var("LAPIS_DEV_DISCORD_PIPE") {
        Ok(pipe) => Some(Place { pipe, ..usual }),
        Err(_) => (!cx.has_global::<MadeUp>()).then_some(usual),
    }
}

/// What was heard on this machine, for a profile that has nothing yet.
pub fn past(cx: &App) -> Option<(HomePast, Vec<UnfinishedEpisode>)> {
    let MadeUp(backend) = cx.try_global()?;
    let (lists, days, top, episodes) = backend.has_past().then(lapis_fixtures::past)?;
    Some((HomePast { lists, days, top }, episodes))
}

/// Whether there is a place that new versions are published at.
pub fn has_releases(cx: &App) -> bool {
    pretend(cx).releases.is_some()
}

/// Asks for the newest version, if it is not this one. `None` if there is no
/// place that they are published at.
pub fn newest_release(cx: &App) -> Option<Task<Result<Option<Release>, ()>>> {
    let releases = pretend(cx).releases?;
    let timer = cx.background_executor().timer(Duration::from_millis(1_100));
    Some(cx.background_spawn(async move {
        timer.await;
        match releases {
            Releases::Unreachable => Err(()),
            Releases::Newest => Ok(None),
            Releases::New => Ok(Some(Release {
                version: "0.2.0".into(),
                published_on: "2026-12-19".into(),
                size: 38 << 20,
                changes: vec![
                    "桌面歌词可以显示翻译".into(),
                    "均衡器可以存自己的预设".into(),
                    "修好了换输出设备时偶尔没有声音".into(),
                ],
            })),
        }
    }))
}

/// Loads a version. Says how much of it is there, from 0 to 1, until all is.
pub fn load_release(_: &Release, cx: &App) -> Receiver<f32> {
    let (tell, told) = async_channel::bounded(1);
    let executor = cx.background_executor().clone();
    let work = async move {
        for step in 0..12_u8 {
            // Nobody waits any more.
            if tell.send(f32::from(step) * 0.09).await.is_err() {
                return;
            }
            executor.timer(Duration::from_millis(160)).await;
        }
    };
    cx.background_spawn(work).detach();
    told
}
