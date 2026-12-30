//! The player buttons, shared by every view that shows the current track.
//! Podcasts and roaming replace some of the buttons used for songs.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, Context, ElementId, Entity, Hsla, IntoElement, Pixels, Subscription, Window,
    div, prelude::*, px,
};
use lapis_model::{MetIn, SongId};
use lapis_player::Timer;
use lapis_store::{
    Settings,
    settings::{ModeAnimation, Output},
};
use lapis_ui::{
    ActiveTheme, BarButton, ContextMenu, DropdownMenu, FloatRegion, IconName, Menu, MenuItem,
    MenuTrigger, ModeButton, MorphStyle, Popover, Segmented, Slider, SliderState, Toast,
    VolumeButton, format, refresh_menu, toast,
};

use crate::playing::now;
use crate::playing::playback::Playback;
use crate::playing::roaming::{self, Reasons};
use crate::playing::transport::{self, Back, Buttons, SPEEDS, player, queue};
use crate::services::services;
use crate::settings::{self, Section};
use crate::text::{common, playing, playing_controls as text};

/// The range of the podcast speed slider.
const SLOWEST: f32 = 0.5;
const FASTEST: f32 = 3.;
/// The choices for the sleep timer, in minutes.
const SLEEPS: [u64; 4] = [15, 30, 45, 60];

/// The size and color of the buttons, and the region their menus open above.
pub struct Fit {
    /// Part of the element IDs, to tell apart the same buttons in several views.
    pub place: &'static str,
    pub region: FloatRegion,
    pub button: Pixels,
    pub icon: Pixels,
    /// The size of the buttons next to the large play button.
    pub skip: Pixels,
    pub skip_icon: Pixels,
    /// Override the default colors of the small buttons and of the buttons next
    /// to the play button.
    pub color: Option<Hsla>,
    pub skip_color: Option<Hsla>,
}

impl Fit {
    /// The sizes used in the player bar.
    pub fn bar(place: &'static str, region: &FloatRegion) -> Self {
        Self {
            place,
            region: region.clone(),
            button: px(32.),
            icon: px(16.),
            skip: px(32.),
            skip_icon: px(17.),
            color: None,
            skip_color: None,
        }
    }

    pub fn id(&self, name: &'static str) -> ElementId {
        (ElementId::from(self.place), name).into()
    }

    /// One of the smaller buttons.
    pub fn button(&self, name: &'static str, icon: IconName) -> BarButton {
        self.small(BarButton::new(self.id(name), icon).icon_size(self.icon))
    }

    fn small(&self, button: BarButton) -> BarButton {
        let button = button.size(self.button);
        match self.color {
            Some(color) => button.color(color),
            None => button,
        }
    }

    fn large(&self, button: BarButton, cx: &App) -> BarButton {
        button
            .size(self.skip)
            .icon_size(self.skip_icon)
            .color(self.skip_color.unwrap_or(cx.theme().text))
    }
}

fn is_episode(cx: &App) -> bool {
    services(cx).playback.read(cx).is_episode()
}

/// A volume slider. Shortcuts and menus can change the volume too, so it stays
/// in sync with the settings.
pub struct VolumeSlider {
    /// From 0 to 100, as in the settings.
    pub state: Entity<SliderState>,
    /// The settings when the mouse button was pressed on the slider, until it is
    /// released.
    held: Rc<RefCell<Option<Arc<Settings>>>>,
    _watching: [Subscription; 2],
}

