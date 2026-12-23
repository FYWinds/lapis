//! Changing the download folder, and moving existing files to the new one.

use std::path::{Path, PathBuf};

use gpui::{App, SharedString, Task};
use lapis_files::{DownloadId, Failure, FailureKind, MoveState, check_folder};
use lapis_ui::{IconName, Toast, toast};

use super::{dialogs, shown};
use crate::app::outside::{self, Wanted};
use crate::services::services;
use crate::settings;
use crate::text::{common, files_downloads};

/// A folder the user has chosen, while they are asked about existing files.
#[derive(Clone)]
pub struct Choice {
    pub folder: PathBuf,
    /// The files that are currently outside this folder.
    pub files: Vec<DownloadId>,
    pub takes_along: bool,
}

/// Lets the user choose a folder. Returns the reason if it cannot be used.
pub fn choose(cx: &App) -> Task<Result<(), SharedString>> {
    let chosen = outside::choose(Wanted::Folder, files_downloads::choose_folder_use(), cx);
    cx.spawn(async move |cx| match chosen.await.pop() {
        Some(folder) => cx.update(|cx| try_folder(folder, cx)).await,
        None => Ok(()),
    })
}

/// Switches downloads to a folder, or returns why it cannot be used.
pub fn try_folder(folder: PathBuf, cx: &App) -> Task<Result<(), SharedString>> {
    cx.spawn(async move |cx| {
        check(&folder).await?;
        cx.update(|cx| take(folder, cx));
        Ok(())
    })
}

/// Like [`try_folder`], but without a dialog or toast, for places that already
/// show the change. Existing files stay where they are.
pub fn try_quietly(folder: PathBuf, cx: &App) -> Task<Result<(), SharedString>> {
    cx.spawn(async move |cx| {
        check(&folder).await?;
        cx.update(|cx| switch(folder, Vec::new(), cx));
        Ok(())
    })
}

async fn check(folder: &Path) -> Result<(), SharedString> {
    let refused = |why: &str| Err(files_downloads::refused_folder(shown(folder), why).into());
    if folder.parent().is_none() {
        return refused(files_downloads::root_of_disk());
    }
    if let Err(failure) = check_folder(folder.to_path_buf()).await {
        log::warn!("folder cannot be used for downloads: {}", failure.detail);
        return refused(trouble(&failure));
    }
    Ok(())
}

fn take(folder: PathBuf, cx: &mut App) {
    let engine = &services(cx).engine;
    if folder == engine.download_folder() {
        return;
    }
    let state = engine.downloads().state();
    let files = state.outside(&folder);
    if files.is_empty() {
        return go(folder, files, cx);
    }
    // Files that this app did not download may be used by another program, which
    // expects them at their current location.
    let has_found = state.files().iter().any(|file| file.is_found());
    let choice = Choice {
        folder,
        files,
        takes_along: !has_found,
    };
    dialogs::take_along(choice, cx);
}

/// Switches downloads to `folder` and moves `files` there.
pub fn go(folder: PathBuf, files: Vec<DownloadId>, cx: &mut App) {
    let before = services(cx).engine.download_folder();
    let place = shown(&folder);
    let said = match files.len() {
        0 => files_downloads::from_now_on(place),
        count => files_downloads::moving_to(count, place),
    };
    switch(folder, files.clone(), cx);
    let said = Toast::new(said).icon(IconName::Folder);
    let said = said.action(common::undo(), move |_, cx| {
        switch(before.clone(), files.clone(), cx);
    });
    toast(cx, said);
}

