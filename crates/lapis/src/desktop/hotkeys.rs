//! Global shortcuts. Windows gives each combination to one program only and
//! does not say which one has it.

use gpui::App;
use lapis_store::settings::{Action, Reach, Shortcut};
use windows::Win32::{
    Foundation::HWND,
    UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
        UnregisterHotKey, VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1,
        VK_HOME, VK_INSERT, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE, VK_TAB,
        VK_UP,
    },
};

use super::{Desktop, window::Handle};
use crate::app::keys::{self, on_layout};
use crate::playing::{
    now::{self, Now},
    transport::{self, VOLUME_STEP},
};
use crate::seams;
use crate::services::services;

/// Actions that repeat while the keys are held.
const REPEATED: [Action; 2] = [Action::VolumeUp, Action::VolumeDown];

pub struct Hotkeys {
    /// Receives `WM_HOTKEY`. Must belong to the calling thread.
    hwnd: HWND,
    wanted: Vec<(Action, Shortcut)>,
    held: Vec<Action>,
    /// Actions whose shortcut is taken by another program.
    taken: Vec<Action>,
    is_paused: bool,
}

impl Hotkeys {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            wanted: Vec::new(),
            held: Vec::new(),
            taken: Vec::new(),
            is_paused: false,
        }
    }

    fn release(&mut self) {
        self.wanted.clear();
        for action in self.held.drain(..) {
            if let Err(error) = unsafe { UnregisterHotKey(Some(self.hwnd), action as i32) } {
                log::warn!("cannot unregister the shortcut of {action:?}: {error}");
            }
        }
    }

    fn go_by(&mut self, wanted: Vec<(Action, Shortcut)>) {
        if self.is_paused || wanted == self.wanted {
            return;
        }
        self.release();
        self.taken.clear();
        for (action, shortcut) in &wanted {
            let Some((mut held, key)) = codes(shortcut) else {
                log::warn!("the keyboard layout has no key for {shortcut}");
                continue;
            };
            if !REPEATED.contains(action) {
                held |= MOD_NOREPEAT;
            }
            let id = *action as i32;
            match unsafe { RegisterHotKey(Some(self.hwnd), id, held, key.0.into()) } {
                Ok(()) => self.held.push(*action),
                Err(error) => {
                    log::info!("cannot register {shortcut}: {error}");
                    self.taken.push(*action);
                }
            }
        }
        self.wanted = wanted;
    }
}

/// Converts a shortcut to Windows key codes. Returns `None` if the keyboard
/// layout has no such key.
fn codes(shortcut: &Shortcut) -> Option<(HOT_KEY_MODIFIERS, VIRTUAL_KEY)> {
    let mut held = HOT_KEY_MODIFIERS(0);
    for (is_held, modifier) in [
        (shortcut.ctrl, MOD_CONTROL),
        (shortcut.alt, MOD_ALT),
        (shortcut.shift, MOD_SHIFT),
        (shortcut.win, MOD_WIN),
    ] {
        if is_held {
            held |= modifier;
        }
    }
    let key = match &*shortcut.key {
        "Space" => VK_SPACE,
        "Enter" => VK_RETURN,
        "Tab" => VK_TAB,
        "Escape" => VK_ESCAPE,
        "Backspace" => VK_BACK,
        "Delete" => VK_DELETE,
        "Insert" => VK_INSERT,
        "Home" => VK_HOME,
        "End" => VK_END,
        "PageUp" => VK_PRIOR,
        "PageDown" => VK_NEXT,
        "Left" => VK_LEFT,
        "Up" => VK_UP,
        "Right" => VK_RIGHT,
        "Down" => VK_DOWN,
        key => {
            let mut letters = key.chars();
            let letter = letters.next()?;
            if let Ok(number) = letters.as_str().parse::<u16>() {
                VIRTUAL_KEY(VK_F1.0 + number - 1)
            } else {
                let (key, is_shifted) = on_layout(letter)?;
                if is_shifted {
                    held |= MOD_SHIFT;
                }
                key
            }
        }
    };
    Some((held, key))
}

fn hotkeys(cx: &mut App) -> Option<&mut Hotkeys> {
    let running = cx.global_mut::<Desktop>().running.as_mut()?;
    Some(&mut running.hotkeys)
}

fn wanted(cx: &App) -> Vec<(Action, Shortcut)> {
    if !seams::takes_hotkeys() {
        return Vec::new();
    }
    let shortcuts = &services(cx).settings.read(cx).shortcuts;
    if !shortcuts.global_enabled {
        return Vec::new();
    }
    let of = |action| Some((action, shortcuts.get(action, Reach::Global)?.clone()));
    Action::ALL.into_iter().filter_map(of).collect()
}

/// Registers the shortcuts from the current settings.
pub fn follow(cx: &mut App) {
    let wanted = wanted(cx);
    if let Some(hotkeys) = hotkeys(cx) {
        hotkeys.go_by(wanted);
    }
}

/// Releases all shortcuts for a while, because the system does not send the
/// keys of a registered shortcut to the window.
pub fn pause(is_paused: bool, cx: &mut App) {
    if !cx.has_global::<Desktop>() {
        return;
    }
    if let Some(hotkeys) = hotkeys(cx) {
        hotkeys.is_paused = is_paused;
        if is_paused {
            return hotkeys.release();
        }
    }
    follow(cx);
}

/// Tries again, in case the program that had a shortcut has exited.
pub fn retry(cx: &mut App) {
    if taken(cx).is_empty() {
        return;
    }
    if let Some(hotkeys) = hotkeys(cx) {
        hotkeys.release();
    }
    follow(cx);
}

/// The actions whose shortcut is taken by another program.
pub fn taken(cx: &App) -> &[Action] {
    let running = cx
        .try_global::<Desktop>()
        .and_then(|it| it.running.as_ref());
    running.map_or(&[], |running| &running.hotkeys.taken)
}

/// Runs the action of a shortcut.
pub fn press(action: Action, cx: &mut App) {
    let (main, handle) = {
        let desktop = cx.global::<Desktop>();
        (desktop.main, desktop.handle)
    };
    match action {
        Action::ToggleWindow if is_used(handle) => super::hide(cx),
        Action::ToggleWindow => super::show_main(cx),
        Action::PlayPause => services(cx).playback.read(cx).toggle(cx),
        Action::Previous => transport::player(cx).previous(),
        Action::Next => transport::player(cx).next(),
        Action::VolumeUp => transport::turn_volume(VOLUME_STEP, cx),
        Action::VolumeDown => transport::turn_volume(-VOLUME_STEP, cx),
        // Handled by the window, whose heart button shows the result.
        Action::Like if is_used(handle) => {
            let _ = main.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(keys::Like), cx);
            });
        }
        Action::Like => {
            if let Some(now) = Now::get(cx) {
                now::like(&now, cx);
            }
        }
        Action::DesktopLyrics => {
            transport::toggle_desktop_lyrics(cx);
        }
        // These have no global shortcuts.
        Action::NowPlaying
        | Action::Queue
        | Action::Search
        | Action::Back
        | Action::Forward
        | Action::Settings => {}
    }
}

fn is_used(handle: Handle) -> bool {
    // In background mode the window never comes to the front.
    if seams::is_in_background() {
        return handle.is_shown();
    }
    handle.is_in_front()
}