impl VolumeSlider {
    pub fn new<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Self {
        let settings = services(cx).settings.clone();
        let level = |settings: &Settings| f32::from(settings.remembered.volume);
        let at = level(settings.read(cx));
        let state = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(at));
        let held: Rc<RefCell<Option<Arc<Settings>>>> = Rc::default();
        let follows = {
            let state = state.clone();
            cx.observe_in(&settings, window, move |_, settings, window, cx| {
                let level = level(settings.read(cx));
                state.update(cx, |state, cx| {
                    if state.value().end().round() != level {
                        state.set_value(level, window, cx);
                    }
                });
            })
        };
        let moves = {
            let held = held.clone();
            cx.observe_in(&state, window, move |_, state, window, cx| {
                let percent = state.read(cx).value().end().round() as u8;
                if settings.read(cx).remembered.volume != percent {
                    let held = held.borrow();
                    settings::change(cx, |settings| {
                        // If the output device changes during a drag, the pointer is
                        // still where the volume of the previous one was.
                        if (held.as_ref()).is_none_or(|before| settings.has_sound_of(before)) {
                            settings.remembered.volume = percent;
                            settings.remembered.muted = false;
                        }
                    });
                    let level = level(settings.read(cx));
                    if level != f32::from(percent) {
                        state.update(cx, |state, cx| state.set_value(level, window, cx));
                    }
                }
                cx.notify();
            })
        };
        Self {
            state,
            held,
            _watching: [follows, moves],
        }
    }

    /// The handler for `on_hold` of the slider.
    pub fn on_hold(&self) -> impl Fn(bool, &mut Window, &mut App) + 'static {
        let held = self.held.clone();
        move |is_held, _, cx| *held.borrow_mut() = is_held.then(|| settings::now(cx))
    }
}

/// The state of the buttons. Views that show them must observe it.
pub struct Controls {
    volume: VolumeSlider,
    /// The playback speed of podcasts.
    speed: Entity<SliderState>,
    /// The dislike reasons for the current song, while roaming.
    reasons: Option<(SongId, Reasons)>,
    _watching: [Subscription; 3],
}

