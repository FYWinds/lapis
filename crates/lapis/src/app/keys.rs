//! What the keys do in the main window, and which keys the user may have for
//! it.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Keystroke, NoAction,
    actions,
};
use lapis_store::Settings;
use lapis_store::settings::{Action, Reach, Shortcut, Shortcuts};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MAPVK_VK_TO_CHAR, MapVirtualKeyW, VIRTUAL_KEY, VkKeyScanW,
};

use crate::text::app as text;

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
        ScaleUp,
        ScaleDown,
        ScaleBack,
    ]
);

/// The context of the shell. The keys count wherever nothing inside of it has
/// a use for them.
pub const SHELL: &str = "Shell";
/// That of the whole main window, for keys that count beside the shell as well.
pub const WINDOW: &str = "Window";

/// Sets the keys the user can choose apart from all the others.
const CHOSEN: KeyBindingMetaIndex = KeyBindingMetaIndex(1);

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

fn action(action: Action) -> Option<Box<dyn gpui::Action>> {
    Some(match action {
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
    })
}

struct Bound(Arc<Settings>);

impl Global for Bound {}

/// Has the keys do what the settings say, in every window that shows the
/// shell. Cheap when they are the same as before.
pub fn bind(settings: Arc<Settings>, cx: &mut App) {
    let before = cx.try_global::<Bound>();
    if before.is_some_and(|before| before.0.shortcuts == settings.shortcuts) {
        return;
    }
    let chosen = chosen(&settings.shortcuts, cx);
    if before.is_none() {
        cx.bind_keys([
            KeyBinding::new("left", LeapBack, Some(SHELL)),
            KeyBinding::new("right", LeapOn, Some(SHELL)),
            // The number pad writes the same. With Shift the equals sign is a
            // plus on many keyboards; it need not be held.
            KeyBinding::new("ctrl-=", ScaleUp, Some(WINDOW)),
            KeyBinding::new("ctrl-+", ScaleUp, Some(WINDOW)),
            KeyBinding::new("ctrl--", ScaleDown, Some(WINDOW)),
            KeyBinding::new("ctrl-0", ScaleBack, Some(WINDOW)),
        ]);
    }
    // A single one cannot be taken away.
    let others: Vec<_> = (cx.key_bindings().borrow().bindings())
        .filter(|binding| binding.meta() != Some(CHOSEN))
        .cloned()
        .collect();
    cx.clear_key_bindings();
    // The later one counts where two have the same keys.
    cx.bind_keys(others.into_iter().chain(chosen));
    cx.set_global(Bound(settings));
}

fn chosen(shortcuts: &Shortcuts, cx: &App) -> Vec<KeyBinding> {
    let context = |name| {
        let context = KeyBindingContextPredicate::parse(name).expect("a name is a context");
        Rc::new(context)
    };
    let (shell, field) = (context(SHELL), context(lapis_ui::focus::INPUT));
    let mut bindings = Vec::new();
    for which in Action::ALL {
        let (Some(does), Some(shortcut)) = (action(which), shortcuts.get(which, Reach::App)) else {
            continue;
        };
        let keys = keystroke(shortcut);

        let load = |does, context| KeyBinding::load(&keys, does, Some(context), false, None, cx);
        match load(does, shell.clone()) {
            Ok(binding) => bindings.push(binding.with_meta(CHOSEN)),
            Err(error) => {
                log::warn!("{keys} does nothing: {error}");
                continue;
            }
        }
        // In a field it is for typing.
        if types(shortcut)
            && let Ok(binding) = load(Box::new(NoAction {}), field.clone())
        {
            bindings.push(binding.with_meta(CHOSEN));
        }
    }
    bindings
}

/// Whether it writes something, where something is written.
fn types(shortcut: &Shortcut) -> bool {
    let is_character = shortcut.key.chars().nth(1).is_none() || &*shortcut.key == "Space";
    is_character && !(shortcut.ctrl || shortcut.alt || shortcut.win)
}

/// What a key means to somebody who chooses a shortcut.
#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    /// It stays what it was.
    Keep,
    /// None from now on.
    Clear,
    Shortcut(Shortcut),
}

/// `None` for what is no shortcut yet: Ctrl and the like alone, and keys that
/// have no name here.
pub fn pressed(key: &Keystroke) -> Option<Pressed> {
    let held = key.modifiers;
    match key.key.as_str() {
        "escape" if !held.modified() => return Some(Pressed::Keep),
        "backspace" if !held.modified() => return Some(Pressed::Clear),
        _ => {}
    }
    // Shift with a digit comes as the character that makes.
    let base = unshifted(&key.key);
    let mut shortcut: Shortcut = base.as_deref().unwrap_or(&key.key).parse().ok()?;
    shortcut.ctrl = held.control;
    shortcut.alt = held.alt;
    shortcut.shift = held.shift || base.is_some();
    shortcut.win = held.platform;
    Some(Pressed::Shortcut(shortcut))
}

