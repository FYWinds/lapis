use gpui::{
    App, Context, Entity, IntoElement, Render, Subscription, Task, Window, div, prelude::*, px,
};
use gpui_base::slider::SliderState;
use lapis_model::{DislikeAbout, DislikeReason, PlayState, SongId};
use lapis_player::Player;
use lapis_player::queue::Queue;
use lapis_store::settings::{ModeAnimation, Output};
use lapis_ui::{
    ActiveTheme, BarButton, BarState, DropdownMenu, FloatRegion, IconName, Link, Menu, MenuItem,
    ModeButton, MorphStyle, NowPlaying, PlayerBar, Popover, Segmented, Slider, TipAnchor, Toast,
    VolumeButton, toast,
};
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::now::{self, Now};
use crate::route::Route;
use crate::services::services;
use crate::settings::{self, Section};
use crate::side_panel::SidePanel;
use crate::{artwork, navigator};

/// How far the buttons beside the large one jump in a podcast.
pub const LEAP: Duration = Duration::from_secs(15);
const SPEEDS: [f32; 5] = [0.75, 1., 1.25, 1.5, 2.];
/// In minutes.
const SLEEPS: [u64; 4] = [15, 30, 45, 60];

/// The player bar: what plays, and the controls for it.
pub struct NowBar {
    panel: Entity<SidePanel>,
    /// From 0 to 100, as in the settings.
    volume: Entity<SliderState>,
    /// Of podcasts.
    speed: Entity<SliderState>,
    /// The whole bar: what opens from it opens above it.
    region: FloatRegion,
    /// Where the heart is, which a key gives as well.
    heart: TipAnchor,
    /// What can be said against a song while roaming, and which one.
    reasons: (Option<SongId>, Rc<[DislikeReason]>),
    asking: Task<()>,
    _watching: [Subscription; 6],
}

pub fn player(cx: &App) -> &Player {
    services(cx).engine.player()
}

fn queue(cx: &App) -> &Queue {
    &services(cx).playback.read(cx).snapshot().queue
}

/// Jumps to a place in the track, from 0 to 1.
pub fn seek(to: f32, cx: &App) {
    let player = player(cx);
    if let Some(length) = player.position().length {
        player.seek(length.mul_f32(to.clamp(0., 1.)));
    }
}

/// Jumps on by some time, or back.
pub fn leap(by: Duration, back: bool, cx: &App) {
    let player = player(cx);
    let at = player.position();
    let to = if back {
        at.at.saturating_sub(by)
    } else {
        at.length
            .map_or(at.at + by, |length| (at.at + by).min(length))
    };
    player.seek(to);
}

pub fn morph(animation: ModeAnimation) -> MorphStyle {
    match animation {
        ModeAnimation::Replace => MorphStyle::Replace,
        ModeAnimation::Blur => MorphStyle::Blur,
        ModeAnimation::Draw => MorphStyle::Draw,
    }
}

fn set_speed(speed: f32, cx: &App) {
    let preferences = services(cx).engine.preferences();
    if (preferences.get().remembered.podcast_speed - speed).abs() > 0.001 {
        preferences.update(|settings| settings.remembered.podcast_speed = speed);
    }
}

fn sleep_menu(cx: &App) -> Menu {
    use lapis_player::Timer;
    let timer = services(cx).playback.read(cx).snapshot().timer;
    let title = match timer {
        Some(Timer::At(at)) => {
            let rest = at.saturating_duration_since(Instant::now());
            format!("定时关闭，还有 {}", lapis_ui::format::clock(rest))
        }
        _ => "定时关闭".to_owned(),
    };
    let menu = Menu::new().label(title).item(
        MenuItem::new("播完这一期")
            .chosen(timer == Some(Timer::TrackEnd))
            .on_select(|_, cx| player(cx).stop_after_track()),
    );
    let menu = SLEEPS.into_iter().fold(menu, |menu, minutes| {
        menu.item(
            MenuItem::new(format!("{minutes} 分钟后"))
                .chosen(false)
                .on_select(move |_, cx| player(cx).stop_in(Duration::from_secs(minutes * 60))),
        )
    });
    if timer.is_none() {
        return menu;
    }
    menu.separator()
        .item(MenuItem::new("取消定时").on_select(|_, cx| player(cx).cancel_timer()))
}

