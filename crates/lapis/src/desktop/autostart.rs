//! Starting together with the system. Windows keeps a list of what to start,
//! and beside it what the user has turned off in the task manager.

use gpui::{App, AppContext as _, AsyncApp, BorrowAppContext as _, Global, Task};
use lapis_ui::{Toast, ToastTone, toast};
use windows_registry::{CURRENT_USER, Key, Result};

use crate::engine::setup::Home;
use crate::services::services;
use crate::text::{app, desktop};

const LIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// By the same names as in the list. An odd first byte means turned off.
const TURNED_OFF: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
/// Tells such a start from the ones the user makes.
const BY_SYSTEM: &str = "--autostart";

/// Whether it was the system that started this.
pub fn is_by_system() -> bool {
    std::env::args_os().skip(1).any(|it| it == BY_SYSTEM)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    On,
    Off,
    TurnedOff,
}

/// What starts this program. It stays the same when a new version takes over.
fn command() -> std::io::Result<String> {
    let program = std::env::current_exe()?;
    Ok(format!("\"{}\" {BY_SYSTEM}", program.display()))
}

/// Takes this program off the list, whatever it is called there.
pub fn forget() -> Result<()> {
    forget_command(CURRENT_USER, &command()?)
}

fn forget_command(root: &Key, command: &str) -> Result<()> {
    let list = root.create(LIST)?;
    let names = list.values()?.filter_map(|(name, value)| {
        let is_it = String::try_from(value).is_ok_and(|it| it == command);
        is_it.then_some(name)
    });
    for name in names.collect::<Vec<_>>() {
        let entry = Entry {
            name,
            command: command.to_owned(),
        };
        entry.set(root, false)?;
    }
    Ok(())
}

/// Lapis in the list.
#[derive(Clone)]
struct Entry {
    name: String,
    command: String,
}

impl Entry {
    /// Lapis with other data is another one, and so is a development build.
    fn new(cx: &App) -> std::io::Result<Self> {
        let mut name = if Home::here().and_then(Home::data).is_some() {
            "lapis-portable".to_owned()
        } else {
            let dir = services(cx).engine.dir().file_name().unwrap_or_default();
            dir.to_string_lossy().into_owned()
        };
        if cfg!(feature = "devtools") {
            name.push_str("-dev");
        }
        let command = command()?;
        Ok(Self { name, command })
    }

    /// Has the system find it where it is now. Whether it is started stays as
    /// it is.
    fn follow_move(&self, root: &Key) -> Result<()> {
        let list = root.create(LIST)?;
        match list.get_string(&self.name) {
            Ok(command) if command != self.command => list.set_string(&self.name, &self.command),
            _ => Ok(()),
        }
    }

    fn state(&self, root: &Key) -> State {
        // One for a program that is somewhere else now starts nothing.
        let is_listed = root
            .open(LIST)
            .and_then(|list| list.get_string(&self.name))
            .is_ok_and(|command| command == self.command);
        if !is_listed {
            return State::Off;
        }
        let choice = root
            .open(TURNED_OFF)
            .and_then(|choices| choices.get_value(&self.name));
        match choice {
            Ok(choice) if choice.first().is_some_and(|byte| byte & 1 == 1) => State::TurnedOff,
            _ => State::On,
        }
    }

    fn set(&self, root: &Key, on: bool) -> Result<()> {
        let forget = |path| {
            let key = root.create(path)?;
            match key.get_value(&self.name) {
                Ok(_) => key.remove_value(&self.name),
                Err(_) => Ok(()),
            }
        };
        // What is chosen in lapis is the later word on it.
        forget(TURNED_OFF)?;
        if on {
            root.create(LIST)?.set_string(&self.name, &self.command)
        } else {
            forget(LIST)
        }
    }
}

pub struct Autostart {
    entry: Entry,
    /// What the system does, as far as it is known here.
    is_on: bool,
    is_turned_off: bool,
    work: Option<Task<()>>,
}

impl Global for Autostart {}

/// Call once, when there are services.
pub fn start(cx: &mut App) {
    let entry = match Entry::new(cx) {
        Ok(entry) => entry,
        Err(error) => return log::error!("where is this program? {error}"),
    };
    let settings = services(cx).settings.clone();
    let is_on = settings.read(cx).system.autostart;
    if is_on {
        let entry = entry.clone();
        cx.background_spawn(async move {
            if let Err(error) = entry.follow_move(CURRENT_USER) {
                log::warn!("the system may start lapis from where it was: {error}");
            }
        })
        .detach();
    }
    cx.set_global(Autostart {
        entry,
        is_on,
        is_turned_off: false,
        work: None,
    });
    cx.observe(&settings, |_, cx| follow(cx)).detach();
}

