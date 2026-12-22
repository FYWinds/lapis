//! Which keys do what, in the window and everywhere.

use gpui::{
    AnyElement, App, Context, Div, FocusHandle, IntoElement, SharedString, Subscription,
    WeakEntity, Window, div, prelude::*, px, transparent_black,
};
use lapis_store::Settings;
use lapis_store::settings::{Action, NoShortcut, Reach, Shortcut};
use lapis_ui::{ActiveTheme, IconName, Toast, focus, focus_ring, toast};

use super::Shows;
use super::item::{Group, Item, Setting, setting};
use super::parts::{self, switch};
use crate::desktop::hotkeys;
use crate::keys::{Pressed, caps, pressed, written};

/// How wide the keys are, in the window and everywhere.
const COLUMN: f32 = 148.;

type Place = (Action, Reach);

pub struct Content {
    /// By action, then by reach.
    focus: Vec<[FocusHandle; 2]>,
    recording: Option<Recording>,
    /// It was given one that would be in the way of typing.
    refused: Option<Action>,
}

/// Takes every key from now on, so that none of them does what it does
/// otherwise.
struct Recording {
    place: Place,
    /// It has what it wanted, and waits for the key to come up: while that is
    /// held it comes again and again.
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
            // Between the two of one action nothing is lost.
            Ok(Some((loser, from))) if loser != action => {
                let Some(shortcut) = shortcut else { return };
                let words = format!(
                    "{} 原来是「{}」的，已经让出来",
                    written(&shortcut),
                    name(loser)
                );
                let undone =
                    Toast::new(words)
                        .icon(IconName::Keyboard)
                        .action("撤销", move |_, cx| {
                            parts::change(cx, |settings| {
                                // Both of them had these before.
                                let shortcuts = &mut settings.shortcuts;
                                let _ = shortcuts.set(loser, from, Some(shortcut.clone()));
                                let _ = shortcuts.set(action, reach, had.clone());
                            });
                        });
                toast(cx, undone);
            }
            Ok(_) | Err(NoShortcut::NotThere) => {}
        }
    }

    /// What is wrong with the shortcuts of an action.
    fn trouble(&self, action: Action, cx: &App) -> Option<&'static str> {
        if self.refused == Some(action) {
            Some("全局的要带上 Ctrl、Alt 或 Win")
        } else if hotkeys::taken(cx).contains(&action) {
            Some("全局的这个被别的程序占用了，换一个")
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
        .words("快捷键 热键")
        .of([pair(action)])
    }
}

impl Shows for Content {
    fn groups(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Vec<Group> {
        let settings = parts::now(cx);
        let (everywhere, media) = (
            settings.shortcuts.global_enabled,
            settings.shortcuts.media_keys,
        );
        let switches = Group::new()
            .item(
                Item::row("global-keys", "全局快捷键", move |_, _| {
                    switch("global-keys", everywhere, |settings, on| {
                        settings.shortcuts.global_enabled = on;
                    })
                })
                .hint("lapis 在后台时也有效")
                .words("后台 热键")
                .of([setting!(shortcuts.global_enabled)]),
            )
            .item(
                Item::row("media-keys", "键盘上的媒体键", move |_, _| {
                    switch("media-keys", media, |settings, on| {
                        settings.shortcuts.media_keys = on;
                    })
                })
                .words("耳机 播放键")
                .of([setting!(shortcuts.media_keys)]),
            );
        let table = Group::new().head(head(cx));
        let table = Action::ALL.into_iter().fold(table, |table, action| {
            table.item(self.row(action, &settings, cx))
        });
        vec![switches, table]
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

/// The names of the columns.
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
    // The line above the first row stays off the edges of the card.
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
        .child(div().flex_1().child("点一下再按新的组合，退格清空"))
        .child(column("应用内"))
        .child(column("全局"))
        .child(end().left_0())
        .child(end().right_0())
}

/// The shortcut of an action, which another one is recorded into.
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
                vec![words("按下新的组合键")]
            } else {
                held.push(cap("…", cx));
                held
            }
        } else if let Some(shortcut) = &self.shortcut {
            caps(shortcut).into_iter().map(|key| cap(key, cx)).collect()
        } else {
            vec![words("未设置")]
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

/// A key of the keyboard.
fn cap(name: impl Into<SharedString>, cx: &App) -> AnyElement {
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

macro_rules! actions {
    ($($action:ident $id:literal $name:literal;)*) => {
        fn id(action: Action) -> &'static str {
            match action {
                $(Action::$action => $id,)*
            }
        }

        fn name(action: Action) -> &'static str {
            match action {
                $(Action::$action => $name,)*
            }
        }

        /// Both shortcuts of an action.
        fn pair(action: Action) -> Setting {
            match action {
                $(Action::$action => Setting {
                    differs: |one, other| {
                        both(one, Action::$action) != both(other, Action::$action)
                    },
                    copy: |from, to| {
                        for (reach, shortcut) in Reach::ALL.into_iter().zip(both(from, Action::$action)) {
                            // Refused only where there never is one.
                            let _ = to.shortcuts.set(Action::$action, reach, shortcut.cloned());
                        }
                    },
                },)*
            }
        }
    };
}

actions! {
    PlayPause "key-play" "播放、暂停";
    Previous "key-previous" "上一首";
    Next "key-next" "下一首";
    VolumeUp "key-louder" "音量加";
    VolumeDown "key-quieter" "音量减";
    Like "key-like" "喜欢这首";
    DesktopLyrics "key-lyrics" "桌面歌词";
    ToggleWindow "key-window" "显示、隐藏窗口";
    NowPlaying "key-player" "打开播放页";
    Queue "key-queue" "播放队列";
    Search "key-search" "搜索";
    Back "key-back" "后退";
    Forward "key-forward" "前进";
    Settings "key-settings" "设置";
}

fn both(settings: &Settings, action: Action) -> [Option<&Shortcut>; 2] {
    Reach::ALL.map(|reach| settings.shortcuts.get(action, reach))
}