/// Where the sound comes out, and what is done to it on the way.
fn sound_menu(cx: &App) -> Menu {
    let services = services(cx);
    // It is built anew right after a choice, before anybody was told of that.
    let settings = services.engine.preferences().get();
    let chosen = settings.sound.output.as_ref().map(|output| &output.id);
    let menu = Menu::new().label("输出设备").item(
        MenuItem::new("跟随系统默认")
            .chosen(chosen.is_none())
            .stays()
            .on_select(|_, cx| {
                let preferences = crate::services::services(cx).engine.preferences();
                preferences.update(|settings| settings.sound.output = None);
            }),
    );
    let devices = &services.playback.read(cx).snapshot().devices;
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
                    let preferences = crate::services::services(cx).engine.preferences();
                    preferences.update(|settings| settings.sound.output = Some(output));
                }),
        )
    });
    let (normalize, fades) = (settings.sound.normalize, settings.crossfade.seconds > 0);
    let equalizer = if !settings.equalizer.enabled {
        "关"
    } else {
        "开"
    };
    menu.separator()
        .label("音效")
        .item(
            MenuItem::new("响度均衡")
                .switch(normalize)
                .on_select(move |_, cx| {
                    let preferences = crate::services::services(cx).engine.preferences();
                    preferences.update(|settings| settings.sound.normalize = !normalize);
                }),
        )
        .item(
            MenuItem::new("淡入淡出")
                .switch(fades)
                .on_select(move |_, cx| {
                    let preferences = crate::services::services(cx).engine.preferences();
                    let seconds = if fades { 0 } else { FADE };
                    preferences.update(|settings| settings.crossfade.seconds = seconds);
                }),
        )
        .item(
            MenuItem::new("均衡器")
                .hint(equalizer)
                .on_select(|_, cx| settings::open_at(Section::Equalizer, "", cx)),
        )
        .separator()
        .item(
            MenuItem::new("声音设置").on_select(|_, cx| settings::open_at(Section::Sound, "", cx)),
        )
}

/// How long songs fade into each other when that is turned on, in seconds.
const FADE: u8 = 6;