impl Controls {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, settings) = {
            let services = services(cx);
            (services.playback.clone(), services.settings.clone())
        };
        let speed = settings.read(cx).remembered.podcast_speed;
        let speed = cx.new(|_| {
            SliderState::new()
                .min(SLOWEST)
                .max(FASTEST)
                .step(0.05)
                .default_value(speed)
        });
        let mut this = Self {
            _watching: [
                cx.observe(&playback, |this, _, cx| this.ask(cx)),
                // Shortcuts and menus can change the speed too.
                cx.observe_in(&settings, window, |this, settings, window, cx| {
                    // An open sound menu shows the equalizer, which changes with the
                    // output device.
                    refresh_menu(window, cx);
                    let speed = settings.read(cx).remembered.podcast_speed;
                    this.speed.update(cx, |state, cx| {
                        if (state.value().end() - speed).abs() > 0.001 {
                            state.set_value(speed, window, cx);
                        }
                    });
                }),
                cx.observe(&speed, |_, speed, cx| {
                    transport::set_speed(speed.read(cx).value().end(), cx);
                    cx.notify();
                }),
            ],
            volume: VolumeSlider::new(window, cx),
            speed,
            reasons: None,
        };
        this.ask(cx);
        this
    }

    /// Requests the dislike reasons for the current song, while roaming.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let song = playback.current().filter(|_| queue(cx).is_roaming());
        if self.reasons.as_ref().map(|(song, _)| *song) != song {
            self.reasons = song.map(|song| {
                let reasons = roaming::dislike_reasons(song, MetIn::Roam, cx);
                (song, reasons)
            });
        }
    }

    pub fn volume(&self, fit: &Fit) -> impl IntoElement + use<> {
        let is_muted = |cx: &App| services(cx).settings.read(cx).remembered.muted;
        let button = VolumeButton::new(
            fit.id("volume"),
            &self.volume.state,
            &fit.region,
            is_muted,
            |muted, _, cx| {
                settings::change(cx, |settings| settings.remembered.muted = muted);
            },
        )
        .size(fit.button)
        .icon_size(fit.icon)
        .on_hold(self.volume.on_hold());
        match fit.color {
            Some(color) => button.color(color),
            None => button,
        }
    }

    /// The playback mode button. While roaming it toggles repeat, and for
    /// podcasts it is the speed button.
    pub fn mode(&self, fit: &Fit, cx: &App) -> AnyElement {
        if is_episode(cx) {
            self.speed_button(fit, cx).into_any_element()
        } else {
            self.mode_button(fit, cx).into_any_element()
        }
    }

    fn mode_button(&self, fit: &Fit, cx: &App) -> impl IntoElement + use<> {
        let roam = queue(cx).is_roaming().then(|| queue(cx).roam().repeats());
        let mode = services(cx).playback.read(cx).mode();
        let (icon, name) = match roam {
            Some(true) => (IconName::RepeatOne, text::stop_repeating()),
            Some(false) => (IconName::RepeatOne, playing::mode_loop_one()),
            None => (now::mode_icon(mode), now::mode_name(mode)),
        };
        let style = morph(services(cx).settings.read(cx).now_playing.mode_animation);
        let button = ModeButton::new(
            fit.id("mode"),
            icon,
            name,
            |_, cx| now::mode_menu(cx),
            move |_, cx| {
                if let Some(repeats) = roam {
                    player(cx).set_roam_repeat(!repeats);
                    return if repeats {
                        common::keep_roaming()
                    } else {
                        playing::mode_loop_one()
                    }
                    .into();
                }
                let playback = services(cx).playback.clone();
                let next = playback.update(cx, Playback::turn_mode);
                now::mode_name(next).into()
            },
        )
        .on(roam == Some(true))
        .style(style)
        .size(fit.button)
        .icon_size(fit.icon)
        .over(&fit.region);
        match fit.color {
            Some(color) => button.color(color),
            None => button,
        }
    }

    fn speed_button(&self, fit: &Fit, cx: &App) -> impl IntoElement + use<> {
        let speed = services(cx).settings.read(cx).remembered.podcast_speed;
        let button = fit
            .small(BarButton::text(
                fit.id("speed-button"),
                now::speed_name(speed),
            ))
            .on(speed != 1.)
            .tooltip(common::speed());
        self.speed_popover(fit.id("speed"), button)
            .over(&fit.region)
    }

    /// The podcast speed popover, opened by `trigger`.
    pub fn speed_popover(&self, id: impl Into<ElementId>, trigger: impl MenuTrigger) -> Popover {
        let state = self.speed.clone();
        Popover::new(id, trigger, move |_, _, cx| {
            let speed = state.read(cx).value().end();
            let chosen = SPEEDS.iter().position(|it| (it - speed).abs() < 0.001);
            let set = state.clone();
            div()
                .w(px(268.))
                .px(px(16.))
                .pt(px(14.))
                .pb(px(16.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_baseline()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child(common::speed()),
                        )
                        .child(
                            div()
                                .text_size(px(17.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .font_features(format::tabular())
                                .child(now::speed_name(speed)),
                        ),
                )
                .child(div().px(px(7.)).child(Slider::new(&state).marks([1.])))
                .child(
                    Segmented::new("speeds", chosen.unwrap_or(usize::MAX))
                        .items(SPEEDS.map(now::speed_name))
                        .tight()
                        .on_change(move |index, window, cx| {
                            set.update(cx, |state, cx| {
                                state.set_value(SPEEDS[index], window, cx);
                            });
                        }),
                )
        })
    }

    /// The button before the play button: the previous song, or a jump back in
    /// podcasts. Roaming cannot go back, so there it is the dislike button.
    pub fn back(&self, fit: &Fit, cx: &App) -> AnyElement {
        match Buttons::get(cx).back {
            Back::Leap => leap_button(fit, true, cx).into_any_element(),
            Back::Dislike => self.dislike_button(fit).into_any_element(),
            Back::Previous => {
                let button = BarButton::new(fit.id("previous"), IconName::SkipBackFilled);
                fit.large(button, cx)
                    .tooltip(common::previous())
                    .act(|_, cx| {
                        player(cx).previous();
                        None
                    })
                    .into_any_element()
            }
        }
    }

    fn dislike_button(&self, fit: &Fit) -> impl IntoElement + use<> {
        let reasons = self.reasons.as_ref().map(|(_, reasons)| reasons.clone());
        let button = fit
            .button("dislike-button", IconName::ThumbsDown)
            .size(fit.skip)
            .icon_size(fit.icon + px(1.))
            .tooltip(common::dislike());
        DropdownMenu::new(fit.id("dislike"), button, move |_, cx| match &reasons {
            Some(reasons) => roaming::reasons_menu(reasons, roaming::dislike, cx),
            None => Menu::new(),
        })
        .over(&fit.region)
    }
}

fn leap_button(fit: &Fit, back: bool, cx: &App) -> BarButton {
    let (name, tip) = if back {
        ("leap-back", common::leap_back())
    } else {
        ("leap-on", common::leap_on())
    };
    // The arrow surrounds the number, so it has to be larger than a plain icon.
    fit.large(BarButton::leap(fit.id(name), back), cx)
        .icon_size(fit.skip_icon + px(4.))
        .tooltip(tip)
        .act(move |_, cx| {
            transport::leap(back, cx);
            None
        })
}

/// The next song, or a jump forward in podcasts.
pub fn forward(fit: &Fit, cx: &App) -> BarButton {
    let buttons = Buttons::get(cx);
    if buttons.is_episode() {
        return leap_button(fit, false, cx);
    }
    fit.large(
        BarButton::new(fit.id("next"), IconName::SkipForwardFilled),
        cx,
    )
    .tooltip(common::next())
    .disabled(buttons.is_waiting)
    .act(|_, cx| {
        player(cx).next();
        None
    })
}

/// The sleep timer button for podcasts.
pub fn sleep_button(fit: &Fit, cx: &App) -> DropdownMenu {
    let timer = services(cx).playback.read(cx).snapshot().timer;
    let tip = match timer {
        None => text::sleep().into(),
        Some(timer @ (Timer::TrackEnd | Timer::ChapterEnd)) => stops_after(timer, cx).into(),
        Some(Timer::At(at)) => text::sleep_stops(rest(at)),
    };
    let sleep = fit
        .button("sleep-button", IconName::Timer)
        .on(timer.is_some())
        .tooltip(tip);
    DropdownMenu::new(fit.id("sleep"), sleep, |_, cx| sleep_menu(cx)).over(&fit.region)
}

pub fn morph(animation: ModeAnimation) -> MorphStyle {
    match animation {
        ModeAnimation::Replace => MorphStyle::Replace,
        ModeAnimation::Blur => MorphStyle::Blur,
        ModeAnimation::Draw => MorphStyle::Draw,
    }
}

/// When the sleep timer stops playback, as text; `None` if no timer is set.
pub fn sleep_text(cx: &App) -> Option<String> {
    let timer = services(cx).playback.read(cx).snapshot().timer?;
    Some(match timer {
        Timer::TrackEnd if is_episode(cx) => text::after_episode().to_owned(),
        Timer::TrackEnd => text::after_song().to_owned(),
        Timer::ChapterEnd => text::after_chapter().to_owned(),
        Timer::At(at) => rest(at),
    })
}

/// What the sleep timer waits for, if not for a point in time.
pub fn stops_after(timer: Timer, cx: &App) -> &'static str {
    match timer {
        Timer::ChapterEnd => text::after_chapter_said(),
        _ if is_episode(cx) => text::after_episode_said(),
        _ => text::after_song_said(),
    }
}

