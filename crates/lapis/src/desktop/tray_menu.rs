//! The menu of the icon in the notification area: a small window of its own,
//! which goes as soon as something else is used.

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, FontWeight, IntoElement, KeyDownEvent,
    MouseButton, Render, ScrollDelta, ScrollEvent, Subscription, Window, WindowOptions, div,
    prelude::*, px, size,
};
use gpui_base::Root;
use lapis_store::settings::MiniView;
use lapis_ui::{
    ActiveTheme, BarButton, Cover, CoverArt, Ground, Grounded, Icon, IconName, ItemSwitch, Slider,
    SliderState, format,
};
use windows::Win32::Foundation::POINT;

use super::{
    Desktop,
    geometry::{physical, size_of_rect},
    mini,
    system::menu_place,
    window::{Handle, later, popup, work_area},
};
use crate::app::scale;
use crate::data::artwork;
use crate::playing::{
    controls::volume_slider,
    now::{self, Now},
    playback::Playback,
    transport::{self, Back, Buttons, VOLUME_STEP},
};
use crate::seams;
use crate::services::services;
use crate::text::{common, desktop as text};

const WIDTH: f32 = 296.;
const EDGE: f32 = 6.;
const HEAD: f32 = 60.;
const TRANSPORT: f32 = 52.;
const VOLUME: f32 = 44.;
const LINE: f32 = 9.;
const ROW: f32 = 32.;
/// Between the menu and the taskbar. The window ends there: beyond, it would
/// lie over the icons.
const GAP: f32 = 6.;
/// Around the other sides of the menu, for its shadow.
const SHADE: f32 = 36.;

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

/// `drawn` says how long that is drawn which is to be so long.
fn height(drawn: impl Fn(f32) -> f32, cx: &App) -> f32 {
    let rows = items(cx).len() as f32 * drawn(ROW);
    drawn(2. * EDGE) + drawn(HEAD) + drawn(TRANSPORT) + drawn(VOLUME) + 2. * drawn(LINE) + rows
}

/// With what is around the menu.
fn window_size(drawn: impl Fn(f32) -> f32, cx: &App) -> gpui::Size<gpui::Pixels> {
    size(
        px(WIDTH + 2. * SHADE),
        px(drawn(SHADE + GAP) + height(&drawn, cx)),
    )
}