impl NowBar {
    pub fn new(panel: Entity<SidePanel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (playback, library, settings) = {
            let services = services(cx);
            (
                services.playback.clone(),
                services.library.clone(),
                services.settings.clone(),
            )
        };
        let remembered = settings.read(cx).remembered.clone();
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .default_value(f32::from(remembered.volume))
        });
        let speed = cx.new(|_| {
            SliderState::new()
                .min(0.5)
                .max(3.)
                .step(0.05)
                .default_value(remembered.podcast_speed)
        });
        Self {
            _watching: [
                cx.observe(&playback, |this, _, cx| {
                    this.ask(cx);
                    cx.notify();
                }),
                cx.observe(&library, |_, _, cx| cx.notify()),
                cx.observe(&panel, |_, _, cx| cx.notify()),
                // A key or a menu changes them as well.
                cx.observe_in(&settings, window, |this, settings, window, cx| {
                    let remembered = &settings.read(cx).remembered;
                    let (volume, speed) = (f32::from(remembered.volume), remembered.podcast_speed);
                    this.volume.update(cx, |state, cx| {
                        if state.value().end().round() != volume {
                            state.set_value(volume, window, cx);
                        }
                    });
                    this.speed.update(cx, |state, cx| {
                        if (state.value().end() - speed).abs() > 0.001 {
                            state.set_value(speed, window, cx);
                        }
                    });
                    cx.notify();
                }),
                cx.observe(&volume, |_, volume, cx| {
                    let percent = volume.read(cx).value().end().round() as u8;
                    let preferences = services(cx).engine.preferences();
                    if preferences.get().remembered.volume != percent {
                        preferences.update(|settings| settings.remembered.volume = percent);
                    }
                    cx.notify();
                }),
                cx.observe(&speed, |_, speed, cx| {
                    set_speed(speed.read(cx).value().end(), cx);
                    cx.notify();
                }),
            ],
            panel,
            volume,
            speed,
            region: FloatRegion::new(),
            heart: TipAnchor::new(),
            reasons: (None, Rc::new([])),
            asking: Task::ready(()),
        }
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
        let reasons = services(cx).backend().dislike_reasons(song);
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

    fn now(&self, now: Now, window: &mut Window, cx: &mut App) -> NowPlaying {
        let state = match &services(cx).playback.read(cx).snapshot().state {
            PlayState::Loading => BarState::Loading,
            PlayState::Failed(_) => now::trouble(cx).map_or(BarState::Sounding, BarState::Failed),
            _ => BarState::Sounding,
        };
        let cover = artwork::cover(&now.artwork, now.seed, px(48.), window, cx);
        let mut marks = Vec::new();
        if !now.is_episode() {
            marks.push(now.quality_mark(Some(&self.region), cx).into_any_element());
        }
        let heart = now.like_button("like", cx);
        marks.extend(heart.map(|heart| heart.anchor(&self.heart).into_any_element()));
        let route = match now.track {
            lapis_model::Track::Episode(id) => Route::Episode(id),
            _ => Route::NowPlaying,
        };
        NowPlaying {
            cover,
            title: Link::new(now.title.clone(), move |_, cx| navigator::go(route, cx)),
            artists: now.by.clone(),
            progress: now.progress(cx),
            state,
            marks,
            open: Rc::new(|_, cx| navigator::go(Route::NowPlaying, cx)),
        }
    }

    /// What the key for it does: gives the heart or takes it back, and says so
    /// there.
    pub fn like(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(now) = Now::get(cx) else {
            return;
        };
        let Some(said) = now::like(&now, cx) else {
            return;
        };
        if now.song.is_some() {
            self.heart.flash(said, window, cx);
        } else {
            // There is no heart for a podcast to say it over.
            toast(cx, Toast::new(said).icon(IconName::ThumbsUp));
        }
    }

    fn volume_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_muted = |cx: &App| services(cx).settings.read(cx).remembered.muted;
        VolumeButton::new(
            "volume",
            &self.volume,
            &self.region,
            is_muted(cx),
            is_muted,
            |muted, _, cx| {
                let preferences = services(cx).engine.preferences();
                if preferences.get().remembered.muted != muted {
                    preferences.update(|settings| settings.remembered.muted = muted);
                }
            },
        )
    }

    fn mode_button(&self, cx: &App) -> impl IntoElement + use<> {
        let roam = queue(cx).is_roaming().then(|| queue(cx).roam().repeats());
        let mode = services(cx).playback.read(cx).mode();
        let (icon, name) = match roam {
            Some(true) => (IconName::RepeatOne, "关闭单曲循环"),
            Some(false) => (IconName::RepeatOne, "单曲循环"),
            None => (now::mode_icon(mode), now::mode_name(mode)),
        };
        let style = morph(services(cx).settings.read(cx).now_playing.mode_animation);
        ModeButton::new(
            "mode",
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
        .over(&self.region)
    }

    /// How fast a podcast plays.
    fn speed_button(&self, cx: &App) -> impl IntoElement + use<> {
        let speed = services(cx).settings.read(cx).remembered.podcast_speed;
        let state = self.speed.clone();
        let button = BarButton::text("speed-button", now::speed_name(speed)).tooltip("播放速度");
        Popover::new("speed", button, move |_, _, cx| {
            let speed = state.read(cx).value().end();
            let chosen = SPEEDS.iter().position(|it| (it - speed).abs() < 0.001);
            let set = state.clone();
            let theme = cx.theme();
            div()
                .w(px(260.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .child("播放速度"),
                        )
                        .child(
                            div()
                                .text_color(theme.text_secondary)
                                .child(now::speed_name(speed)),
                        ),
                )
                .child(div().px(px(6.)).child(Slider::new(&state)))
                .child(
                    Segmented::new("speeds", chosen.unwrap_or(usize::MAX))
                        .items(SPEEDS.map(now::speed_name))
                        .on_change(move |index, window, cx| {
                            set.update(cx, |state, cx| {
                                state.set_value(SPEEDS[index], window, cx);
                            });
                        }),
                )
        })
        .over(&self.region)
    }

    /// Tells the service that the song is not wanted. It stands where the way
    /// back is otherwise: roaming has none.
    fn dislike_button(&self) -> impl IntoElement + use<> {
        let reasons = self.reasons.1.clone();
        let button = BarButton::new("dislike-button", IconName::ThumbsDown)
            .icon_size(px(17.))
            .tooltip("不喜欢");
        DropdownMenu::new("dislike", button, move |_, _| {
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
                            player(cx).dislike(reason.clone());
                        }),
                )
            })
        })
        .over(&self.region)
    }

    /// What is different while a podcast plays.
    fn for_episode(&self, bar: PlayerBar, cx: &App) -> PlayerBar {
        let leap = |id: &'static str, label: &'static str, tip: &'static str, back: bool| {
            BarButton::text(id, label)
                .color(cx.theme().text)
                .tooltip(tip)
                .act(move |_, cx| {
                    leap(LEAP, back, cx);
                    None
                })
        };
        let timer = services(cx).playback.read(cx).snapshot().timer;
        let sleep = BarButton::new("sleep-button", IconName::Timer)
            .on(timer.is_some())
            .tooltip("定时关闭");
        bar.mode(self.speed_button(cx))
            .back(leap("leap-back", "−15", "退 15 秒", true))
            .forward(leap("leap-on", "+15", "进 15 秒", false))
            .tool(DropdownMenu::new("sleep", sleep, |_, cx| sleep_menu(cx)).over(&self.region))
    }

    fn for_song(&self, bar: PlayerBar, cx: &App) -> PlayerBar {
        let queue = queue(cx);
        let shown = services(cx).settings.read(cx).desktop_lyrics.shown;
        let next = BarButton::skip("next", IconName::SkipForwardFilled, cx)
            .tooltip("下一首")
            .disabled(queue.is_roaming() && queue.roam().is_waiting())
            .act(|_, cx| {
                player(cx).next();
                None
            });
        let bar = bar.mode(self.mode_button(cx)).forward(next);
        let bar = if queue.is_roaming() {
            bar.back(self.dislike_button())
        } else {
            let previous = BarButton::skip("previous", IconName::SkipBackFilled, cx);
            bar.back(previous.tooltip("上一首").act(|_, cx| {
                player(cx).previous();
                None
            }))
        };
        bar.tool(
            BarButton::new("desktop-lyrics", IconName::Captions)
                .on(shown)
                .tooltip(if shown {
                    "关闭桌面歌词"
                } else {
                    "打开桌面歌词"
                })
                .act(|_, cx| Some(toggle_desktop_lyrics(cx).into())),
        )
    }
}

