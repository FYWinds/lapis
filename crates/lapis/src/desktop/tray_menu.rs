//! The menu of the icon in the notification area: a small window of its own,
//! which goes as soon as something else is used.

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    Render, ScrollDelta, ScrollEvent, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, point, prelude::*, px, size,
};
use gpui_base::Root;
use lapis_store::settings::MiniView;
use lapis_ui::{
    ActiveTheme, BarButton, Cover, CoverArt, Icon, IconName, ItemSwitch, Slider, SliderState,
    format,
};
use windows::Win32::Foundation::POINT;

use super::{
    Desktop, mini,
    system::menu_place,
    window::{Handle, later, work_area},
};
use crate::{
    artwork,
    now::{self, Now},
    now_bar,
    services::services,
};

const WIDTH: f32 = 296.;
const EDGE: f32 = 6.;
const HEAD: f32 = 60.;
const TRANSPORT: f32 = 52.;
const VOLUME: f32 = 44.;
const LINE: f32 = 9.;
const ROW: f32 = 32.;
/// Between the menu and the taskbar, besides the frame the system adds.
const GAP: f32 = 6.;
/// A turn of the wheel, or an arrow.
const STEP: i16 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Lyrics,
    Lock,
    Mini,
    Open,
    Settings,
    Quit,
}

fn items(cx: &App) -> &'static [Item] {
    let shown = services(cx).settings.read(cx).desktop_lyrics.shown;
    // There is nothing to lock while the lyrics are not there.
    if shown {
        &[
            Item::Lyrics,
            Item::Lock,
            Item::Mini,
            Item::Open,
            Item::Settings,
            Item::Quit,
        ]
    } else {
        &[
            Item::Lyrics,
            Item::Mini,
            Item::Open,
            Item::Settings,
            Item::Quit,
        ]
    }
}

fn height(cx: &App) -> f32 {
    let rows = items(cx).len() as f32 * ROW;
    2. * EDGE + HEAD + TRANSPORT + VOLUME + 2. * LINE + rows
}

pub fn open(cx: &mut App) {
    let Some(running) = &mut cx.global_mut::<Desktop>().running else {
        return;
    };
    if let Some(menu) = running.menu.take() {
        let _ = menu.update(cx, |_, window, _| window.remove_window());
    }
    let running = cx.global::<Desktop>().running.as_ref();
    let Some(Ok(icon)) = running.map(|running| {
        running.system.allow_menu();
        running.system.tray_rect()
    }) else {
        return;
    };
    #[cfg(feature = "devtools")]
    let takes_focus = !lapis_devtools::is_in_background();
    #[cfg(not(feature = "devtools"))]
    let takes_focus = true;
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(WIDTH), px(height(cx))));
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: takes_focus,
        // It has no place yet.
        show: false,
        kind: WindowKind::PopUp,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Blurred,
        ..WindowOptions::default()
    };
    let menu = cx.open_window(options, move |window, cx| {
        lapis_ui::prepare_window(window, cx);
        let menu = cx.new(|cx| TrayMenu::new(window, cx));
        cx.new(|cx| Root::new(menu, window, cx))
    });
    cx.spawn(async move |cx| {
        let menu = match menu.await {
            Ok(menu) => menu,
            Err(error) => return log::error!("the menu of the icon does not open: {error}"),
        };
        let handle = menu.update(cx, |_, window, cx| {
            if let Some(running) = &mut cx.global_mut::<Desktop>().running {
                running.menu = Some(window.window_handle());
            }
            Some((Handle::of(window)?, (GAP * window.scale_factor()) as i32))
        });
        let Ok(Some((handle, gap))) = handle else {
            return;
        };
        let rect = handle.rect();
        let size = POINT {
            x: rect.right - rect.left,
            y: rect.bottom - rect.top,
        };
        let work = work_area(POINT {
            x: icon.left,
            y: icon.top,
        });
        if let Err(error) = handle.place(menu_place(icon, size, gap, work), size) {
            log::warn!("the menu of the icon is in the wrong place: {error}");
        }
        handle.show(takes_focus);
    })
    .detach();
}