fn switch(folder: PathBuf, files: Vec<DownloadId>, cx: &mut App) {
    let usual = services(cx).engine.usual_download_folder();
    let chosen = (folder != usual).then(|| folder.clone());
    settings::change(cx, |settings| settings.downloads.folder = chosen);
    let mut watch = services(cx).engine.downloads().watch();
    cx.spawn(async move |cx| {
        loop {
            let is_over = cx.update(|cx| {
                let engine = &services(cx).engine;
                // Another folder was chosen in the meantime.
                if engine.download_folder() != folder {
                    return true;
                }
                // Retries and moves go to the current folder, so wait until the
                // switch has taken effect.
                let downloads = engine.downloads();
                let is_there = downloads.state().folder == folder;
                if is_there {
                    downloads.retry_all();
                    if !files.is_empty() {
                        downloads.move_files(files.clone());
                    }
                }
                is_there
            });
            if is_over || !watch.changed().await {
                return;
            }
        }
    })
    .detach();
}

/// Shows a toast when all files have been moved. If some could not be moved, the
/// result is kept for the pages to show.
pub fn follow_moves(cx: &App) {
    let mut watch = services(cx).engine.downloads().watch();
    cx.spawn(async move |cx| {
        while watch.changed().await {
            cx.update(|cx| {
                let downloads = services(cx).engine.downloads();
                let Some(moving) = downloads.state().moving.clone() else {
                    return;
                };
                if moving.state != MoveState::Done || !moving.failed.is_empty() {
                    return;
                }
                downloads.cancel_move();
                if moving.moved > 0 {
                    let said = Toast::new(files_downloads::moved(moving.moved));
                    toast(cx, said.icon(IconName::CircleCheck));
                }
            });
        }
    })
    .detach();
}

/// Describes what is wrong with the folder, or with a file being moved there.
pub fn trouble(failure: &Failure) -> &'static str {
    match failure.kind {
        FailureKind::NoFolder => files_downloads::folder_not_found(),
        FailureKind::NoPermission => files_downloads::no_permission(),
        FailureKind::DiskFull => files_downloads::disk_full(),
        FailureKind::InUse => files_downloads::in_use(),
        FailureKind::Damaged => files_downloads::damaged(),
        _ => files_downloads::disk_trouble(),
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::TestAppContext;
    use lapis_files::Item;
    use lapis_model::{CloudFile, Quality, SongId};

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn files_go_along_and_back_to_where_they_usually_are(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        // A small file, because the mock service sends slowly.
        let small = |song| {
            Item::Cloud(CloudFile {
                song,
                matched: true,
                name: "a.mp3".into(),
                size: 100_000,
                bitrate: 320_000,
                added_at: None,
            })
        };
        let songs = lapis_fixtures::picks(SongId(100_321), 1).songs;
        let items = songs.into_iter().map(small).collect();
        let usual = cx.update(|cx| {
            let engine = &services(cx).engine;
            // The download continues even if the returned future is dropped.
            drop(engine.downloads().add(items, Quality::Standard));
            engine.download_folder()
        });
        made_up::until(cx, "a file", |cx| {
            let state = services(cx).engine.downloads().state();
            !state.files().is_empty()
        });

        let is_in = |folder: &PathBuf, cx: &App| {
            let state = services(cx).engine.downloads().state();
            let is_quiet = state.moving.is_none() && state.elsewhere().is_empty();
            is_quiet && state.folder == *folder
        };
        let other = cx.read(|cx| services(cx).engine.dir().join("other"));
        std::fs::create_dir(&other).expect("failed to create the test folder");
        cx.update(|cx| take(other.clone(), cx));
        cx.run_until_parked();
        let chosen = |cx: &App| settings::now(cx).downloads.folder.clone();
        assert_eq!(cx.read(chosen), None, "the user is asked first");

        for folder in [other, usual] {
            let is_usual = cx.update(|cx| {
                let engine = &services(cx).engine;
                let files = engine.downloads().state().outside(&folder);
                let is_usual = folder == engine.usual_download_folder();
                go(folder.clone(), files, cx);
                is_usual
            });
            made_up::until(cx, "the move", |cx| is_in(&folder, cx));
            // The default folder is stored as `None`.
            assert_eq!(cx.read(chosen).is_none(), is_usual);
        }
    }
}
