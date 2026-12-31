//! The keyboard shortcuts, both in the app and global.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, IntoElement, SharedString, Subscription,
    WeakEntity, Window, div, prelude::*, px, transparent_black,
};
use lapis_store::Settings;
use lapis_store::settings::{Action, NoShortcut, Reach, Shortcut};
use lapis_ui::{ActiveTheme, IconName, Toast, focus, focus_ring, toast};

use super::Shows;
use super::item::{Group, Item, Setting, setting};
use super::parts::{self};
use crate::app::keys::{Pressed, caps, pressed, written};
use crate::desktop::hotkeys;
use crate::text::{common, settings_keys as text};

/// The width of the two shortcut columns, in-app and global.
const COLUMN: f32 = 148.;

type Place = (Action, Reach);

pub struct Content {
    /// Indexed by action, then by reach.
    focus: Vec<[FocusHandle; 2]>,
    recording: Option<Recording>,
    /// The action whose new shortcut was rejected because it would interfere with
    /// typing.
    refused: Option<Action>,
}

/// Intercepts all keys while it exists, so that they do not trigger their usual
/// actions.
struct Recording {
    place: Place,
    /// The recording is complete and waits for the key to be released, because a
    /// key that is held down keeps repeating.
    is_over: bool,
    _keys: Subscription,
    _left: Subscription,
}

impl Content {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            focus: Action::ALL
                .iter()
                .map(|_| [cx.focus_handle(), cx.focus_handle()])
                .collect(),
            recording: None,
            refused: None,
        }
    }

    fn record(&mut self, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.focus[place.0 as usize][place.1 as usize].clone();
        let (this, here) = (cx.weak_entity(), window.window_handle());
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == here {
                cx.stop_propagation();
                let _ = this.update(cx, |this, cx| this.press(pressed(&event.keystroke), cx));
            }
        });
        let left = cx.on_blur(&focus, window, |this, _, cx| this.stop(cx));
        focus.focus(window, cx);
        hotkeys::pause(true, cx);
        self.refused = None;
        self.recording = Some(Recording {
            place,
            is_over: false,
            _keys: keys,
            _left: left,
        });
        cx.notify();
    }

    fn press(&mut self, pressed: Option<Pressed>, cx: &mut Context<Self>) {
        let Some(recording) = self.recording.as_mut().filter(|it| !it.is_over) else {
            return;
        };
        let place = recording.place;
        recording.is_over = pressed.is_some();
        match pressed {
            None | Some(Pressed::Keep) => {}
            Some(Pressed::Clear) => self.give(place, None, cx),
            Some(Pressed::Shortcut(shortcut)) => self.give(place, Some(shortcut), cx),
        }
        cx.notify();
    }

    fn key_up(&mut self, cx: &mut Context<Self>) {
        if self.recording.as_ref().is_some_and(|it| it.is_over) {
            self.stop(cx);
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.recording.take().is_some() {
            hotkeys::pause(false, cx);
            cx.notify();
        }
    }

    fn give(&mut self, place: Place, shortcut: Option<Shortcut>, cx: &mut App) {
        let (action, reach) = place;
        let had = parts::now(cx).shortcuts.get(action, reach).cloned();
        let mut given = Ok(None);
        parts::change(cx, |settings| {
            given = settings.shortcuts.set(action, reach, shortcut.clone());
        });
        match given {
            Err(NoShortcut::NeedsModifier) => self.refused = Some(action),
            // Nothing is lost if the shortcut only moved within the same action.
            Ok(Some((loser, from))) if loser != action => {
                let Some(shortcut) = shortcut else { return };
                let words = text::moved(written(&shortcut), name(loser));
                let undone = Toast::new(words).icon(IconName::Keyboard).action(
                    common::undo(),
                    move |_, cx| {
                        parts::change(cx, |settings| {
                            // Both had these shortcuts before, so neither is
                            // rejected.
                            let shortcuts = &mut settings.shortcuts;
                            let _ = shortcuts.set(loser, from, Some(shortcut.clone()));
                            let _ = shortcuts.set(action, reach, had.clone());
                        });
                    },
                );
                toast(cx, undone);
            }
            Ok(_) | Err(NoShortcut::NotThere) => {}
        }
    }

    /// The error to show for the shortcuts of an action.
    fn trouble(&self, action: Action, cx: &App) -> Option<&'static str> {
        if self.refused == Some(action) {
            Some(text::needs_modifier())
        } else if hotkeys::taken(cx).contains(&action) {
            Some(text::taken())
        } else {
            None
        }
    }

    fn row(&self, action: Action, settings: &Settings, cx: &mut Context<Self>) -> Item {
        let cells = Reach::ALL.map(|reach| Cell {
            place: (action, reach),
            shortcut: settings.shortcuts.get(action, reach).cloned(),
            focus: self.focus[action as usize][reach as usize].clone(),
            is_recording: (self.recording.as_ref())
                .is_some_and(|it| !it.is_over && it.place == (action, reach)),
            is_off: reach == Reach::Global && !settings.shortcuts.global_enabled,
            content: cx.weak_entity(),
        });
        Item::row(id(action), name(action), move |window, cx| {
            let cells = cells.map(|cell| cell.draw(window, cx));
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .children(cells)
        })
        .low()
        .bad(self.trouble(action, cx))
        .words(text::row_words())
        .of(Pair(action))
    }
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let plays_with_space = settings.shortcuts.plays_with_space();
        let switches = Group::new()
            .item(
                Item::switch(
                    "global-keys",
                    text::global(),
                    setting!(shortcuts.global_enabled),
                )
                .hint(text::global_hint())
                .words(text::global_words()),
            )
            .item(
                Item::switch("media-keys", text::media(), setting!(shortcuts.media_keys))
                    .words(text::media_words()),
            )
            .item(
                Item::switch(
                    "space-plays",
                    text::space(),
                    setting!(shortcuts.space_always_plays),
                )
                .hint(if plays_with_space {
                    text::space_hint()
                } else {
                    text::space_unused()
                })
                .words(text::space_words())
                .dim(!plays_with_space),
            );
        let table = Group::new().head(head(cx));
        let table = Action::ALL.into_iter().fold(table, |table, action| {
            table.item(self.row(action, &settings, cx))
        });
        vec![switches, table.item(preview())]
    }

    fn takes_keys(&self) -> bool {
        self.recording.is_some()
    }

    fn entered(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        self.refused = None;
        hotkeys::retry(cx);
    }
}