/// Once the event is over that led to it: the window still answers that.
fn close(window: &Window, cx: &mut App) {
    window.defer(cx, |window, _| window.remove_window());
}

struct TrayMenu {
    volume: Entity<SliderState>,
    focus: FocusHandle,
    /// By the keys.
    selected: Option<Item>,
    _watching: Vec<Subscription>,
}

impl TrayMenu {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, library, thumbs, settings, artwork) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.thumbs.clone(),
                services.settings.clone(),
                services.artwork.clone(),
            )
        };
        let level = f32::from(settings.read(cx).remembered.volume);
        let volume = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(level));
        let mut watching = vec![
            cx.observe(&playback, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe(&artwork, |_, _, cx| cx.notify()),
            mini::observe(cx),
            cx.observe_in(&settings, window, |this, settings, window, cx| {
                let level = f32::from(settings.read(cx).remembered.volume);
                this.volume.update(cx, |state, cx| {
                    if state.value().end().round() != level {
                        state.set_value(level, window, cx);
                    }
                });
                let size = size(px(WIDTH), px(height(cx)));
                if window.viewport_size() != size {
                    fit(size, window, cx);
                }
                cx.notify();
            }),
            cx.observe(&volume, |_, volume, cx| {
                let level = volume.read(cx).value().end().round() as u8;
                let preferences = services(cx).engine.preferences();
                if preferences.get().remembered.volume != level {
                    preferences.update(|settings| {
                        settings.remembered.volume = level;
                        settings.remembered.muted = false;
                    });
                }
            }),
        ];
        watching.push(cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                close(window, cx);
            }
        }));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            volume,
            focus,
            selected: None,
            _watching: watching,
        }
    }

    fn choose(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let preferences = services(cx).engine.preferences();
        match item {
            Item::Lyrics => {
                now_bar::toggle_desktop_lyrics(cx);
                return;
            }
            Item::Lock => {
                preferences.update(|settings| {
                    settings.desktop_lyrics.locked = !settings.desktop_lyrics.locked;
                });
                return;
            }
            Item::Mini => {
                if mini::window(cx).is_some() {
                    mini::close(cx);
                } else {
                    mini::open(preferences.get().mini_player.view, cx);
                }
                return;
            }
            Item::Open => super::show_main(cx),
            Item::Settings => {
                super::show_main(cx);
                crate::onboarding::after(cx, crate::settings::open);
            }
            Item::Quit => cx.quit(),
        }
        close(window, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let items = items(cx);
        let at = (self.selected).and_then(|item| items.iter().position(|it| *it == item));
        match event.keystroke.key.as_str() {
            "escape" => close(window, cx),
            "enter" | "space" => {
                if let Some(item) = self.selected {
                    self.choose(item, window, cx);
                }
            }
            "down" => self.selected = Some(items[at.map_or(0, |at| (at + 1) % items.len())]),
            "up" => {
                let last = items.len() - 1;
                self.selected =
                    Some(items[at.map_or(last, |at| at.checked_sub(1).unwrap_or(last))]);
            }
            "left" => now_bar::turn_volume(-STEP, cx),
            "right" => now_bar::turn_volume(STEP, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn head(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let now = Now::get(cx);
        let trouble = now::trouble(cx);
        let art = match &now {
            Some(now) => artwork::cover(&now.artwork, now.seed, px(48.), window, cx),
            None => CoverArt::Seed(0),
        };
        let theme = cx.theme();
        let (title, by) = match &now {
            Some(now) => (now.title.clone(), now.by_text()),
            None => ("没有在播放".into(), "".into()),
        };
        div()
            .h(px(HEAD))
            .pl(px(8.))
            .pr(px(6.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("cover")
                    .flex_none()
                    .cursor_pointer()
                    .on_click(
                        cx.listener(|this, _, window, cx| this.choose(Item::Open, window, cx)),
                    )
                    .child(Cover::new(art, px(48.)).radius(theme.radius_md)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_size(theme.text_small)
                            .text_color(theme.text_secondary)
                            .children(trouble.as_ref().map(|trouble| {
                                Icon::new(trouble.icon).size(px(13.)).color(theme.danger)
                            }))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .child(trouble.map_or(by, |trouble| trouble.text)),
                            ),
                    ),
            )
            .children(now.map(|now| {
                let heart = now.like_button("tray-like", cx);
                let thumb = now.thumb_button("tray-thumb", cx);
                div()
                    .children(heart)
                    .children(thumb.map(|it| it.size(px(26.))))
            }))
    }

    fn transport(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let playback = services(cx).playback.read(cx);
        let queue = &playback.snapshot().queue;
        let idle = playback.track().is_none();
        let now = Now::get(cx);
        let is_episode = now.as_ref().is_some_and(Now::is_episode);
        let is_roaming = queue.is_roaming();
        let mode = playback.mode();
        let button = |id: &'static str, icon: IconName| BarButton::new(id, icon).size(px(36.));
        let skip = |id: &'static str, icon: IconName| {
            button(id, icon).icon_size(px(20.)).color(theme.text)
        };
        let first = if is_episode {
            let speed = services(cx).settings.read(cx).remembered.podcast_speed;
            BarButton::text("tray-speed", now::speed_name(speed))
                .size(px(36.))
                .act(|_, cx| {
                    now_bar::next_speed(cx);
                    None
                })
        } else if is_roaming {
            let repeats = queue.roam().repeats();
            button("tray-mode", IconName::RepeatOne)
                .on(repeats)
                .act(move |_, cx| {
                    services(cx).engine.player().set_roam_repeat(!repeats);
                    None
                })
        } else {
            button("tray-mode", now::mode_icon(mode))
                .disabled(idle)
                .act(|_, cx| {
                    let playback = services(cx).playback.clone();
                    let next = playback.read(cx).next_mode(cx);
                    playback.update(cx, |playback, cx| playback.choose_mode(next, false, cx));
                    None
                })
        };
        let back = match (is_episode, is_roaming) {
            (true, _) => BarButton::text("tray-back", "−15")
                .size(px(36.))
                .color(theme.text),
            (_, true) => button("tray-back", IconName::ThumbsDown),
            _ => skip("tray-back", IconName::SkipBackFilled),
        };
        let on = if is_episode {
            BarButton::text("tray-on", "+15")
                .size(px(36.))
                .color(theme.text)
        } else {
            skip("tray-on", IconName::SkipForwardFilled)
        };
        let playing = playback.is_playing();
        let icon = if playing {
            IconName::PauseFilled
        } else {
            IconName::PlayFilled
        };
        let (rest, hover) = (theme.ink(0.1), theme.ink(0.16));
        let shows_queue = !(idle || is_roaming || is_episode);
        div()
            .h(px(TRANSPORT))
            .px(px(6.))
            .flex()
            .items_center()
            .justify_between()
            .child(first)
            .child(back.disabled(idle).act(|_, cx| {
                super::press(1, cx);
                None
            }))
            .child(
                div()
                    .id("tray-play")
                    .size(px(40.))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rest)
                    .when(idle, |button| button.opacity(0.35))
                    .when(!idle, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |style| style.bg(hover))
                            .on_click(|_, _, cx| super::press(2, cx))
                    })
                    .child(Icon::new(icon).size(px(18.)).color(theme.text)),
            )
            .child(
                on.disabled(idle || (is_roaming && queue.roam().is_waiting()))
                    .act(|_, cx| {
                        super::press(3, cx);
                        None
                    }),
            )
            .child(div().size(px(36.)).when(shows_queue, |place| {
                place.child(button("tray-queue", IconName::ListMusic).act(|window, cx| {
                    mini::open(MiniView::Queue, cx);
                    close(window, cx);
                    None
                }))
            }))
    }

    fn volume(&self, cx: &App) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let remembered = &services(cx).settings.read(cx).remembered;
        let muted = remembered.muted;
        let level = if muted { 0 } else { remembered.volume };
        let icon = match level {
            0 => IconName::VolumeX,
            1..50 => IconName::Volume1,
            _ => IconName::Volume2,
        };
        div()
            .id("tray-volume")
            .h(px(VOLUME))
            .pl(px(6.))
            .pr(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .on_scroll(|event: &ScrollEvent, _, cx| {
                let up = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y,
                    ScrollDelta::Pixels(pixels) => pixels.y.as_f32(),
                };
                if up != 0. {
                    now_bar::turn_volume(if up > 0. { STEP } else { -STEP }, cx);
                }
            })
            .child(
                BarButton::new("tray-mute", icon)
                    .size(px(32.))
                    .icon_size(px(17.))
                    .act(move |_, cx| {
                        let preferences = services(cx).engine.preferences();
                        preferences.update(|settings| settings.remembered.muted = !muted);
                        None
                    }),
            )
            .child(div().flex_1().child(Slider::new(&self.volume)))
            .child(
                div()
                    .flex_none()
                    .w(px(26.))
                    .flex()
                    .justify_end()
                    .text_size(theme.text_small)
                    .text_color(theme.text_secondary)
                    .font_features(format::tabular())
                    .child(level.to_string()),
            )
    }

    fn row(&self, item: Item, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let lyrics = &services(cx).settings.read(cx).desktop_lyrics;
        let (id, icon, label, switch) = match item {
            Item::Lyrics => ("lyrics", IconName::Captions, "桌面歌词", Some(lyrics.shown)),
            Item::Lock => ("lock", IconName::Lock, "锁定桌面歌词", Some(lyrics.locked)),
            Item::Mini => {
                let shown = mini::window(cx).is_some();
                let icon = IconName::PictureInPicture;
                ("mini", icon, "迷你播放器", Some(shown))
            }
            Item::Open => ("open", IconName::AppWindow, "打开 lapis", None),
            Item::Settings => ("settings", IconName::Settings, "设置", None),
            Item::Quit => ("quit", IconName::Power, "退出", None),
        };
        let theme = cx.theme();
        let (hover, pressed) = (theme.hover, theme.pressed);
        div()
            .id(id)
            .h(px(ROW))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(theme.radius_sm)
            .when(item == Item::Open, |row| {
                row.font_weight(FontWeight::SEMIBOLD)
            })
            .when(self.selected == Some(item), |row| row.bg(hover))
            .hover(move |style| style.bg(hover))
            .active(move |style| style.bg(pressed))
            // Only one of them is lit.
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if this.selected.take().is_some() {
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.choose(item, window, cx)))
            .child(Icon::new(icon).size(px(16.)).color(theme.text_secondary))
            .child(div().flex_1().child(label))
            .children(switch.map(ItemSwitch::new))
    }
}

