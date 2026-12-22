//! The buttons that work the player, the same wherever something shows what
//! plays. Those for a podcast and for roaming stand where a song has its own.

use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Context, ElementId, Entity, Hsla, IntoElement, Pixels, Subscription, Task,
    Window, div, prelude::*, px,
};
use lapis_model::{DislikeAbout, DislikeReason, MetIn, SongId};
use lapis_player::Timer;
use lapis_store::{
    Settings,
    settings::{ModeAnimation, Output},
};
use lapis_ui::{
    ActiveTheme, BarButton, DropdownMenu, FloatRegion, IconName, Menu, MenuItem, MenuTrigger,
    ModeButton, MorphStyle, Popover, Segmented, Slider, SliderState, Toast, VolumeButton, format,
    toast,
};

use crate::now;
use crate::roaming;
use crate::services::services;
use crate::settings::{self, Section};
use crate::transport::{self, Back, Buttons, SPEEDS, player, queue};

/// What the speed can be set to.
const SLOWEST: f32 = 0.5;
const FASTEST: f32 = 3.;
/// In minutes.
const SLEEPS: [u64; 4] = [15, 30, 45, 60];

/// How the buttons look, and what opens from them stays clear of.
pub struct Fit {
    /// Tells the buttons of one place from those of another.
    pub place: &'static str,
    pub region: FloatRegion,
    pub button: Pixels,
    pub icon: Pixels,
    /// Those beside the large one.
    pub skip: Pixels,
    pub skip_icon: Pixels,
    /// Instead of that of text on glass, and of text beside the large one.
    pub color: Option<Hsla>,
    pub skip_color: Option<Hsla>,
}

impl Fit {
    /// As in the player bar.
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

/// A slider for the volume. A key or a menu may change that as well, so it goes
/// by the settings as long as the subscriptions are kept.
pub fn volume_slider<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
) -> (Entity<SliderState>, [Subscription; 2]) {
    let settings = services(cx).settings.clone();
    let level = |settings: &Settings| f32::from(settings.remembered.volume);
    let at = level(settings.read(cx));
    let slider = cx.new(|_| SliderState::new().min(0.).max(100.).default_value(at));
    let follows = {
        let slider = slider.clone();
        cx.observe_in(&settings, window, move |_, settings, window, cx| {
            let level = level(settings.read(cx));
            slider.update(cx, |state, cx| {
                if state.value().end().round() != level {
                    state.set_value(level, window, cx);
                }
            });
        })
    };
    let moves = cx.observe(&slider, |_, slider, cx| {
        let percent = slider.read(cx).value().end().round() as u8;
        let preferences = services(cx).engine.preferences();
        if preferences.get().remembered.volume != percent {
            preferences.update(|settings| {
                settings.remembered.volume = percent;
                settings.remembered.muted = false;
            });
        }
        cx.notify();
    });
    (slider, [follows, moves])
}

/// What the buttons keep. Whoever shows them observes it.
pub struct Controls {
    /// From 0 to 100, as in the settings.
    volume: Entity<SliderState>,
    /// Of podcasts.
    speed: Entity<SliderState>,
    /// What can be said against a song while roaming, and which one.
    reasons: (Option<SongId>, Rc<[DislikeReason]>),
    asking: Task<()>,
    _watching: [Subscription; 5],
}