/// Whether the task manager keeps the system from starting lapis.
pub fn is_turned_off(cx: &App) -> bool {
    cx.try_global::<Autostart>()
        .is_some_and(|it| it.is_turned_off)
}

fn is_wanted(cx: &App) -> bool {
    services(cx).settings.read(cx).system.autostart
}

/// Has the system do what the setting says.
fn follow(cx: &mut App) {
    let wanted = is_wanted(cx);
    let autostart = cx.global::<Autostart>();
    if autostart.work.is_some() || autostart.is_on == wanted {
        return;
    }
    let work = cx.spawn(async move |cx| {
        while let Some((entry, on)) = cx.update(|cx| {
            let wanted = is_wanted(cx);
            let autostart = cx.global::<Autostart>();
            (autostart.is_on != wanted).then(|| (autostart.entry.clone(), wanted))
        }) {
            let written = cx.background_spawn(async move { entry.set(CURRENT_USER, on) });
            if let Err(error) = written.await {
                log::error!("the list of what is started cannot be changed: {error}");
                cx.update(|cx| {
                    let failed =
                        Toast::new(app::not_changed()).description(desktop::autostart_refused());
                    toast(cx, failed.tone(ToastTone::Error));
                });
                learn(true, cx).await;
                break;
            }
            cx.update_global(|autostart: &mut Autostart, _| {
                autostart.is_on = on;
                autostart.is_turned_off = false;
            });
        }
        cx.update_global(|autostart: &mut Autostart, _| autostart.work = None);
    });
    cx.global_mut::<Autostart>().work = Some(work);
}

/// Looks what the system does: it can be changed in other places.
pub fn look(cx: &mut App) {
    let is_free = |autostart: &Autostart| autostart.work.is_none();
    if !cx.try_global().is_some_and(is_free) {
        return;
    }
    let work = cx.spawn(async move |cx| {
        learn(false, cx).await;
        cx.update(|cx| {
            cx.global_mut::<Autostart>().work = None;
            // For what was chosen meanwhile.
            follow(cx);
        });
    });
    cx.global_mut::<Autostart>().work = Some(work);
}

/// Takes over into the settings what the system does. Not over what the user
/// has chosen since it was asked for, unless that `has_failed`.
async fn learn(has_failed: bool, cx: &mut AsyncApp) {
    let entry = cx.read_global(|autostart: &Autostart, _| autostart.entry.clone());
    let state = cx.background_spawn(async move { entry.state(CURRENT_USER) });
    let state = state.await;
    cx.update(|cx| {
        let is_on = state == State::On;
        let was_on = cx.update_global(|autostart: &mut Autostart, _| {
            autostart.is_turned_off = state == State::TurnedOff;
            std::mem::replace(&mut autostart.is_on, is_on)
        });
        let wanted = is_wanted(cx);
        if wanted != is_on && (has_failed || wanted == was_on) {
            crate::settings::change(cx, |settings| settings.system.autostart = is_on);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_manager_has_a_say_and_lapis_the_later_one() -> Result<()> {
        let path = format!(r"Software\lapis-test-{}", std::process::id());
        let root = CURRENT_USER.create(&path)?;
        let entry = Entry {
            name: "lapis".into(),
            command: r#""C:\lapis.exe" --autostart"#.into(),
        };
        assert_eq!(entry.state(&root), State::Off);
        entry.set(&root, true)?;
        assert_eq!(entry.state(&root), State::On);

        let turn = |byte: u8| {
            let choice = [byte, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
            let choices = root.create(TURNED_OFF)?;
            choices.set_bytes(&entry.name, windows_registry::Type::Bytes, &choice)
        };
        turn(3)?;
        assert_eq!(entry.state(&root), State::TurnedOff);
        turn(2)?;
        assert_eq!(entry.state(&root), State::On);
        turn(3)?;
        entry.set(&root, true)?;
        assert_eq!(entry.state(&root), State::On);

        let moved = Entry {
            command: r#""D:\lapis.exe" --autostart"#.into(),
            ..entry.clone()
        };
        assert_eq!(moved.state(&root), State::Off);
        turn(3)?;
        moved.follow_move(&root)?;
        assert_eq!(moved.state(&root), State::TurnedOff);
        entry.follow_move(&root)?;
        forget_command(&root, &moved.command)?;
        assert_eq!(entry.state(&root), State::TurnedOff);
        forget_command(&root, &entry.command)?;
        assert_eq!(entry.state(&root), State::Off);
        entry.follow_move(&root)?;
        assert_eq!(entry.state(&root), State::Off);

        entry.set(&root, true)?;
        entry.set(&root, false)?;
        assert_eq!(entry.state(&root), State::Off);
        assert!(root.open(LIST)?.get_string(&entry.name).is_err());
        entry.set(&root, false)?;
        CURRENT_USER.remove_tree(&path)
    }
}