/// Gives the window another height, with its lower edge where it was.
fn fit(size: gpui::Size<gpui::Pixels>, window: &Window, cx: &App) {
    let scale = window.scale_factor();
    let grown = ((size.height - window.viewport_size().height).as_f32() * scale).round() as i32;
    let Some(handle) = Handle::of(window) else {
        return;
    };
    later(cx, move || {
        let rect = handle.rect();
        let at = POINT {
            x: rect.left,
            y: rect.top - grown,
        };
        let size = POINT {
            x: rect.right - rect.left,
            y: rect.bottom - rect.top + grown,
        };
        if let Err(error) = handle.place(at, size) {
            log::warn!("the menu of the icon has the wrong height: {error}");
        }
    });
}

fn line(cx: &App) -> AnyElement {
    div()
        .h(px(LINE))
        .px(px(8.))
        .flex()
        .items_center()
        .child(div().h(px(1.)).w_full().bg(cx.theme().divider))
        .into_any_element()
}

impl Render for TrayMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let head = self.head(window, cx).into_any_element();
        let mut rows = vec![line(cx)];
        for &item in items(cx) {
            if item == Item::Open {
                rows.push(line(cx));
            }
            rows.push(self.row(item, cx).into_any_element());
        }
        let theme = cx.theme();
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .p(px(EDGE))
            .flex()
            .flex_col()
            // What is behind the window shows through, blurred by the system.
            // What is behind shows more through a light one.
            .bg(theme
                .window
                .opacity(if theme.is_dark() { 0.86 } else { 0.94 }))
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(head)
            .child(self.transport(cx))
            .child(self.volume(cx))
            .children(rows)
    }
}