impl Controls {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, settings) = {
            let services = services(cx);
            (services.playback.clone(), services.settings.clone())
        };
        let (volume, [volume_follows, volume_moves]) = volume_slider(window, cx);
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
                // A key or a menu changes it as well.
                cx.observe_in(&settings, window, |this, settings, window, cx| {
                    let speed = settings.read(cx).remembered.podcast_speed;
                    this.speed.update(cx, |state, cx| {
                        if (state.value().end() - speed).abs() > 0.001 {
                            state.set_value(speed, window, cx);
                        }
                    });
                }),
                volume_follows,
                volume_moves,
                cx.observe(&speed, |_, speed, cx| {
                    transport::set_speed(speed.read(cx).value().end(), cx);
                    cx.notify();
                }),
            ],
            volume,
            speed,
            reasons: (None, Rc::new([])),
            asking: Task::ready(()),
        };
        this.ask(cx);
        this
    }

    /// Finds out what can be said against the song, while roaming.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let playback = services(cx).playback.read(cx);
        let song = playback.current().filter(|_| queue(cx).is_roaming());
        if self.reasons.0 == song {
            return;
        }
        self.reasons = (song, Rc::new([]));
        let Some(song) = song else {
            return;
        };
        let reasons = services(cx).ask(|it| it.dislike_reasons(song, MetIn::Roam));
        self.asking = cx.spawn(async move |this, cx| {
            let Ok(reasons) = reasons.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.reasons.1 = reasons.into();
                cx.notify();
            });
        });
    }

    pub fn volume(&self, fit: &Fit, cx: &App) -> impl IntoElement + use<> {
        let is_muted = |cx: &App| services(cx).settings.read(cx).remembered.muted;
        let button = VolumeButton::new(
            fit.id("volume"),
            &self.volume,
            &fit.region,
            is_muted(cx),
            is_muted,
            |muted, _, cx| {
                let preferences = services(cx).engine.preferences();
                if preferences.get().remembered.muted != muted {
                    preferences.update(|settings| settings.remembered.muted = muted);
                }
            },
        )
        .size(fit.button)
        .icon_size(fit.icon);
        match fit.color {
            Some(color) => button.color(color),
            None => button,
        }
    }

    /// How the queue is gone through; what repeats while roaming; and how fast a
    /// podcast plays.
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
            Some(true) => (IconName::RepeatOne, "关闭单曲循环"),
            Some(false) => (IconName::RepeatOne, "单曲循环"),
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
                        "继续漫游"
                    } else {
                        "单曲循环"
                    }
                    .into();
                }
                let playback = services(cx).playback.clone();
                let next = playback.read(cx).next_mode(cx);
                playback.update(cx, |playback, cx| playback.choose_mode(next, false, cx));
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

    /// How fast a podcast plays.
    fn speed_button(&self, fit: &Fit, cx: &App) -> impl IntoElement + use<> {
        let speed = services(cx).settings.read(cx).remembered.podcast_speed;
        let button = fit
            .small(BarButton::text(
                fit.id("speed-button"),
                now::speed_name(speed),
            ))
            .on(speed != 1.)
            .tooltip("播放速度");
        self.speed_popover(fit.id("speed"), button)
            .over(&fit.region)
    }

    /// Sets how fast podcasts play, from whatever button.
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
                                .child("播放速度"),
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

    /// Goes back: to the song before, by some seconds in a podcast. Roaming has
    /// no way back; one can only say what is wrong with the song.
    pub fn back(&self, fit: &Fit, cx: &App) -> AnyElement {
        match Buttons::get(cx).back {
            Back::Leap => leap_button(fit, true, cx).into_any_element(),
            Back::Dislike => self.dislike_button(fit).into_any_element(),
            Back::Previous => {
                let button = BarButton::new(fit.id("previous"), IconName::SkipBackFilled);
                fit.large(button, cx)
                    .tooltip("上一首")
                    .act(|_, cx| {
                        player(cx).previous();
                        None
                    })
                    .into_any_element()
            }
        }
    }

    /// Tells the service that the song is not wanted. It stands where the way
    /// back is otherwise: roaming has none.
    fn dislike_button(&self, fit: &Fit) -> impl IntoElement + use<> {
        let reasons = self.reasons.1.clone();
        let button = fit
            .button("dislike-button", IconName::ThumbsDown)
            .size(fit.skip)
            .icon_size(fit.icon + px(1.))
            .tooltip("不喜欢");
        DropdownMenu::new(fit.id("dislike"), button, move |_, _| {
            reasons.iter().fold(Menu::new(), |menu, reason| {
                let icon = match reason.about {
                    _ if !reason.undoable => IconName::Clock,
                    DislikeAbout::Song => IconName::Music,
                    DislikeAbout::Artist => IconName::MicVocal,
                };
                let reason = reason.clone();
                menu.item(
                    MenuItem::new(reason.label.clone())
                        .icon(icon)
                        .on_select(move |_, cx| {
                            roaming::dislike(reason.clone(), cx);
                        }),
                )
            })
        })
        .over(&fit.region)
    }
}

fn leap_button(fit: &Fit, back: bool, cx: &App) -> BarButton {
    let (name, tip) = if back {
        ("leap-back", "快退 15 秒")
    } else {
        ("leap-on", "快进 15 秒")
    };
    // The arrow goes around the number, so it is larger than a plain icon.
    fit.large(BarButton::leap(fit.id(name), back), cx)
        .icon_size(fit.skip_icon + px(4.))
        .tooltip(tip)
        .act(move |_, cx| {
            transport::leap(back, cx);
            None
        })
}

/// The next song, or on by some seconds in a podcast.
pub fn forward(fit: &Fit, cx: &App) -> BarButton {
    let buttons = Buttons::get(cx);
    if buttons.is_episode() {
        return leap_button(fit, false, cx);
    }
    fit.large(
        BarButton::new(fit.id("next"), IconName::SkipForwardFilled),
        cx,
    )
    .tooltip("下一首")
    .disabled(buttons.is_waiting)
    .act(|_, cx| {
        player(cx).next();
        None
    })
}