/// The same once there is a window, which knows the pixels.
fn drawn_size(window: &Window, cx: &App) -> gpui::Size<gpui::Pixels> {
    window_size(|length| window.box_length(px(length)).as_f32(), cx)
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
        if !seams::is_in_background() {
            running.system.allow_menu();
        }
        running.system.tray_rect()
    }) else {
        return;
    };
    let scale = scale::now(cx);
    let options = WindowOptions {
        focus: !seams::is_in_background(),
        ..popup(scale.outside(window_size(|length| length, cx)))
    };
    let menu = cx.open_window(options, move |window, cx| {
        window.set_content_scale(scale.factor(), cx);
        lapis_ui::prepare_window(window, cx);
        seams::name_window("tray", window, cx);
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
            let scale = window.scale_factor();
            let around = [SHADE, GAP].map(|it| physical(it, scale));
            let size = drawn_size(window, cx).map(|length| physical(length.as_f32(), scale));
            let size = POINT {
                x: size.width,
                y: size.height,
            };
            Some((Handle::of(window)?, size, around))
        });
        let Ok(Some((handle, size, [shade, gap]))) = handle else {
            return;
        };
        let work = work_area(POINT {
            x: icon.left,
            y: icon.top,
        });
        let menu = POINT {
            x: size.x - 2 * shade,
            y: size.y - shade - gap,
        };
        let mut at = menu_place(icon, menu, gap, work);
        at.x -= shade;
        at.y -= shade;
        if let Err(error) = handle.place(at, size) {
            log::warn!("the menu of the icon is in the wrong place: {error}");
        }
        handle.show(!seams::is_in_background());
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
        let (volume, volume_watching) = volume_slider(window, cx);
        let mut watching = vec![
            cx.observe(&playback, |_, _, cx| cx.notify()),
            cx.observe(&library, |_, _, cx| cx.notify()),
            cx.observe(&thumbs, |_, _, cx| cx.notify()),
            cx.observe(&artwork, |_, _, cx| cx.notify()),
            mini::observe(cx),
            cx.observe_in(&settings, window, |_, _, window, cx| {
                fit(drawn_size(window, cx).height, window, cx);
                cx.notify();
            }),
        ];
        watching.extend(volume_watching);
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
        match item {
            Item::Lyrics => {
                transport::toggle_desktop_lyrics(cx);
                return;
            }
            Item::Lock => {
                crate::settings::change(cx, |settings| {
                    settings.desktop_lyrics.locked = !settings.desktop_lyrics.locked;
                });
                return;
            }
            Item::Mini => {
                mini::toggle(cx);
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
            "enter" | "space" => match self.selected {
                Some(item) => self.choose(item, window, cx),
                None => return,
            },
            key @ ("down" | "up") => {
                let last = items.len() - 1;
                let next = match at {
                    None if key == "down" => 0,
                    None => last,
                    Some(at) if key == "down" => (at + 1) % items.len(),
                    Some(at) => at.checked_sub(1).unwrap_or(last),
                };
                self.selected = Some(items[next]);
                // Where the user is now, not at what was clicked before.
                window.focus(&self.focus, cx);
            }
            "left" => transport::turn_volume(-VOLUME_STEP, cx),
            "right" => transport::turn_volume(VOLUME_STEP, cx),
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
            None => (text::nothing_playing().into(), "".into()),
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
                                    .child(trouble.map_or(by, |trouble| trouble.text.into())),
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
        let buttons = Buttons::get(cx);
        let idle = !buttons.is_there;
        let mode = playback.mode();
        let button = |id: &'static str, icon: IconName| BarButton::new(id, icon).size(px(36.));
        let skip = |id: &'static str, icon: IconName| {
            button(id, icon).icon_size(px(20.)).color(theme.text)
        };
        let first = if buttons.is_episode() {
            let speed = services(cx).settings.read(cx).remembered.podcast_speed;
            BarButton::text("tray-speed", now::speed_name(speed))
                .size(px(36.))
                .act(|_, cx| {
                    transport::next_speed(cx);
                    None
                })
        } else if buttons.back == Back::Dislike {
            let repeats = playback.snapshot().queue.roam().repeats();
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
                    playback.update(cx, Playback::turn_mode);
                    None
                })
        };
        let back = match buttons.back {
            Back::Leap => BarButton::text("tray-back", "−15")
                .size(px(36.))
                .color(theme.text),
            Back::Dislike => button("tray-back", IconName::ThumbsDown),
            Back::Previous => skip("tray-back", IconName::SkipBackFilled),
        };
        let on = if buttons.is_episode() {
            BarButton::text("tray-on", "+15")
                .size(px(36.))
                .color(theme.text)
        } else {
            skip("tray-on", IconName::SkipForwardFilled)
        };
        let (icon, _) = buttons.play_face();
        let (rest, hover) = (theme.ink(0.1), theme.ink(0.16));
        let shows_queue = !idle && buttons.back == Back::Previous;
        div()
            .h(px(TRANSPORT))
            .px(px(6.))
            .flex()
            .items_center()
            .justify_between()
            .child(first)
            .child(back.disabled(idle).act(|_, cx| {
                transport::back(cx);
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
                            .on_click(|_, _, cx| services(cx).playback.read(cx).toggle(cx))
                    })
                    .child(Icon::new(icon).size(px(18.)).color(theme.text)),
            )
            .child(on.disabled(!buttons.can_go_on()).act(|_, cx| {
                transport::on(cx);
                None
            }))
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
                    let step = if up > 0. { VOLUME_STEP } else { -VOLUME_STEP };
                    transport::turn_volume(step, cx);
                }
            })
            .child(
                BarButton::new("tray-mute", icon)
                    .size(px(32.))
                    .icon_size(px(17.))
                    .act(move |_, cx| {
                        crate::settings::change(cx, |settings| settings.remembered.muted = !muted);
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
            Item::Lyrics => {
                let label = common::desktop_lyrics();
                ("lyrics", IconName::Captions, label, Some(lyrics.shown))
            }
            Item::Lock => {
                let label = text::tray_lock_lyrics();
                ("lock", IconName::Lock, label, Some(lyrics.locked))
            }
            Item::Mini => {
                let shown = mini::window(cx).is_some();
                let icon = IconName::PictureInPicture;
                ("mini", icon, text::tray_mini(), Some(shown))
            }
            Item::Open => ("open", IconName::AppWindow, text::tray_open(), None),
            Item::Settings => ("settings", IconName::Settings, common::settings(), None),
            Item::Quit => ("quit", IconName::Power, common::quit(), None),
        };
        let theme = cx.theme();
        let hover = theme.hover;
        let ground = Ground::new(theme.radius_sm)
            .all_round()
            .rest((self.selected == Some(item)).then_some(hover))
            .hover(hover)
            .pressed(theme.pressed);
        div()
            .id(id)
            .h(px(ROW))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(10.))
            .ground(ground)
            .when(item == Item::Open, |row| {
                row.font_weight(FontWeight::SEMIBOLD)
            })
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
fn fit(height: gpui::Pixels, window: &Window, cx: &App) {
    let scale = window.scale_factor();
    let [now, wanted] = [window.viewport_size().height, height]
        .map(|height| (height.as_f32() * scale).round() as i32);
    let grown = wanted - now;
    let Some(handle) = Handle::of(window).filter(|_| grown != 0) else {
        return;
    };
    later(cx, move || {
        let rect = handle.rect();
        let at = POINT {
            x: rect.left,
            y: rect.top - grown,
        };
        let mut size = size_of_rect(rect);
        size.y += grown;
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
        let menu = div()
            .size_full()
            .p(px(EDGE))
            .flex()
            .flex_col()
            .occlude()
            .rounded(theme.radius_lg)
            .bg(theme.raised)
            .shadow(theme.shadow_floating())
            .font(theme.font())
            .text_size(theme.text_body)
            .text_color(theme.text)
            .child(head)
            .child(self.transport(cx))
            .child(self.volume(cx))
            .children(rows)
            // On top, so that it takes no room.
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(theme.radius_lg)
                    .border_1()
                    .border_color(theme.border_strong),
            );
        div()
            .id("around")
            .track_focus(&self.focus)
            // Before the slider and the buttons, which are focused once clicked.
            .capture_key_down(cx.listener(Self::on_key))
            .size_full()
            .pt(px(SHADE))
            .px(px(SHADE))
            .pb(px(GAP))
            // The shadow looks like what is behind it, which is beside the menu.
            .on_mouse_down(MouseButton::Left, |_, window, cx| close(window, cx))
            .on_mouse_down(MouseButton::Right, |_, window, cx| close(window, cx))
            .child(menu.relative())
    }
}

#[cfg(all(test, feature = "devtools"))]
mod tests {
    use gpui::{Modifiers, TestAppContext, point};

    use super::*;
    use crate::made_up;

    #[gpui::test]
    fn the_arrows_find_the_rows_after_the_volume_was_clicked(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (menu, cx) = cx.add_window_view(TrayMenu::new);
        let volume = |cx: &App| services(cx).settings.read(cx).remembered.volume;
        cx.simulate_resize(size(px(WIDTH + 2. * SHADE), px(450.)));
        let down = SHADE + EDGE + HEAD + TRANSPORT + VOLUME / 2.;
        let at = point(px(SHADE + 150.), px(down));
        cx.simulate_click(at, Modifiers::none());
        let clicked = cx.read(volume);
        assert!((30..70).contains(&clicked), "the slider is there");

        cx.simulate_keystrokes("down down");
        assert_eq!(cx.read(|cx| menu.read(cx).selected), Some(Item::Mini));
        assert_eq!(cx.read(volume), clicked);
        cx.simulate_keystrokes("left");
        assert_eq!(cx.read(volume), clicked - VOLUME_STEP as u8);
    }

    #[gpui::test]
    fn the_rows_fill_the_window_at_every_scale(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (_menu, cx) = cx.add_window_view(|window, cx| {
            lapis_ui::center_exactly(window);
            TrayMenu::new(window, cx)
        });
        for scale in [1., 1.25, 1.5, 1.875, 2.25] {
            let room = cx.update(|window, cx| {
                window.set_scale_factor(scale);
                drawn_size(window, cx)
            });
            cx.simulate_resize(room);
            cx.update(|window, cx| {
                window.set_scale_factor(scale);
                window.draw(cx).clear(cx);
                let boxes = window.layout_boxes();
                let rows = boxes.iter().filter(|it| it.size.height == px(ROW).into());
                let last = rows.map(|row| row.bounds.bottom().as_f32());
                let last = last.fold(0., f32::max);
                let below = (room.height.as_f32() - last - EDGE - GAP) * scale;
                assert!(below.abs() <= 1.5, "{below} pixels are left at {scale}");
                assert_eq!(lapis_devtools::uneven(window), Default::default());
            });
        }
    }
}
