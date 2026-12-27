use std::{fmt, str::FromStr};

use toml_edit::{Item, Table, TableLike, Value as Toml};

use super::value::{Group, Value, read_value, write_value};

macro_rules! actions {
    ($($action:ident = $name:literal, $app:literal, $global:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Action {
            $($action,)*
        }

        impl Action {
            /// In the order in which they are shown.
            pub const ALL: [Self; COUNT] = [$(Self::$action,)*];

            /// The name in the settings file.
            fn name(self) -> &'static str {
                match self { $(Self::$action => $name,)* }
            }

            fn default(self, reach: Reach) -> Option<Shortcut> {
                let (app, global) = match self { $(Self::$action => ($app, $global),)* };
                let text = match reach {
                    Reach::App => app,
                    Reach::Global => global,
                };
                (!text.is_empty()).then(|| text.parse().expect("the default shortcuts are valid"))
            }
        }

        const COUNT: usize = [$($name,)*].len();
    };
}

actions! {
    PlayPause = "play_pause", "Space", "Ctrl+Alt+P";
    Previous = "previous", "Ctrl+Left", "Ctrl+Alt+Left";
    Next = "next", "Ctrl+Right", "Ctrl+Alt+Right";
    VolumeUp = "volume_up", "Ctrl+Up", "Ctrl+Alt+Up";
    VolumeDown = "volume_down", "Ctrl+Down", "Ctrl+Alt+Down";
    Like = "like", "Ctrl+D", "Ctrl+Alt+D";
    DesktopLyrics = "desktop_lyrics", "Ctrl+L", "Ctrl+Alt+L";
    ToggleWindow = "toggle_window", "", "Ctrl+Alt+M";
    NowPlaying = "now_playing", "Ctrl+Enter", "";
    Queue = "queue", "Ctrl+Q", "";
    Search = "search", "Ctrl+K", "";
    Back = "back", "Alt+Left", "";
    Forward = "forward", "Alt+Right", "";
    Settings = "settings", "Ctrl+,", "";
}

impl Action {
    /// Whether the action can have a shortcut there at all. For example, a window
    /// in the background cannot go back a page, and there is no need for an
    /// in-app shortcut to hide the window.
    pub fn has(self, reach: Reach) -> bool {
        self.default(reach).is_some()
    }
}

/// Where a shortcut works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reach {
    /// While a window of lapis is focused.
    App,
    /// Everywhere.
    Global,
}

impl Reach {
    pub const ALL: [Self; 2] = [Self::App, Self::Global];

    fn name(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Global => "global",
        }
    }
}

/// A key and its modifiers. Written as text: `Ctrl+Alt+P`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// A single character, in upper case if it has one, or one of
    /// [`Shortcut::KEYS`].
    pub key: Box<str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidShortcut;

impl Shortcut {
    /// Keys that have a name instead of a character.
    pub const KEYS: [&str; 39] = [
        "Space",
        "Enter",
        "Tab",
        "Escape",
        "Backspace",
        "Delete",
        "Insert",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Left",
        "Up",
        "Right",
        "Down",
        "F1",
        "F2",
        "F3",
        "F4",
        "F5",
        "F6",
        "F7",
        "F8",
        "F9",
        "F10",
        "F11",
        "F12",
        "F13",
        "F14",
        "F15",
        "F16",
        "F17",
        "F18",
        "F19",
        "F20",
        "F21",
        "F22",
        "F23",
        "F24",
    ];

    /// Without a modifier, or only with Shift, other programs need the key for
    /// typing.
    fn may_be_global(&self) -> bool {
        let function = self
            .key
            .strip_prefix('F')
            .is_some_and(|number| !number.is_empty());
        self.ctrl || self.alt || self.win || function
    }
}

impl FromStr for Shortcut {
    type Err = InvalidShortcut;

    fn from_str(text: &str) -> Result<Self, InvalidShortcut> {
        let text = text.trim();
        // The key may be `+` itself.
        let (held, key) = match text.strip_suffix('+') {
            Some(rest) => (rest, "+"),
            None => match text.rfind('+') {
                Some(at) => (&text[..=at], &text[at + 1..]),
                None => ("", text),
            },
        };
        let mut shortcut = Self {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            key: key_named(key.trim()).ok_or(InvalidShortcut)?,
        };
        if !held.is_empty() {
            let held = held.strip_suffix('+').ok_or(InvalidShortcut)?;
            for name in held.split('+') {
                let flag = match name.trim().to_ascii_lowercase().as_str() {
                    "ctrl" => &mut shortcut.ctrl,
                    "alt" => &mut shortcut.alt,
                    "shift" => &mut shortcut.shift,
                    "win" => &mut shortcut.win,
                    _ => return Err(InvalidShortcut),
                };
                *flag = true;
            }
        }
        Ok(shortcut)
    }
}

fn key_named(name: &str) -> Option<Box<str>> {
    let mut characters = name.chars();
    if let (Some(character), None) = (characters.next(), characters.next()) {
        let fits = !character.is_whitespace() && !character.is_control();
        let mut upper = character.to_uppercase();
        // Some characters have no upper case that is a single character.
        let key = match (upper.next(), upper.next()) {
            (Some(upper), None) => upper,
            _ => character,
        };
        return fits.then(|| key.to_string().into());
    }
    let known = Shortcut::KEYS.iter();
    known
        .copied()
        .find(|key| key.eq_ignore_ascii_case(name))
        .map(Into::into)
}

impl fmt::Display for Shortcut {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let held = [
            (self.ctrl, "Ctrl+"),
            (self.alt, "Alt+"),
            (self.shift, "Shift+"),
            (self.win, "Win+"),
        ];
        for (_, name) in held.iter().filter(|(held, _)| *held) {
            f.write_str(name)?;
        }
        f.write_str(&self.key)
    }
}