fn rest(at: Instant) -> String {
    format::clock(at.saturating_duration_since(Instant::now()))
}

/// The sleep timer menu. Episodes have a button for it, songs have it in the
/// three-dot menu.
pub fn sleep_menu(cx: &App) -> Menu {
    let playback = services(cx).playback.read(cx);
    let timer = playback.snapshot().timer;
    let track_end = if playback.is_episode() {
        text::after_episode()
    } else {
        text::after_song()
    };
    type Said = fn(u64) -> String;
    let has_chapters = playback.chapters().is_some_and(|it| it.is_cut());
    let (finish, finish_said): (_, Said) = if has_chapters {
        (text::finish_chapter(), |it| text::finish_chapter_said(it))
    } else if playback.is_episode() {
        (text::finish_episode(), |it| text::finish_episode_said(it))
    } else {
        (text::finish_song(), |it| text::finish_song_said(it))
    };
    let finishes = services(cx).settings.read(cx).remembered.timer_finishes;
    let said: Said = if finishes {
        finish_said
    } else {
        |it| text::after_minutes_said(it)
    };
    let title = match timer {
        Some(Timer::At(at)) => text::sleep_left(rest(at)),
        _ => text::sleep().to_owned(),
    };
    let say = |text: String, cx: &mut App| toast(cx, Toast::new(text).icon(IconName::Timer));
    let menu = Menu::new().label(title).item(
        MenuItem::new(track_end)
            .chosen(timer == Some(Timer::TrackEnd))
            .on_select(move |_, cx| {
                player(cx).stop_after_track();
                say(stops_after(Timer::TrackEnd, cx).to_owned(), cx);
            }),
    );
    let menu = SLEEPS.into_iter().fold(menu, |menu, minutes| {
        menu.item(
            MenuItem::new(text::after_minutes(minutes))
                .chosen(false)
                .on_select(move |_, cx| {
                    player(cx).stop_in(Duration::from_secs(minutes * 60));
                    say(said(minutes), cx);
                }),
        )
    });
    let menu =
        menu.separator().item(
            MenuItem::new(finish)
                .switch(finishes)
                .on_select(move |_, cx| {
                    settings::change(cx, |settings| {
                        settings.remembered.timer_finishes = !finishes;
                    });
                }),
        );
    if timer.is_none() {
        return menu;
    }
    let cancel = MenuItem::new(text::cancel_sleep()).on_select(move |_, cx| {
        player(cx).cancel_timer();
        say(text::cancel_sleep_said().to_owned(), cx);
    });
    menu.item(cancel)
}

