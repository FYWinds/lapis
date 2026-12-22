//! What leads out of the window: folders and web pages that open in other
//! programs, and the dialog of the system for choosing a file.

use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, PathPromptOptions, Task};
use lapis_ui::{Toast, ToastTone, toast};

use crate::seams;
use crate::text::app as text;

/// Shows what is in a folder. One that was not needed so far is made.
pub fn open_folder(folder: PathBuf, cx: &App) {
    let made = {
        let folder = folder.clone();
        cx.background_spawn(async move { std::fs::create_dir_all(folder) })
    };
    cx.spawn(async move |cx| {
        let made = made.await;
        cx.update(|cx| match made {
            Ok(()) if seams::keeps_inside(&folder.to_string_lossy(), cx) => {}
            Ok(()) => cx.open_with_system(&folder),
            Err(error) => {
                log::warn!("a folder cannot be opened: {error}");
                let failed = Toast::new(text::folder_not_opened())
                    .description(folder.display().to_string())
                    .tone(ToastTone::Error);
                toast(cx, failed);
            }
        });
    })
    .detach();
}

/// Shows a file in the file manager.
pub fn reveal(path: &Path, cx: &App) {
    if !seams::keeps_inside(&path.to_string_lossy(), cx) {
        cx.reveal_path(path);
    }
}

/// Opens a page in the browser.
pub fn open_page(address: &str, cx: &App) {
    if !seams::keeps_inside(address, cx) {
        cx.open_url(address);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wanted {
    Folder,
    Folders,
    File,
    Files,
}

/// Has the user choose. `label` is on the button that does it. Nothing comes if
/// they did not.
pub fn choose(wanted: Wanted, label: &'static str, cx: &App) -> Task<Vec<PathBuf>> {
    if let Some(picked) = seams::picks(cx) {
        return picked;
    }
    let answer = cx.prompt_for_paths(PathPromptOptions {
        files: matches!(wanted, Wanted::File | Wanted::Files),
        directories: matches!(wanted, Wanted::Folder | Wanted::Folders),
        multiple: matches!(wanted, Wanted::Folders | Wanted::Files),
        prompt: Some(label.into()),
    });
    cx.spawn(async move |cx| match answer.await {
        Ok(Ok(chosen)) => chosen.unwrap_or_default(),
        Ok(Err(error)) => {
            log::error!("the system does not let one choose: {error}");
            cx.update(|cx| {
                toast(
                    cx,
                    Toast::new(text::no_file_dialog()).tone(ToastTone::Error),
                )
            });
            Vec::new()
        }
        // It went away with its window.
        Err(_) => Vec::new(),
    })
}