impl Value for Shortcut {
    fn read(value: &Toml) -> Option<Self> {
        value.as_str()?.parse().ok()
    }

    fn write(&self) -> Toml {
        self.to_string().into()
    }
}

/// The shortcuts of all actions. No two actions have the same one.
#[derive(Debug, Clone, PartialEq)]
pub struct Shortcuts {
    /// Whether the global shortcuts are enabled.
    pub global_enabled: bool,
    pub media_keys: bool,
    /// Whether space plays and pauses even while a control that would use it, such
    /// as a button, has the focus. Only applies if
    /// [`plays_with_space`](Self::plays_with_space) is true.
    pub space_always_plays: bool,
    /// Indexed by reach, then by action.
    keys: [[Option<Shortcut>; COUNT]; 2],
}

/// Why an action cannot have a shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoShortcut {
    /// See [`Action::has`].
    NotThere,
    /// A global shortcut needs Ctrl, Alt or Win, or a function key.
    NeedsModifier,
}

impl Shortcuts {
    pub fn get(&self, action: Action, reach: Reach) -> Option<&Shortcut> {
        self.keys[reach as usize][action as usize].as_ref()
    }

    /// Sets or removes the shortcut of an action. If another action had the same
    /// shortcut, it loses it and is returned.
    pub fn set(
        &mut self,
        action: Action,
        reach: Reach,
        shortcut: Option<Shortcut>,
    ) -> Result<Option<(Action, Reach)>, NoShortcut> {
        let mut loser = None;
        if let Some(shortcut) = &shortcut {
            if !action.has(reach) {
                return Err(NoShortcut::NotThere);
            }
            if reach == Reach::Global && !shortcut.may_be_global() {
                return Err(NoShortcut::NeedsModifier);
            }
            loser = self
                .user_of(shortcut)
                .filter(|user| *user != (action, reach));
            if let Some((action, reach)) = loser {
                self.keys[reach as usize][action as usize] = None;
            }
        }
        self.keys[reach as usize][action as usize] = shortcut;
        Ok(loser)
    }

    /// Whether space on its own is the in-app shortcut of [`Action::PlayPause`].
    pub fn plays_with_space(&self) -> bool {
        let shortcut = self.get(Action::PlayPause, Reach::App);
        shortcut.is_some_and(|it| &*it.key == "Space" && !(it.ctrl || it.alt || it.shift || it.win))
    }

    /// Returns the action that has this shortcut.
    fn user_of(&self, shortcut: &Shortcut) -> Option<(Action, Reach)> {
        places().find(|(action, reach)| self.get(*action, *reach) == Some(shortcut))
    }
}

fn places() -> impl Iterator<Item = (Action, Reach)> {
    Reach::ALL
        .into_iter()
        .flat_map(|reach| Action::ALL.map(|action| (action, reach)))
        .filter(|(action, reach)| action.has(*reach))
}

impl Default for Shortcuts {
    fn default() -> Self {
        Self {
            global_enabled: true,
            media_keys: true,
            space_always_plays: true,
            keys: Reach::ALL.map(|reach| Action::ALL.map(|action| action.default(reach))),
        }
    }
}

impl Group for Shortcuts {
    const FIELDS: &[(&str, bool)] = &[];

    fn read(name: &str, table: &dyn TableLike) -> Self {
        let mut group = Self::default();
        if let Some(value) = read_value(name, "global_enabled", table) {
            group.global_enabled = value;
        }
        if let Some(value) = read_value(name, "media_keys", table) {
            group.media_keys = value;
        }
        if let Some(value) = read_value(name, "space_always_plays", table) {
            group.space_always_plays = value;
        }
        // The file takes priority over the defaults: a new default may be a
        // shortcut that the user has assigned to another action.
        for (action, reach) in places() {
            let keys = table.get(reach.name()).and_then(Item::as_table_like);
            let chosen: Option<Option<Shortcut>> =
                keys.and_then(|keys| read_value(name, action.name(), keys));
            if let Some(shortcut) = chosen
                && let Err(problem) = group.set(action, reach, shortcut)
            {
                log::warn!(
                    "ignoring the shortcut {name}.{}.{}: {problem:?}",
                    reach.name(),
                    action.name()
                );
            }
        }
        group
    }

    fn write(&self, known: &Self, table: &mut dyn TableLike) {
        let default = Self::default();
        if self.global_enabled != known.global_enabled {
            let value = (self.global_enabled != default.global_enabled)
                .then(|| self.global_enabled.write());
            write_value("global_enabled", value, table);
        }
        if self.media_keys != known.media_keys {
            let value = (self.media_keys != default.media_keys).then(|| self.media_keys.write());
            write_value("media_keys", value, table);
        }
        if self.space_always_plays != known.space_always_plays {
            let value = (self.space_always_plays != default.space_always_plays)
                .then(|| self.space_always_plays.write());
            write_value("space_always_plays", value, table);
        }
        for (action, reach) in places() {
            let keys = |group: &Self| group.keys[reach as usize][action as usize].clone();
            let new = keys(self);
            if new == keys(known) {
                continue;
            }
            if !table.get(reach.name()).is_some_and(Item::is_table_like) {
                table.insert(reach.name(), Item::Table(Table::new()));
            }
            if let Some(table) = table
                .get_mut(reach.name())
                .and_then(Item::as_table_like_mut)
            {
                let value = (new != keys(&default)).then(|| new.write());
                write_value(action.name(), value, table);
            }
        }
    }

    fn tidy(&mut self) {}
}
