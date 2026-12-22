//! What the keys do in the main window.

use std::rc::Rc;
use std::time::Duration;

use gpui::{App, KeyBinding, KeyBindingContextPredicate, actions};
use lapis_store::settings::{Action, Reach, Shortcut, Shortcuts};

actions!(
    lapis,
    [
        GoBack,
        GoForward,
        FocusSearch,
        PlayPause,
        Previous,
        Next,
        VolumeUp,
        VolumeDown,
        Like,
        DesktopLyrics,
        OpenPlayer,
        ToggleQueue,
        OpenSettings,
        LeapBack,
        LeapOn,
    ]
);

/// The context of the shell. The keys count wherever nothing inside of it has
/// a use for them.
pub const SHELL: &str = "Shell";

/// How far an arrow jumps in a song.
pub const STEP: Duration = Duration::from_secs(5);

/// As gpui writes it.
fn keystroke(shortcut: &Shortcut) -> String {
    let mut text = String::new();
    let held = [
        (shortcut.ctrl, "ctrl-"),
        (shortcut.alt, "alt-"),
        (shortcut.shift, "shift-"),
        (shortcut.win, "win-"),
    ];
    for (_, name) in held.into_iter().filter(|(is_held, _)| *is_held) {
        text.push_str(name);
    }
    text.push_str(&shortcut.key.to_lowercase());
    text
}

/// Call once; the keys work in every window that shows the shell.
pub fn bind(shortcuts: &Shortcuts, cx: &mut App) {
    let shell = KeyBindingContextPredicate::parse(SHELL).expect("a name is a context");
    let shell = Rc::new(shell);
    let bindings: Vec<_> = Action::ALL
        .into_iter()
        .filter_map(|action| {
            let does: Box<dyn gpui::Action> = match action {
                Action::PlayPause => Box::new(PlayPause),
                Action::Previous => Box::new(Previous),
                Action::Next => Box::new(Next),
                Action::VolumeUp => Box::new(VolumeUp),
                Action::VolumeDown => Box::new(VolumeDown),
                Action::Like => Box::new(Like),
                Action::DesktopLyrics => Box::new(DesktopLyrics),
                Action::NowPlaying => Box::new(OpenPlayer),
                Action::Queue => Box::new(ToggleQueue),
                Action::Search => Box::new(FocusSearch),
                Action::Back => Box::new(GoBack),
                Action::Forward => Box::new(GoForward),
                Action::Settings => Box::new(OpenSettings),
                // A window that is in front is not brought there.
                Action::ToggleWindow => return None,
            };
            let keys = keystroke(shortcuts.get(action, Reach::App)?);
            KeyBinding::load(&keys, does, Some(shell.clone()), false, None, cx)
                .inspect_err(|error| log::warn!("{keys} does nothing: {error}"))
                .ok()
        })
        .collect();
    cx.bind_keys(bindings);
    cx.bind_keys([
        KeyBinding::new("left", LeapBack, Some(SHELL)),
        KeyBinding::new("right", LeapOn, Some(SHELL)),
    ]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shortcut_there_can_be_is_one_for_gpui() {
        for key in Shortcut::KEYS {
            let shortcut: Shortcut = format!("Ctrl+Alt+{key}").parse().expect("a known key");
            let text = keystroke(&shortcut);
            let read = gpui::Keystroke::parse_with_os(&text, gpui::OperatingSystem::Windows).ok();
            let read = read.expect("gpui reads it");
            assert!(read.modifiers.control && read.modifiers.alt);
        }
        let comma: Shortcut = "Ctrl+,".parse().expect("a known key");
        assert_eq!(keystroke(&comma), "ctrl-,");
    }
}