/// Toggles the desktop lyrics. A right click opens a menu that also has the
/// lyric island.
pub fn lyrics_button(fit: &Fit, cx: &App) -> ContextMenu {
    let shown = services(cx).settings.read(cx).desktop_lyrics.shown;
    let button = fit
        .button("desktop-lyrics", IconName::Captions)
        .on(shown)
        .tooltip(if shown {
            text::hide_lyrics()
        } else {
            text::show_lyrics()
        })
        .act(|_, cx| Some(transport::toggle_desktop_lyrics(cx).into()));
    ContextMenu::new(fit.id("lyrics-menu"), button, |_, cx| lyrics_menu(cx)).over(&fit.region)
}

fn lyrics_menu(cx: &App) -> Menu {
    let settings = services(cx).settings.read(cx);
    Menu::new()
        .item(
            MenuItem::new(common::desktop_lyrics())
                .switch(settings.desktop_lyrics.shown)
                .on_select(|_, cx| {
                    transport::toggle_desktop_lyrics(cx);
                }),
        )
        .item(
            MenuItem::new(common::lyric_island())
                .switch(settings.lyric_island.shown)
                .on_select(|_, cx| {
                    settings::change(cx, |settings| {
                        settings.lyric_island.shown = !settings.lyric_island.shown;
                    });
                }),
        )
}

/// Opens the menu for the output device and the audio effects.
pub fn sound_button(fit: &Fit) -> DropdownMenu {
    let sound = fit
        .button("sound-button", IconName::Sliders)
        .tooltip(text::sound());
    DropdownMenu::new(fit.id("sound"), sound, |_, cx| sound_menu(cx)).over(&fit.region)
}

