//! Opens the links of the music website that are meant for the official client. The
//! official client registers for them for all users of the computer. An entry of
//! the current user takes precedence, and removing it undoes the change.

use std::{io, path::Path};

use gpui::{App, AppContext as _};
use lapis_ui::{Toast, ToastTone, toast};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows_registry::{CURRENT_USER, Key, Result};

use crate::links::SCHEME;
use crate::services::services;
use crate::text::{app, desktop as text};

const CLASSES: &str = r"Software\Classes";
const COMMAND: &str = r"shell\open\command";

/// The command line to register. The path does not change with updates.
fn command() -> io::Result<String> {
    let program = std::env::current_exe()?;
    Ok(format!("\"{}\" \"%1\"", program.display()))
}

fn registered(classes: &Key) -> Option<String> {
    let entry = classes.open(format!(r"{SCHEME}\{COMMAND}")).ok()?;
    entry.get_string("").ok()
}

/// Whether the program in a command line still exists.
fn is_there(command: &str) -> bool {
    let program = command.strip_prefix('"').and_then(|it| it.split_once('"'));
    program.is_some_and(|(program, _)| Path::new(program).is_file())
}

/// Returns whether anything had to be changed.
fn set(classes: &Key, command: &str, on: bool) -> Result<bool> {
    let is_ours = registered(classes).is_some_and(|it| it == command);
    if is_ours == on {
        return Ok(false);
    }
    if on {
        let entry = classes.create(SCHEME)?;
        entry.set_string("", "URL:lapis")?;
        entry.set_string("URL Protocol", "")?;
        entry.create(COMMAND)?.set_string("", command)?;
    } else {
        classes.remove_tree(SCHEME)?;
    }
    Ok(true)
}

fn apply(on: bool) -> Result<()> {
    if set(&CURRENT_USER.create(CLASSES)?, &command()?, on)? {
        // SAFETY: this event has no items.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
    Ok(())
}

/// Whether another program has registered itself for the current user since lapis
/// did.
fn is_taken() -> bool {
    let classes = CURRENT_USER.open(CLASSES).ok();
    let now = classes.and_then(|classes| registered(&classes));
    let ours = command().ok();
    now.is_some_and(|now| Some(&now) != ours.as_ref() && is_there(&now))
}

/// Removes the registration.
pub fn forget() -> Result<()> {
    apply(false)
}

fn is_wanted(cx: &App) -> bool {
    services(cx).settings.read(cx).system.web_links
}

/// Call once, after the services are set up.
pub fn start(cx: &mut App) {
    let settings = services(cx).settings.clone();
    let mut is_on = is_wanted(cx);
    if is_on {
        // The program may have moved.
        cx.spawn(async move |cx| {
            if cx.background_spawn(async { is_taken() }).await {
                cx.update(turn_off);
            } else {
                register(true, cx).await;
            }
        })
        .detach();
    }
    cx.observe(&settings, move |_, cx| {
        let wanted = is_wanted(cx);
        if std::mem::replace(&mut is_on, wanted) != wanted {
            cx.spawn(async move |cx| register(wanted, cx).await)
                .detach();
        }
    })
    .detach();
}

async fn register(on: bool, cx: &mut gpui::AsyncApp) {
    let applied = cx.background_spawn(async move { apply(on) }).await;
    if let Err(error) = applied {
        log::error!("cannot change the registration for links: {error}");
        cx.update(|cx| {
            let failed = Toast::new(app::not_changed()).description(text::web_links_refused());
            toast(cx, failed.tone(ToastTone::Error));
            if on {
                turn_off(cx);
            }
        });
    }
}

fn turn_off(cx: &mut App) {
    crate::settings::change(cx, |settings| settings.system.web_links = false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_its_own_registration_is_removed() -> Result<()> {
        let path = format!(r"Software\lapis-test-links-{}", std::process::id());
        let classes = CURRENT_USER.create(&path)?;
        let (ours, theirs) = (r#""C:\lapis.exe" "%1""#, r#""C:\other.exe" "%1""#);
        assert!(!set(&classes, ours, false)?);
        assert!(set(&classes, ours, true)?);
        assert!(!set(&classes, ours, true)?);
        assert_eq!(registered(&classes).as_deref(), Some(ours));
        assert_eq!(classes.open(SCHEME)?.get_string("URL Protocol")?, "");
        set(&classes, theirs, true)?;
        set(&classes, ours, false)?;
        assert_eq!(registered(&classes).as_deref(), Some(theirs));
        set(&classes, theirs, false)?;
        assert!(classes.open(SCHEME).is_err());
        CURRENT_USER.remove_tree(&path)
    }

    #[test]
    fn a_program_is_found_in_its_command_line() -> io::Result<()> {
        assert!(is_there(&command()?));
        assert!(!is_there(r#""C:\nowhere\lapis.exe" "%1""#));
        assert!(!is_there(""));
        Ok(())
    }
}
