//! Hooks for development builds. Release builds use the functions of the same
//! name in `seams.rs` next to `main.rs`, which do nothing.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, AppContext as _, Task};
use lapis_files::Space;
use lapis_store::UnfinishedEpisode;

pub use lapis_devtools::{
    attach_main_window, begin_frame, count_frame, cursor, is_in_background, name_window, overlay,
    watches_components as draws_all, window_options,
};

use super::{
    MadeUp,
    machine::{Releases, pretend},
};
use crate::app::updates::Load;
use crate::desktop::discord::Place;
use crate::engine::{
    Source,
    changes::sections,
    releases::{Found, News, Package, Progress, Release, Trouble},
    setup::Home,
};
use crate::pages::HomePast;
use crate::services::services;
use crate::shell::route::Route;

pub use super::{init, source};

/// The page that was open when the program last exited.
pub fn saved_route(source: &Source, cx: &App) -> Option<Route> {
    // Only restored with mock data: its page IDs do not exist in the service.
    let is_made_up = matches!(source, Source::MadeUp { .. });
    let saved = lapis_devtools::saved_route(cx).filter(|_| is_made_up)?;
    Route::from_id(&saved)
}

pub fn set_route(route: Route, cx: &mut App) {
    lapis_devtools::set_route(cx, &route.id());
}

/// Whether to register global hotkeys. Not in the background, because somebody
/// may be using the computer at the same time.
pub fn takes_hotkeys() -> bool {
    !is_in_background() || std::env::var_os("LAPIS_DEV_HOTKEYS").is_some()
}

/// The color of the taskbar to use instead of the one in the system settings.
pub fn is_taskbar_light(cx: &App) -> Option<bool> {
    pretend(cx).is_taskbar_light
}

/// Whether to act as if a program were running in full screen.
pub fn is_covered(cx: &App) -> bool {
    pretend(cx).is_covered
}

/// Whether this target must not be opened in another program. If so, it is
/// written to `opened.txt` instead.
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
        log::warn!("cannot write opened.txt: {error}");
    }
    true
}

/// The files listed in `pick.txt`, instead of showing the system's file dialog.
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

/// Where to send the current track to Discord, for this application ID. `None`
/// disables it. `LAPIS_DEV_DISCORD_ID` overrides the application ID, and
/// `LAPIS_DEV_DISCORD_PIPE` the pipe name without its number. Mock data is only
/// sent if a pipe name is set.
pub fn discord(application: &str, cx: &App) -> Option<Place> {
    let named = std::env::var("LAPIS_DEV_DISCORD_ID").ok();
    let usual = Place::usual(named.as_deref().unwrap_or(application));
    match std::env::var("LAPIS_DEV_DISCORD_PIPE") {
        Ok(pipe) => Some(Place { pipe, ..usual }),
        Err(_) => (!cx.has_global::<MadeUp>()).then_some(usual),
    }
}

/// Mock listening history for a profile that has none yet.
pub fn past(cx: &App) -> Option<(HomePast, Vec<UnfinishedEpisode>)> {
    let MadeUp(backend) = cx.try_global()?;
    let (lists, days, top, episodes) = backend.has_past().then(lapis_fixtures::past)?;
    Some((HomePast { lists, days, top }, episodes))
}

/// The base URL for update checks, from `LAPIS_DEV_RELEASES`. The server must
/// respond like the GitHub API. `None` disables the checks.
pub fn releases() -> Option<String> {
    std::env::var("LAPIS_DEV_RELEASES").ok()
}

/// Whether this copy can update itself.
pub fn updates_itself(cx: &App) -> bool {
    let releases = pretend(cx).releases;
    releases.map_or(Home::here().is_some(), |it| it != Releases::Elsewhere)
}

/// A simulated result of the update check.
pub fn newest_release(cx: &App) -> Option<Task<Result<Found, Trouble>>> {
    let releases = pretend(cx).releases?;
    let timer = cx.background_executor().timer(Duration::from_millis(1_100));
    let is_ours = releases != Releases::Elsewhere;
    Some(cx.background_spawn(async move {
        timer.await;
        match releases {
            Releases::Unreachable => Err(Trouble::Offline),
            Releases::None => Ok(Found::Nothing),
            Releases::Newest => Ok(Found::Newest),
            Releases::New | Releases::Breaks | Releases::Elsewhere => {
                let news = |version: &str, published_on: &str, text| News {
                    version: version.into(),
                    published_on: published_on.into(),
                    sections: sections(text),
                };
                Ok(Found::New(Arc::new(Release {
                    news: news("0.3.0", "2027-01-10", NEWS),
                    before: vec![news("0.2.0", "2026-12-19", NEWS_BEFORE)],
                    page: "https://example.com/releases/0.3.0".into(),
                    package: is_ours.then(|| Package::made_up(38 << 20)),
                })))
            }
        }
    }))
}

const NEWS: &str = "\
### 新功能
- **lyrics:** Show translations in the desktop lyrics
- **sound:** Keep presets of the equalizer
### 修复
- **sound:** Play on after the output device has changed";
const NEWS_BEFORE: &str = "\
### 修复
- **ui:** Restore the window where it was
### 性能
- Open large playlists faster";

/// A simulated download of a release.
pub fn load_release(package: &Package, cx: &App) -> Option<Load> {
    let breaks = pretend(cx).releases? == Releases::Breaks;
    let (tell, progress) = async_channel::bounded(1);
    let executor = cx.background_executor().clone();
    let size = package.size();
    let work = async move {
        for step in 1..=12 {
            if breaks && step == 8 {
                return Err(Trouble::Offline);
            }
            let loaded = size / 12 * step;
            // Fails if the receiver is gone.
            let _ = tell.send(Progress { size, loaded }).await;
            executor.timer(Duration::from_millis(160)).await;
        }
        Ok(())
    };
    Some(Load {
        progress,
        done: cx.background_spawn(work),
    })
}

/// Whether updates are simulated, so that there is no new version to start.
pub fn is_update_made_up(cx: &App) -> bool {
    pretend(cx).releases.is_some()
}