/// Podcasts go on at the next speed there is.
pub fn next_speed(cx: &App) {
    let speed = services(cx).settings.read(cx).remembered.podcast_speed;
    let faster = SPEEDS.iter().find(|it| **it > speed + 0.001);
    set_speed(*faster.unwrap_or(&SPEEDS[0]), cx);
}

/// Shows the lyrics on the desktop or hides them, and says which.
pub fn toggle_desktop_lyrics(cx: &App) -> &'static str {
    let preferences = services(cx).engine.preferences();
    let shown = !preferences.get().desktop_lyrics.shown;
    preferences.update(|settings| settings.desktop_lyrics.shown = shown);
    if shown {
        "桌面歌词已打开"
    } else {
        "桌面歌词已关闭"
    }
}

impl Render for NowBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let there = Now::get(cx);
        let is_episode = there.as_ref().is_some_and(Now::is_episode);
        let now = there.map(|there| self.now(there, window, cx));
        let playing = services(cx).playback.read(cx).is_playing();
        let (open, on_queue) = {
            let panel = self.panel.read(cx);
            (panel.is_open(), panel.shows_queue())
        };
        let bar = PlayerBar::new("player-bar", &self.region)
            .now(now)
            .playing(playing)
            .panel_open(open)
            .volume(self.volume_button(cx))
            .on_play_pause(|_, cx| services(cx).playback.read(cx).toggle(cx))
            .on_seek(|to, _, cx| seek(to, cx));
        let bar = if is_episode {
            self.for_episode(bar, cx)
        } else {
            self.for_song(bar, cx)
        };
        let panel = self.panel.clone();
        let sound = BarButton::new("sound-button", IconName::Sliders).tooltip("输出设备与音效");
        bar.tool(DropdownMenu::new("sound", sound, |_, cx| sound_menu(cx)).over(&self.region))
            .tool(
                BarButton::new("queue-button", IconName::ListMusic)
                    .on(on_queue)
                    .tooltip(if on_queue {
                        "收起播放队列"
                    } else {
                        "播放队列"
                    })
                    .act(move |_, cx| {
                        panel.update(cx, |panel, cx| panel.toggle_queue(cx));
                        None
                    }),
            )
    }
}

/// The volume a step up or down, by a key.
pub fn turn_volume(by: i16, cx: &App) {
    let preferences = services(cx).engine.preferences();
    preferences.update(|settings| {
        let volume = i16::from(settings.remembered.volume) + by;
        settings.remembered.volume = volume.clamp(0, 100) as u8;
        settings.remembered.muted = false;
    });
}