/// The key that previews songs in a list. It cannot be changed.
fn preview() -> Item {
    Item::row("preview-key", text::preview(), |_, cx| {
        let column = || div().w(px(COLUMN)).flex().justify_center();
        let none = column().text_color(cx.theme().text_tertiary).opacity(0.6);
        div()
            .flex()
            .gap(px(8.))
            .child(column().child(cap("T", cx)))
            .child(none.child("—"))
    })
    .hint(text::preview_hint())
    .words(text::row_words())
}

/// The column headers.
fn head(cx: &App) -> Div {
    let theme = cx.theme();
    let column = |name: &'static str| {
        div()
            .w(px(COLUMN))
            .text_center()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(theme.text_secondary)
            .child(name)
    };
    // The divider above the first row does not reach the edges of the card. These
    // fill the gaps at both ends.
    let end = || {
        div()
            .absolute()
            .bottom(px(-1.))
            .w(px(16.))
            .h(px(1.))
            .bg(theme.divider)
    };
    div()
        .relative()
        .h(px(38.))
        .px(px(16.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(theme.text_small)
        .text_color(theme.text_tertiary)
        .child(div().flex_1().child(text::how()))
        .child(column(text::in_app()))
        .child(column(text::everywhere()))
        .child(end().left_0())
        .child(end().right_0())
}

/// The shortcut of an action, which can be clicked to record another one.
struct Cell {
    place: Place,
    shortcut: Option<Shortcut>,
    focus: FocusHandle,
    is_recording: bool,
    is_off: bool,
    content: WeakEntity<Content>,
}

impl Cell {
    fn draw(self, window: &mut Window, cx: &mut App) -> AnyElement {
        let (action, reach) = self.place;
        let theme = cx.theme();
        if !action.has(reach) {
            return div()
                .w(px(COLUMN))
                .text_center()
                .text_color(theme.text_tertiary)
                .opacity(if self.is_off { 0.6 * 0.35 } else { 0.6 })
                .child("—")
                .into_any_element();
        }
        let ring = focus_ring(&self.focus, theme.radius_md, window, cx);
        let theme = cx.theme();
        let words = |text: &'static str| {
            div()
                .text_size(theme.text_small)
                .text_color(theme.text_tertiary)
                .child(text)
                .into_any_element()
        };
        let keys = if self.is_recording {
            let held = window.modifiers();
            let held = [
                (held.control, "Ctrl"),
                (held.alt, "Alt"),
                (held.shift, "Shift"),
                (held.platform, "Win"),
            ];
            let mut held: Vec<_> = held
                .into_iter()
                .filter(|(is_held, _)| *is_held)
                .map(|(_, name)| cap(name, cx))
                .collect();
            if held.is_empty() {
                vec![words(text::press())]
            } else {
                held.push(cap("…", cx));
                held
            }
        } else if let Some(shortcut) = &self.shortcut {
            caps(shortcut).into_iter().map(|key| cap(key, cx)).collect()
        } else {
            vec![words(text::not_set())]
        };
        let lit = theme.ink(0.07);
        let id = SharedString::from(format!("{}-{}", id(action), reach as usize));
        let (record, up, held, out) = (
            self.content.clone(),
            self.content.clone(),
            self.content.clone(),
            self.content,
        );
        let place = self.place;
        let cell = div()
            .id(id)
            .relative()
            .w(px(COLUMN))
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .rounded(theme.radius_md)
            .border_1()
            .border_color(transparent_black())
            .when(self.is_off, |cell| cell.opacity(0.35))
            .when(!self.is_off, |cell| {
                cell.track_focus(&self.focus.tab_stop(true))
                    .key_context(focus::PRESSED)
                    .cursor_pointer()
                    .hover(move |style| style.bg(lit))
                    .on_click(move |_, window, cx| {
                        let _ = record.update(cx, |this, cx| {
                            if this.recording.as_ref().is_none_or(|it| it.is_over) {
                                this.record(place, window, cx);
                            }
                        });
                    })
                    .on_key_up(move |_, _, cx| {
                        let _ = up.update(cx, |this, cx| this.key_up(cx));
                    })
            })
            .when(self.is_recording, |cell| {
                cell.bg(lit)
                    .border_color(theme.accent)
                    .on_modifiers_changed(move |_, _, cx| {
                        let _ = held.update(cx, |_, cx| cx.notify());
                    })
                    .on_mouse_down_out(move |_, _, cx| {
                        let _ = out.update(cx, |this, cx| this.stop(cx));
                    })
            })
            .children(keys);
        cell.children(ring).into_any_element()
    }
}

