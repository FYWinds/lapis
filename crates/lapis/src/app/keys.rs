//! Keyboard shortcuts of the main window, and conversion between key presses
//! and the shortcuts stored in the settings.

use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, Global, KeyBinding, KeyBindingContextPredicate, KeyBindingMetaIndex, Keystroke, NoAction,
    actions,
};
use lapis_store::Settings;
use lapis_store::settings::{Action, Reach, Shortcut, Shortcuts};
use lapis_ui::focus;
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
        PlayNext,
    ]
);

/// Key context of the shell. Its bindings apply unless a focused element
/// inside the shell handles the key first.
pub const SHELL: &str = "Shell";
/// Key context of the whole main window, for keys that also work outside the
/// shell.
pub const WINDOW: &str = "Window";

/// Key context around the search field in the top bar.
pub const SEARCH: &str = "Search";
/// Key context of a song list, set by its table.
const SONG_LIST: &str = "SongList";

/// Marks the bindings that come from the user's settings.
const CHOSEN: KeyBindingMetaIndex = KeyBindingMetaIndex(1);

/// Formats a shortcut in gpui's keystroke syntax.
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
        // Only useful as a global shortcut: here the window is already in front.
        Action::ToggleWindow => return None,
    })
}

struct Bound(Arc<Settings>);

impl Global for Bound {}

/// Applies the shortcuts from the settings to every window that shows the
/// shell. Returns early if they have not changed.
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
            // Inside the shell, so it comes before a shortcut with these keys.
            KeyBinding::new("ctrl-enter", PlayNext, Some(SONG_LIST)),
            KeyBinding::new(
                "ctrl-enter",
                PlayNext,
                Some(&format!("{SEARCH} > {}", focus::INPUT)),
            ),
            // The number pad sends the same keys. On many layouts plus is
            // Shift and equals; this makes it work without Shift.
            KeyBinding::new("ctrl-=", ScaleUp, Some(WINDOW)),
            KeyBinding::new("ctrl-+", ScaleUp, Some(WINDOW)),
            KeyBinding::new("ctrl--", ScaleDown, Some(WINDOW)),
            KeyBinding::new("ctrl-0", ScaleBack, Some(WINDOW)),
        ]);
    }
    // gpui cannot remove a single binding, so clear all and add them again.
    let others: Vec<_> = (cx.key_bindings().borrow().bindings())
        .filter(|binding| binding.meta() != Some(CHOSEN))
        .cloned()
        .collect();
    cx.clear_key_bindings();
    // If two bindings use the same keys, the later one wins.
    cx.bind_keys(others.into_iter().chain(chosen));
    cx.set_global(Bound(settings));
}

fn chosen(shortcuts: &Shortcuts, cx: &App) -> Vec<KeyBinding> {
    let context = |name: &str| {
        let context = KeyBindingContextPredicate::parse(name).expect("valid key context");
        Rc::new(context)
    };
    let (shell, field) = (context(SHELL), context(focus::INPUT));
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
                log::warn!("cannot bind {keys}: {error}");
                continue;
            }
        }
        // In a text field, the key types its character instead.
        if types(shortcut)
            && let Ok(binding) = load(Box::new(NoAction {}), field.clone())
        {
            bindings.push(binding.with_meta(CHOSEN));
        }
    }
    if shortcuts.space_always_plays && shortcuts.plays_with_space() {
        // These come after the bindings of the controls themselves, so they win.
        // Text fields keep the key. Outside the shell, nothing can be played.
        let controls = context(&format!("{SHELL} > ({})", focus::SPACE.join(" || ")));
        let binding = KeyBinding::load(
            "space",
            Box::new(PlayPause),
            Some(controls),
            false,
            None,
            cx,
        );
        bindings.push(binding.expect("valid keystroke").with_meta(CHOSEN));
    }
    bindings
}

/// Whether pressing the shortcut in a text field would type a character.
fn types(shortcut: &Shortcut) -> bool {
    let is_character = shortcut.key.chars().nth(1).is_none() || &*shortcut.key == "Space";
    is_character && !(shortcut.ctrl || shortcut.alt || shortcut.win)
}

/// The result of a key press while the user is recording a shortcut.
#[derive(Debug, PartialEq, Eq)]
pub enum Pressed {
    /// Leave the shortcut unchanged.
    Keep,
    /// Remove the shortcut.
    Clear,
    Shortcut(Shortcut),
}

/// Returns `None` if the key press is not a complete shortcut: a modifier on
/// its own, or a key that `Shortcut` cannot represent.
pub fn pressed(key: &Keystroke) -> Option<Pressed> {
    let held = key.modifiers;
    match key.key.as_str() {
        "escape" if !held.modified() => return Some(Pressed::Keep),
        "backspace" if !held.modified() => return Some(Pressed::Clear),
        _ => {}
    }
    // Shift plus a digit is reported as the resulting character.
    let base = unshifted(&key.key);
    let mut shortcut: Shortcut = base.as_deref().unwrap_or(&key.key).parse().ok()?;
    shortcut.ctrl = held.control;
    shortcut.alt = held.alt;
    shortcut.shift = held.shift || base.is_some();
    shortcut.win = held.platform;
    Some(Pressed::Shortcut(shortcut))
}