/// The key of this keyboard that writes something, and whether it takes Shift.
pub fn on_layout(letter: char) -> Option<(VIRTUAL_KEY, bool)> {
    let letter = letter.to_lowercase().next()?;
    // SAFETY: takes a number, and only looks at the layout of the keyboard.
    let code = unsafe { VkKeyScanW(u16::try_from(u32::from(letter)).ok()?) };
    let [key, held] = code.to_le_bytes();
    // With more than Shift it is another shortcut than the one that was meant.
    (held <= 1).then_some((VIRTUAL_KEY(key.into()), held == 1))
}

/// What a key writes without Shift, if this takes Shift.
fn unshifted(key: &str) -> Option<String> {
    let mut letters = key.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else {
        return None;
    };
    let (key, _) = on_layout(letter).filter(|(_, is_shifted)| *is_shifted)?;
    // SAFETY: the same.
    let plain = unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_CHAR) };
    // The highest bit marks an accent.
    char::from_u32(plain & 0xffff)
        .filter(|plain| *plain != '\0')
        .map(String::from)
}

/// The keys of a shortcut the way they are written on them.
pub fn caps(shortcut: &Shortcut) -> Vec<String> {
    let held = [
        (shortcut.ctrl, "Ctrl"),
        (shortcut.alt, "Alt"),
        (shortcut.shift, "Shift"),
        (shortcut.win, "Win"),
    ];
    let key = match &*shortcut.key {
        "Space" => text::key_space(),
        "Left" => "←",
        "Up" => "↑",
        "Right" => "→",
        "Down" => "↓",
        "Escape" => "Esc",
        "Delete" => "Del",
        key => key,
    };
    held.into_iter()
        .filter(|(is_held, _)| *is_held)
        .map(|(_, name)| name)
        .chain([key])
        .map(str::to_owned)
        .collect()
}

/// The same in one line.
pub fn written(shortcut: &Shortcut) -> String {
    caps(shortcut).join(" + ")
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

    fn press(text: &str) -> Option<Pressed> {
        let os = gpui::OperatingSystem::Windows;
        pressed(&Keystroke::parse_with_os(text, os).expect("a keystroke"))
    }

    fn shortcut(text: &str) -> Option<Pressed> {
        Some(Pressed::Shortcut(text.parse().expect("a shortcut")))
    }

    #[test]
    fn escape_and_backspace_are_shortcuts_only_with_something_held() {
        assert_eq!(press("escape"), Some(Pressed::Keep));
        assert_eq!(press("backspace"), Some(Pressed::Clear));
        assert_eq!(press("ctrl-backspace"), shortcut("Ctrl+Backspace"));
        assert_eq!(press("shift-escape"), shortcut("Shift+Escape"));
    }

    #[test]
    fn what_is_held_alone_is_no_shortcut_yet() {
        for key in ["control", "alt", "shift", "platform", "menu"] {
            let key = Keystroke {
                key: key.to_owned(),
                ..Keystroke::default()
            };
            assert_eq!(pressed(&key), None);
        }
    }

    #[test]
    fn what_was_pressed_is_what_is_bound() {
        for text in [
            "ctrl-alt-win-p",
            "shift-f5",
            "space",
            "ctrl-,",
            "k",
            "ctrl--",
        ] {
            let Some(Pressed::Shortcut(shortcut)) = press(text) else {
                panic!("{text} is a shortcut");
            };
            assert_eq!(keystroke(&shortcut), text);
        }
    }

    #[test]
    fn only_what_writes_something_is_left_to_fields() {
        let types = |text: &str| types(&text.parse().expect("a shortcut"));
        assert!(types("K") && types("Shift+K") && types("Space") && types(","));
        assert!(!types("Ctrl+K") && !types("F5") && !types("Alt+Space") && !types("Left"));
    }

    #[test]
    fn a_plus_is_a_key_like_any_other() {
        let plus: Shortcut = "Ctrl++".parse().expect("a shortcut");
        assert_eq!(written(&plus), "Ctrl + +");
        let left: Shortcut = "Ctrl+Alt+Left".parse().expect("a shortcut");
        assert_eq!(written(&left), "Ctrl + Alt + ←");
    }
}