/// When a podcast is to stop.
pub fn sleep_button(fit: &Fit, cx: &App) -> DropdownMenu {
    let timer = services(cx).playback.read(cx).snapshot().timer;
    let tip = match timer {
        None => "定时关闭".into(),
        Some(Timer::TrackEnd) => "播完这一期就停".into(),
        Some(Timer::At(at)) => format!("{} 后停止播放", rest(at)),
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

/// When what plays is to stop, in words; `None` if it is not to.
pub fn sleep_text(cx: &App) -> Option<String> {
    let timer = services(cx).playback.read(cx).snapshot().timer?;
    Some(match timer {
        Timer::TrackEnd if is_episode(cx) => "播完这一期".to_owned(),
        Timer::TrackEnd => "播完这首".to_owned(),
        Timer::At(at) => rest(at),
    })
}

fn rest(at: Instant) -> String {
    format::clock(at.saturating_duration_since(Instant::now()))
}

/// When what plays is to stop. An episode has it on a button, a song behind the
/// three dots.
pub fn sleep_menu(cx: &App) -> Menu {
    let timer = services(cx).playback.read(cx).snapshot().timer;
    let (track_end, till_then) = if is_episode(cx) {
        ("播完这一期", "播完这一期就停")
    } else {
        ("播完这首", "播完这首就停")
    };
    let title = match timer {
        Some(Timer::At(at)) => format!("定时关闭，还有 {}", rest(at)),
        _ => "定时关闭".to_owned(),
    };
    let say = |text: String, cx: &mut App| toast(cx, Toast::new(text).icon(IconName::Timer));
    let menu = Menu::new().label(title).item(
        MenuItem::new(track_end)
            .chosen(timer == Some(Timer::TrackEnd))
            .on_select(move |_, cx| {
                player(cx).stop_after_track();
                say(till_then.to_owned(), cx);
            }),
    );
    let menu = SLEEPS.into_iter().fold(menu, |menu, minutes| {
        menu.item(
            MenuItem::new(format!("{minutes} 分钟后"))
                .chosen(false)
                .on_select(move |_, cx| {
                    player(cx).stop_in(Duration::from_secs(minutes * 60));
                    say(format!("{minutes} 分钟后停止播放"), cx);
                }),
        )
    });
    if timer.is_none() {
        return menu;
    }
    let cancel = MenuItem::new("取消定时").on_select(move |_, cx| {
        player(cx).cancel_timer();
        say("已取消定时关闭".to_owned(), cx);
    });
    menu.separator().item(cancel)
}

/// Shows the lyrics on the desktop.
pub fn lyrics_button(fit: &Fit, cx: &App) -> BarButton {
    let shown = services(cx).settings.read(cx).desktop_lyrics.shown;
    fit.button("desktop-lyrics", IconName::Captions)
        .on(shown)
        .tooltip(if shown {
            "关闭桌面歌词"
        } else {
            "打开桌面歌词"
        })
        .act(|_, cx| Some(transport::toggle_desktop_lyrics(cx).into()))
}

/// Where the sound comes out, and what is done to it.
pub fn sound_button(fit: &Fit) -> DropdownMenu {
    let sound = fit
        .button("sound-button", IconName::Sliders)
        .tooltip("输出设备与音效");
    DropdownMenu::new(fit.id("sound"), sound, |_, cx| sound_menu(cx)).over(&fit.region)
}

/// Shows the queue, wherever that is.
pub fn queue_button(
    fit: &Fit,
    shown: bool,
    toggle: impl Fn(&mut Window, &mut App) + 'static,
) -> BarButton {
    fit.button("queue-button", IconName::ListMusic)
        .on(shown)
        .tooltip(if shown {
            "收起播放队列"
        } else {
            "播放队列"
        })
        .act(move |window, cx| {
            toggle(window, cx);
            None
        })
}

/// Where the sound comes out, and what is done to it on the way.
fn sound_menu(cx: &App) -> Menu {
    // It is built anew right after a choice, before anybody was told of that.
    let settings = services(cx).engine.preferences().get();
    let chosen = settings.sound.output.as_ref().map(|output| &output.id);
    let menu = Menu::new().label("输出设备").item(
        MenuItem::new("跟随系统默认")
            .chosen(chosen.is_none())
            .stays()
            .on_select(|_, cx| {
                let preferences = services(cx).engine.preferences();
                preferences.update(|settings| settings.sound.output = None);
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
                    let preferences = services(cx).engine.preferences();
                    preferences.update(|settings| settings.sound.output = Some(output));
                }),
        )
    });
    let (normalize, fades) = (settings.sound.normalize, settings.crossfade.seconds > 0);
    menu.separator()
        .label("音效")
        .item(
            MenuItem::new("响度均衡")
                .switch(normalize)
                .on_select(move |_, cx| {
                    let preferences = services(cx).engine.preferences();
                    preferences.update(|settings| settings.sound.normalize = !normalize);
                }),
        )
        .item(
            MenuItem::new("淡入淡出")
                .switch(fades)
                .on_select(move |_, cx| {
                    let preferences = services(cx).engine.preferences();
                    let seconds = if fades { 0 } else { FADE };
                    preferences.update(|settings| settings.crossfade.seconds = seconds);
                }),
        )
        .item(
            MenuItem::new("均衡器")
                .hint(settings::equalizer_name(&settings.equalizer))
                .on_select(|_, cx| settings::open_at(Section::Equalizer, "", cx)),
        )
        .separator()
        .item(
            MenuItem::new("声音设置").on_select(|_, cx| settings::open_at(Section::Sound, "", cx)),
        )
}

/// How long songs fade into each other when that is turned on, in seconds.
const FADE: u8 = 6;