/// Toggles the queue. `toggle` decides where it is shown.
pub fn queue_button(
    fit: &Fit,
    shown: bool,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> BarButton {
    fit.button("queue-button", IconName::ListMusic)
        .on(shown)
        .tooltip(if shown {
            text::hide_queue()
        } else {
            common::queue()
        })
        .act(move |window, cx| {
            toggle(window, cx);
            None
        })
}

fn sound_menu(cx: &App) -> Menu {
    let settings = services(cx).settings.read(cx).clone();
    let chosen = settings.sound.output.as_ref().map(|output| &output.id);
    let menu = Menu::new().label(common::output_device()).item(
        MenuItem::new(common::system_output())
            .chosen(chosen.is_none())
            .stays()
            .on_select(|_, cx| {
                crate::settings::change(cx, |settings| settings.sound.output = None);
            }),
    );
    let devices = &services(cx).playback.read(cx).snapshot().devices;
    let menu = devices.iter().fold(menu, |menu, device| {
        let (id, name) = (device.id.0.clone(), device.name.clone());
        menu.item(
            MenuItem::new(device.name.clone())
                .chosen(chosen == Some(&device.id.0))
                .stays()
                .on_select(move |_, cx| {
                    let output = Output {
                        id: id.clone(),
                        name: name.clone(),
                    };
                    crate::settings::change(cx, |settings| settings.sound.output = Some(output));
                }),
        )
    });
    let (normalize, fades) = (settings.sound.normalize, settings.crossfade.seconds > 0);
    menu.separator()
        .label(text::effects())
        .item(
            MenuItem::new(common::normalize())
                .switch(normalize)
                .on_select(move |_, cx| {
                    crate::settings::change(cx, |settings| settings.sound.normalize = !normalize);
                }),
        )
        .item(
            MenuItem::new(text::crossfade())
                .switch(fades)
                .on_select(move |_, cx| {
                    let seconds = if fades { 0 } else { FADE };
                    settings::change(cx, |settings| settings.crossfade.seconds = seconds);
                }),
        )
        .item(
            MenuItem::new(common::equalizer())
                .hint(settings::equalizer_name(&settings.equalizer))
                .on_select(|_, cx| settings::open_at(Section::Equalizer, "", cx)),
        )
        .separator()
        .item(
            MenuItem::new(text::sound_settings())
                .on_select(|_, cx| settings::open_at(Section::Sound, "", cx)),
        )
}

/// The crossfade duration set when the menu turns crossfade on, in seconds.
const FADE: u8 = 6;

#[cfg(all(test, feature = "devtools"))]
pub mod tests {
    use gpui::{Modifiers, MouseButton, Point, Render, TestAppContext, VisualTestContext, point};
    use lapis_store::settings::Motion;
    use lapis_ui::FloatLayer;

    use super::*;
    use crate::made_up;

    /// Drags a volume slider, whose middle is at `at`, while the output device
    /// changes. The new device has to keep its volume.
    pub fn drag_across_devices(at: Point<Pixels>, cx: &mut VisualTestContext) {
        let volume =
            |cx: &VisualTestContext| cx.read(|cx| services(cx).settings.read(cx).remembered.volume);
        let switch = |device: &str, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                settings::change(cx, |settings| settings.use_output(&device.into()));
            });
            cx.run_until_parked();
        };
        made_up::until(cx, "the output device", |cx| {
            let settings = services(cx).engine.preferences().get();
            settings.remembered.output.is_some()
        });
        switch("headphones", cx);
        cx.update(|_, cx| settings::change(cx, |settings| settings.remembered.volume = 10));
        let none = Modifiers::none();
        let left = Some(MouseButton::Left);
        // In the first round, the pointer moves before the device changes. In the
        // second one, it only holds the thumb.
        for moves in [true, false] {
            switch("speakers", cx);
            cx.simulate_click(at, none);
            let chosen = volume(cx);
            assert!((30..70).contains(&chosen), "missed the slider: {chosen}");
            cx.simulate_mouse_down(at, MouseButton::Left, none);
            if moves {
                cx.simulate_mouse_move(at + point(px(10.), px(0.)), left, none);
                cx.simulate_mouse_move(at + point(px(20.), px(0.)), left, none);
                assert!(volume(cx) > chosen);
            }
            switch("headphones", cx);
            assert_eq!(volume(cx), 10);
            for step in 1..4 {
                let to = at + point(px(20. + 5. * step as f32), px(0.));
                cx.simulate_mouse_move(to, left, none);
                assert_eq!(volume(cx), 10);
            }
            cx.simulate_mouse_up(at, MouseButton::Left, none);
            assert_eq!(volume(cx), 10);
        }
        // The next drag works again.
        cx.simulate_click(at, none);
        assert!(volume(cx) > 30);
    }

    struct Bar {
        controls: Entity<Controls>,
        region: FloatRegion,
    }

    impl Render for Bar {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let button = self
                .controls
                .read(cx)
                .volume(&Fit::bar("test", &self.region));
            let bar = div().relative().child(self.region.measure()).child(button);
            div()
                .size_full()
                .flex()
                .flex_col()
                .justify_end()
                .items_center()
                .child(bar)
                .child(FloatLayer::new())
        }
    }

    #[gpui::test]
    fn a_drag_ends_when_the_output_device_changes(cx: &mut TestAppContext) {
        let _world = made_up::start(cx);
        let (_bar, cx) = cx.add_window_view(|window, cx| Bar {
            controls: cx.new(|cx| Controls::new(window, cx)),
            region: FloatRegion::new(),
        });
        // Otherwise the strip still grows while the test clicks on it.
        cx.update(|_, cx| {
            settings::change(cx, |settings| settings.appearance.motion = Motion::Reduced);
        });
        cx.run_until_parked();
        let size = cx.update(|window, _| window.viewport_size());
        let button = point(size.width / 2., size.height - px(16.));
        cx.simulate_click(button, Modifiers::none());
        cx.run_until_parked();
        let strip = cx.debug_bounds("volume-strip").expect("the strip is open");
        // The slider is between the mute button and the number.
        let at = point(
            strip.left() + px(8. + 32. + 8. + 6. + 75.),
            strip.center().y,
        );
        drag_across_devices(at, cx);
    }
}
