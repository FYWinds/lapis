//! What leads out of the window: folders and web pages that open in other
//! programs, and the dialog of the system for choosing a file.

use std::path::{Path, PathBuf};

use gpui::{App, AppContext as _, PathPromptOptions, Task};
use lapis_ui::{Toast, ToastTone, toast};

#[cfg(feature = "devtools")]
use crate::{fixtures::pretend, services::services};

/// Shows what is in a folder. One that was not needed so far is made.
pub fn open_folder(folder: PathBuf, cx: &App) {
    let made = {
        let folder = folder.clone();
        cx.background_spawn(async move { std::fs::create_dir_all(folder) })
    };
    cx.spawn(async move |cx| {
        let made = made.await;
        cx.update(|cx| match made {
            Ok(()) => {
                #[cfg(feature = "devtools")]
                if pretend(cx).stays_inside {
                    return note(&folder.to_string_lossy(), cx);
                }
                cx.open_with_system(&folder);
            }
            Err(error) => {
                log::warn!("a folder cannot be opened: {error}");
                let failed = Toast::new("打不开这个文件夹")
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
    #[cfg(feature = "devtools")]
    if pretend(cx).stays_inside {
        return note(&path.to_string_lossy(), cx);
    }
    cx.reveal_path(path);
}

/// Opens a page in the browser.
pub fn open_page(address: &str, cx: &App) {
    #[cfg(feature = "devtools")]
    if pretend(cx).stays_inside {
        return note(address, cx);
    }
    cx.open_url(address);
}

/// Writes down what would open now.
#[cfg(feature = "devtools")]
fn note(target: &str, cx: &App) {
    use std::io::Write as _;

    let notes = services(cx).engine.dir().join("opened.txt");
    let notes = std::fs::File::options()
        .create(true)
        .append(true)
        .open(notes);
    if let Err(error) = notes.and_then(|mut notes| writeln!(notes, "{target}")) {
        log::warn!("what would open cannot be noted: {error}");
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
    #[cfg(feature = "devtools")]
    if pretend(cx).stays_inside {
        let note = services(cx).engine.dir().join("pick.txt");
        return cx.background_spawn(async move {
            let text = std::fs::read_to_string(note).unwrap_or_default();
            let lines = text.lines().filter(|line| !line.is_empty());
            lines.map(PathBuf::from).collect()
        });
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
                    Toast::new("系统的选择窗口打不开").tone(ToastTone::Error),
                )
            });
            Vec::new()
        }
        // It went away with its window.
        Err(_) => Vec::new(),
    })
}
