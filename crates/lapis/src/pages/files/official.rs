//! The download folder of the official client, which the user can keep using
//! instead of starting over in a new one.

use std::path::{Path, PathBuf};

use gpui::{App, SharedString, Task};
use lapis_ui::{Toast, ToastTone, toast};

use super::{dialogs, download_folder};
use crate::services::services;
use crate::text::files_transfers;
use crate::{onboarding, settings};

/// Whether downloads already go to this folder.
pub fn is_used(folder: &Path, cx: &App) -> bool {
    let key = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    key(&services(cx).engine.download_folder()) == key(folder)
}

/// Asks once, as soon as onboarding is over. Skipped if the user has already
/// chosen a folder.
pub fn ask_once(cx: &mut App) {
    onboarding::after(cx, |cx| {
        if !is_open_question(cx) {
            return;
        }
        let found = services(cx).engine.official_folder();
        cx.spawn(async move |cx| {
            let Some(folder) = found.await else {
                return;
            };
            cx.update(|cx| {
                if is_open_question(cx) && !is_used(&folder.path, cx) {
                    dialogs::ask_for_official(folder, cx);
                }
            });
        })
        .detach();
    });
}

fn is_open_question(cx: &App) -> bool {
    let settings = settings::now(cx);
    !settings.remembered.asked_for_folder && settings.downloads.folder.is_none()
}

pub fn was_asked(cx: &mut App) {
    settings::change(cx, |settings| settings.remembered.asked_for_folder = true);
}

/// Switches downloads to the folder, or returns why it cannot be used.
pub fn use_it(folder: PathBuf, cx: &App) -> Task<Result<(), SharedString>> {
    download_folder::try_folder(folder, cx)
}

/// Like [`use_it`], but shows the error in a toast.
pub fn start_using(folder: PathBuf, cx: &App) {
    say_why_not(use_it(folder, cx), cx);
}

/// Handles a switch: uses this folder, or goes back to the default one.
pub fn set_used(folder: PathBuf, used: bool, cx: &App) {
    let folder = match used {
        true => folder,
        false => services(cx).engine.usual_download_folder().to_path_buf(),
    };
    say_why_not(download_folder::try_quietly(folder, cx), cx);
}

fn say_why_not(used: Task<Result<(), SharedString>>, cx: &App) {
    cx.spawn(async move |cx| {
        if let Err(why) = used.await {
            let failed = Toast::new(files_transfers::bad_folder()).description(why);
            cx.update(|cx| toast(cx, failed.tone(ToastTone::Error)));
        }
    })
    .detach();
}