/// A key, drawn as a keycap.
pub fn cap(name: impl Into<SharedString>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    div()
        .min_w(px(20.))
        .h(px(20.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(5.))
        .bg(theme.ink(0.1))
        .text_size(theme.text_caption)
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(theme.text)
        .child(name.into())
        .into_any_element()
}

/// Both shortcuts of an action.
struct Pair(Action);

impl Setting for Pair {
    fn differs(&self, one: &Settings, other: &Settings) -> bool {
        both(one, self.0) != both(other, self.0)
    }

    fn copy(&self, from: &Settings, to: &mut Settings) {
        for (reach, shortcut) in Reach::ALL.into_iter().zip(both(from, self.0)) {
            // Only fails where the action cannot have a shortcut at all.
            let _ = to.shortcuts.set(self.0, reach, shortcut.cloned());
        }
    }
}

macro_rules! actions {
    ($($action:ident $id:literal $name:path;)*) => {
        fn id(action: Action) -> &'static str {
            match action {
                $(Action::$action => $id,)*
            }
        }

        fn name(action: Action) -> &'static str {
            match action {
                $(Action::$action => $name(),)*
            }
        }
    };
}

actions! {
    PlayPause "key-play" text::play_pause;
    Previous "key-previous" common::previous;
    Next "key-next" common::next;
    VolumeUp "key-louder" text::louder;
    VolumeDown "key-quieter" text::quieter;
    Like "key-like" text::like;
    DesktopLyrics "key-lyrics" common::desktop_lyrics;
    ToggleWindow "key-window" text::window;
    NowPlaying "key-player" text::player;
    Queue "key-queue" common::queue;
    Search "key-search" common::search;
    Back "key-back" text::back;
    Forward "key-forward" text::forward;
    Settings "key-settings" common::settings;
}

fn both(settings: &Settings, action: Action) -> [Option<&Shortcut>; 2] {
    Reach::ALL.map(|reach| settings.shortcuts.get(action, reach))
}