/// The key that types `letter` on the current keyboard layout, and whether it
/// needs Shift.
pub fn on_layout(letter: char) -> Option<(VIRTUAL_KEY, bool)> {
    let letter = letter.to_lowercase().next()?;
    // SAFETY: takes a number and only reads the keyboard layout.
    let code = unsafe { VkKeyScanW(u16::try_from(u32::from(letter)).ok()?) };
    let [key, held] = code.to_le_bytes();
    // If it needs Ctrl or Alt as well, it would be a different shortcut.
    (held <= 1).then_some((VIRTUAL_KEY(key.into()), held == 1))
}

/// The character on the same key without Shift, if `key` needs Shift.
fn unshifted(key: &str) -> Option<String> {
    let mut letters = key.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else {
        return None;
    };
    let (key, _) = on_layout(letter).filter(|(_, is_shifted)| *is_shifted)?;
    // SAFETY: as above.
    let plain = unsafe { MapVirtualKeyW(key.0.into(), MAPVK_VK_TO_CHAR) };
    // The highest bit marks a dead key.
    char::from_u32(plain & 0xffff)
        .filter(|plain| *plain != '\0')
        .map(String::from)
}

/// The keys of a shortcut, labeled as on the keyboard.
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

/// The shortcut as a single line of text.
pub fn written(shortcut: &Shortcut) -> String {
    caps(shortcut).join(" + ")
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{Context, Entity, KeyUpEvent, Render, TestAppContext, Window, div, prelude::*};
    use lapis_ui::{
        Button, FloatLayer, InputState, Looks, Menu, MenuItem, Select, SelectOption, TextField,
    };

    use super::*;

    type Heard = Rc<RefCell<Vec<&'static str>>>;

    /// A button, a select list and a text field, in this order.
    struct Page {
        heard: Heard,
        context: &'static str,
        field: Entity<InputState>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (played, pressed) = (self.heard.clone(), self.heard.clone());
            let options = ["one", "two"].map(SelectOption::new);
            div()
                .size_full()
                .key_context(self.context)
                .on_action(move |_: &PlayPause, _, _| played.borrow_mut().push("play"))
                .child(
                    Button::new("button", "it")
                        .on_click(move |_, _, _| pressed.borrow_mut().push("button")),
                )
                .child(Select::new("select", 0).options(options))
                .child(TextField::new("field", &self.field))
                .child(FloatLayer::new())
        }
    }

    fn press(key: &'static str, cx: &mut gpui::VisualTestContext) {
        cx.simulate_keystrokes(key);
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse(key).expect("valid keystroke"),
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn space_plays_unless_it_is_typed(cx: &mut TestAppContext) {
        cx.update(|cx| lapis_ui::init(cx, Looks::default()));
        let set = |always: bool, key: &str, cx: &mut App| {
            let mut settings = Settings::default();
            let shortcuts = &mut settings.shortcuts;
            shortcuts.space_always_plays = always;
            let key = Some(key.parse().expect("valid shortcut"));
            let set = shortcuts.set(Action::PlayPause, Reach::App, key);
            set.expect("any key can be an in-app shortcut");
            bind(Arc::new(settings), cx);
        };
        for (always, key, context, plays) in [
            (true, "Space", SHELL, true),
            (false, "Space", SHELL, false),
            (true, "Ctrl+P", SHELL, false),
            // During the onboarding.
            (true, "Space", WINDOW, false),
        ] {
            let heard = Heard::default();
            cx.update(|cx| set(always, key, cx));
            let (page, cx) = cx.add_window_view(|window, cx| Page {
                heard: heard.clone(),
                context,
                field: cx.new(|cx| InputState::new(window, cx)),
            });
            cx.run_until_parked();
            let next = |cx: &mut gpui::VisualTestContext| {
                cx.update(|window, cx| window.focus_next(cx));
                cx.run_until_parked();
            };

            next(cx);
            press("space", cx);
            assert_eq!(heard.take(), [if plays { "play" } else { "button" }]);
            press("enter", cx);
            assert_eq!(heard.take(), ["button"]);

            next(cx);
            press("space", cx);
            assert_eq!(heard.take().is_empty(), !plays);
            press("escape", cx);

            next(cx);
            press("space", cx);
            assert!(heard.take().is_empty());
            let typed = page.read_with(cx, |page, cx| page.field.read(cx).value());
            assert_eq!(typed, " ");

            let chosen = heard.clone();
            cx.update(|window, cx| {
                let menu = move |_: &mut Window, _: &mut App| {
                    let chosen = chosen.clone();
                    let item = MenuItem::new("one");
                    Menu::new().item(item.on_select(move |_, _| chosen.borrow_mut().push("item")))
                };
                lapis_ui::open_menu("menu", gpui::Bounds::default(), menu, window, cx);
            });
            cx.run_until_parked();
            press("space", cx);
            assert_eq!(heard.take(), [if plays { "play" } else { "item" }]);
        }
    }

    #[test]
    fn what_was_pressed_is_what_is_bound() {
        for text in [
            "ctrl-alt-win-p",
            "shift-f5",
            "space",
            "ctrl-,",
            "ctrl--",
            "ctrl-backspace",
        ] {
            let os = gpui::OperatingSystem::Windows;
            let key = Keystroke::parse_with_os(text, os).expect("valid keystroke");
            let Some(Pressed::Shortcut(shortcut)) = pressed(&key) else {
                panic!("{text} should be a shortcut");
            };
            assert_eq!(keystroke(&shortcut), text);
        }
    }
}
