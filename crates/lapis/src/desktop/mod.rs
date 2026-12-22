//! What there is of lapis outside of its window: the icon in the notification
//! area and its menu, the buttons and the progress on the taskbar, the media
//! controls of the system, and its notifications. And what the system does for
//! lapis: starting it, and passing on keys that are pressed elsewhere.

pub mod autostart;
pub mod hotkeys;
mod icon;
pub mod lyrics;
mod media;
pub mod mini;
mod notices;
mod system;
mod taskbar;
mod toast;
mod tray_menu;
mod window;

use std::time::Duration;

use async_channel::{Receiver, Sender};
use gpui::{AnyWindowHandle, App, Global, SharedString, SvgSize, Task, Window, px, size};
use lapis_model::{Artwork, PlayState, SongId};
use lapis_store::{
    Settings,
    settings::{CloseButton, Remembered},
};
use lapis_ui::IconName;
use windows::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON},
};

use self::{
    hotkeys::Hotkeys,
    icon::Icon,
    media::{MediaControls, MediaEvent, Playing},
    notices::Notices,
    system::{SystemEvent, SystemWindow},
    taskbar::{Button, Taskbar},
    toast::Press,
    window::Handle,
};
use crate::{
    artwork,
    now::{self, Now},
    now_bar,
    services::services,
};

/// What the system reports, from wherever.
#[derive(Debug, Clone, Copy)]
enum Event {
    System(SystemEvent),
    Media(MediaEvent),
    /// One of the buttons on the taskbar, by its place.
    Button(usize),
    Toast(Press),
}

struct Desktop {
    main: AnyWindowHandle,
    handle: Handle,
    /// The taskbar and the media controls are extras: lapis runs without.
    taskbar: Option<Taskbar>,
    events: (Sender<Event>, Receiver<Event>),
    _icons: Option<[Icon; 2]>,
    light_taskbar: bool,
    /// From when the engine runs.
    running: Option<Running>,
}

impl Global for Desktop {}

struct Running {
    hotkeys: Hotkeys,
    system: SystemWindow,
    media: Option<MediaControls>,
    shown: Shown,
    menu: Option<AnyWindowHandle>,
    notices: Notices,
    /// The cover for the media controls is on its way.
    cover: Task<()>,
}

/// Everything that is told to the system, to tell it only what is new.
#[derive(Default, Clone, PartialEq)]
struct Shown {
    now: Option<Track>,
    playing: bool,
    /// Whether the song is liked, if it can be.
    liked: Option<bool>,
    is_episode: bool,
    is_roaming: bool,
    /// The next song of the radio is not there yet.
    is_waiting: bool,
    lyrics: bool,
    media_keys: bool,
    light_taskbar: bool,
}

#[derive(Clone, PartialEq)]
struct Track {
    track: lapis_model::Track,
    title: SharedString,
    by: SharedString,
    album: SharedString,
    artwork: Artwork,
}

impl Track {
    fn line(&self) -> String {
        if self.by.is_empty() {
            self.title.to_string()
        } else {
            format!("{} - {}", self.title, self.by)
        }
    }
}

/// The side of the pictures on the taskbar, which the system makes smaller
/// where it needs to.
const PICTURE: i32 = 32;
/// The media controls move the position on by themselves and want to hear of
/// it every few seconds.
const TOLD_EVERY: u64 = 5;
/// When the user signs in, lapis may be there long before the taskbar.
const ICON_TAKES: Duration = Duration::from_secs(20);

/// Call before there is any window.
pub fn identify(cx: &App) {
    cx.set_app_identity(notices::APP_ID, "lapis");
}

/// Call where gpui builds the main window: it is not on the taskbar yet.
pub fn attach(window: &mut Window, cx: &mut App) {
    let Some(handle) = Handle::of(window) else {
        return;
    };
    let events = async_channel::unbounded();
    let buttons = buttons(&Shown::default(), cx);
    let icons = [16., 32.].map(|side| (side * window.scale_factor()) as i32);
    let icons = icons.map(Icon::of_lapis);
    let icons = match icons {
        [Ok(small), Ok(large)] => Some([small, large]),
        _ => None,
    };
    if let Some([small, large]) = &icons {
        handle.set_icon(small, large);
    }
    let taskbar = Taskbar::new(handle.hwnd(), buttons, events.0.clone());
    cx.set_global(Desktop {
        main: window.window_handle(),
        handle,
        taskbar: taskbar.map_err(unavailable("the taskbar")).ok(),
        events,
        _icons: icons,
        light_taskbar: is_taskbar_light(),
        running: None,
    });
    window.on_window_should_close(cx, |window, cx| {
        #[cfg(feature = "devtools")]
        lapis_devtools::keep_frame(window, cx);
        #[cfg(not(feature = "devtools"))]
        let _ = window;
        let hides = hides_on_close(cx);
        if hides {
            hide(cx);
        } else {
            cx.quit();
        }
        !hides
    });
}

/// Whether the window waits behind the icon until the user wants it.
pub fn starts_hidden(settings: &Settings) -> bool {
    settings.system.start_hidden && autostart::is_by_system()
}

fn unavailable(what: &'static str) -> impl FnOnce(windows::core::Error) {
    move |error| log::warn!("there is no way to {what}: {error}")
}

/// Whether there is an icon to come back with, and the user wants it so.
fn hides_on_close(cx: &App) -> bool {
    let running = cx
        .try_global::<Desktop>()
        .and_then(|it| it.running.as_ref());
    running.is_some_and(|running| running.system.has_icon())
        && services(cx).settings.read(cx).system.close_button == CloseButton::Hide
}

/// Call once, when there are services.
pub fn start(cx: &mut App) {
    lyrics::start(cx);
    let Some(desktop) = cx.try_global::<Desktop>() else {
        return;
    };
    let (sender, receiver) = desktop.events.clone();
    let system = match SystemWindow::new(sender.clone()) {
        Ok(system) => system,
        Err(error) => {
            // It may have waited behind the icon.
            show_main(cx);
            return unavailable("the notification area")(error);
        }
    };
    if let Err(error) = tray_icon().and_then(|icon| system.set_tray(icon, "lapis")) {
        log::warn!("there is no icon in the notification area yet: {error}");
        come_without_icon(cx);
    }
    let media = MediaControls::new(system.hwnd(), sender);
    cx.global_mut::<Desktop>().running = Some(Running {
        hotkeys: Hotkeys::new(system.hwnd()),
        system,
        media: media.map_err(unavailable("the media controls")).ok(),
        shown: Shown {
            // The controls have them until they are told otherwise.
            media_keys: true,
            ..Shown::default()
        },
        menu: None,
        notices: Notices::default(),
        cover: Task::ready(()),
    });

    let (playback, library, thumbs, settings) = {
        let services = services(cx);
        (
            services.playback.clone(),
            services.library.clone(),
            services.thumbs.clone(),
            services.settings.clone(),
        )
    };
    cx.observe(&playback, |_, cx| refresh(cx)).detach();
    cx.observe(&library, |_, cx| refresh(cx)).detach();
    cx.observe(&thumbs, |_, cx| refresh(cx)).detach();
    cx.observe(&settings, |_, cx| {
        refresh(cx);
        hotkeys::follow(cx);
    })
    .detach();
    hotkeys::follow(cx);
    cx.spawn(async move |cx| {
        while let Ok(event) = receiver.recv().await {
            cx.update(|cx| handle(event, cx));
        }
    })
    .detach();
    notices::watch_downloads(cx);
    refresh(cx);
}

/// Shows the window if it waits behind an icon that does not come.
fn come_without_icon(cx: &App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(ICON_TAKES).await;
        cx.update(|cx| {
            let desktop = cx.global::<Desktop>();
            let running = desktop.running.as_ref();
            let has_icon = running.is_some_and(|running| running.system.has_icon());
            if !has_icon && !desktop.handle.is_shown() {
                show_main(cx);
            }
        });
    })
    .detach();
}

fn hide(cx: &mut App) {
    let handle = cx.global::<Desktop>().handle;
    cx.spawn(async move |cx| {
        handle.hide();
        cx.update(tell_player);
    })
    .detach();
    once(
        |it| &mut it.told_of_tray,
        cx,
        |cx| {
            say(
                "lapis 还在这里",
                "点托盘里的图标打开，右键可以退出。在设置里能改成直接退出。",
                cx,
            );
        },
    );
}

/// Does something the first time only: whoever has read it does not want to
/// read it every time.
fn once(
    told: fn(&mut Remembered) -> &mut bool,
    cx: &mut App,
    then: impl FnOnce(&mut App) + 'static,
) {
    let preferences = services(cx).engine.preferences();
    if !*told(&mut preferences.get().remembered.clone()) {
        preferences.update(|settings| *told(&mut settings.remembered) = true);
        cx.defer(then);
    }
}

/// Has the system say something, for when there is no window to do it.
fn say(title: &str, text: &str, cx: &App) {
    let running = cx.global::<Desktop>().running.as_ref();
    if let Some(Err(error)) = running.map(|running| running.system.say(title, text)) {
        log::warn!("the system does not say {title}: {error}");
    }
}

/// Whether it is the one with the pages.
pub fn is_main(window: &Window, cx: &App) -> bool {
    let desktop = cx.try_global::<Desktop>();
    desktop.is_none_or(|desktop| desktop.main == window.window_handle())
}

/// Brings the main window up, wherever it is.
pub fn show_main(cx: &App) {
    #[cfg(feature = "devtools")]
    let to_front = !lapis_devtools::is_in_background();
    #[cfg(not(feature = "devtools"))]
    let to_front = true;
    if let Some(desktop) = cx.try_global::<Desktop>() {
        let handle = desktop.handle;
        cx.spawn(async move |cx| {
            handle.show(to_front);
            #[cfg(feature = "devtools")]
            if !to_front {
                handle.raise();
            }
            cx.update(tell_player);
        })
        .detach();
    }
}

/// Where the mini player is on the desktop, while it is there.
#[derive(Default)]
struct MiniPlace(Option<RECT>);

impl Global for MiniPlace {}

fn mini_place(cx: &App) -> Option<RECT> {
    cx.try_global::<MiniPlace>()?.0
}

fn set_mini_place(place: Option<RECT>, cx: &mut App) {
    if mini_place(cx) != place {
        cx.set_global(MiniPlace(place));
        cx.defer(lyrics::surroundings_changed);
    }
}

/// Tells the player which windows there are, which goes into its reports. Call
/// when one of them comes, goes, or gets the focus.
pub fn tell_player(cx: &mut App) {
    // Not while one of them may be in the middle of something.
    cx.defer(|cx| {
        let Some(desktop) = cx.try_global::<Desktop>() else {
            return;
        };
        let (main, handle) = (desktop.main, desktop.handle);
        let mini = mini::window(cx);
        let mut is_active = |window: AnyWindowHandle| {
            let active = window.update(cx, |_, window, _| window.is_window_active());
            active.unwrap_or(false)
        };
        let is_focused = is_active(main) || mini.is_some_and(&mut is_active);
        let is_alone = mini.is_some() && !handle.is_shown();
        let player = services(cx).engine.player();
        player.set_window(is_focused, is_alone);
    });
}

fn handle(event: Event, cx: &mut App) {
    let player = services(cx).engine.clone();
    let player = player.player();
    match event {
        Event::System(SystemEvent::TrayPressed) => show_main(cx),
        Event::System(SystemEvent::TrayMenu) => tray_menu::open(cx),
        Event::System(SystemEvent::Look) => {
            cx.global_mut::<Desktop>().light_taskbar = is_taskbar_light();
            refresh(cx);
        }
        Event::System(SystemEvent::Hotkey(action)) => hotkeys::press(action, cx),
        Event::System(SystemEvent::Screens) => lyrics::surroundings_changed(cx),
        Event::Media(MediaEvent::Play) => player.resume(),
        Event::Media(MediaEvent::Pause | MediaEvent::Stop) => player.pause(),
        Event::Media(MediaEvent::Next) => player.next(),
        Event::Media(MediaEvent::Previous) => player.previous(),
        Event::Media(MediaEvent::Seek(to)) => {
            player.seek(to);
            tell_position(true, cx);
        }
        Event::Button(at) => press(at, cx),
        Event::Toast(Press::Song) => show_main(cx),
        Event::Toast(Press::Downloads) => notices::open_downloads(cx),
        Event::Toast(Press::Like) => notices::like(cx),
        Event::Toast(Press::Back) => press(1, cx),
        Event::Toast(Press::On) => press(3, cx),
    }
}

/// One of [`buttons`] was pressed.
fn press(at: usize, cx: &mut App) {
    let is_episode = Now::get(cx).is_some_and(|now| now.is_episode());
    match at {
        0 => {
            if let Some(now) = Now::get(cx) {
                now::like(&now, cx);
            }
        }
        1 if is_episode => now_bar::leap(now_bar::LEAP, true, cx),
        1 => previous(cx),
        2 => services(cx).playback.read(cx).toggle(cx),
        3 if is_episode => now_bar::leap(now_bar::LEAP, false, cx),
        3 => services(cx).engine.player().next(),
        _ => {
            now_bar::toggle_desktop_lyrics(cx);
        }
    }
}

/// Goes back, or says while roaming that the song is not wanted: there is no
/// way back then.
fn previous(cx: &mut App) {
    let playback = services(cx).playback.read(cx);
    if !playback.snapshot().queue.is_roaming() {
        return services(cx).engine.player().previous();
    }
    let Some(song) = playback.current() else {
        return;
    };
    let reasons = services(cx).backend().dislike_reasons(song);
    cx.spawn(async move |cx| {
        // The first one is about the song alone.
        let reason = reasons
            .await
            .ok()
            .and_then(|reasons| reasons.into_iter().next());
        cx.update(|cx| {
            let is_current = |song: SongId| services(cx).playback.read(cx).current() == Some(song);
            if let Some(reason) = reason.filter(|_| is_current(song)) {
                services(cx).engine.player().dislike(reason);
            }
        });
    })
    .detach();
}

fn look(cx: &App) -> Shown {
    let services = services(cx);
    let playback = services.playback.read(cx);
    let settings = services.settings.read(cx);
    let queue = &playback.snapshot().queue;
    let now = Now::get(cx);
    let liked = now.as_ref().and_then(|now| now.is_liked(cx));
    Shown {
        is_episode: now.as_ref().is_some_and(Now::is_episode),
        now: now.map(|now| Track {
            track: now.track,
            title: now.title.clone(),
            by: now.by_text(),
            album: now.origin(),
            artwork: now.artwork.clone(),
        }),
        playing: playback.is_playing(),
        liked,
        is_roaming: queue.is_roaming(),
        is_waiting: queue.is_roaming() && queue.roam().is_waiting(),
        lyrics: settings.desktop_lyrics.shown,
        media_keys: settings.shortcuts.media_keys,
        light_taskbar: cx.global::<Desktop>().light_taskbar,
    }
}

fn is_taskbar_light() -> bool {
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|light| light != 0)
}

fn refresh(cx: &mut App) {
    // Not while the window it is about may be in the middle of something.
    cx.defer(|cx| {
        let now = look(cx);
        let Some(running) = &mut cx.global_mut::<Desktop>().running else {
            return;
        };
        let before = std::mem::replace(&mut running.shown, now.clone());
        if before != now {
            tell(&before, &now, cx);
        } else if now.playing {
            // Another second of it is over.
            tell_position(false, cx);
        }
    });
}

fn tell(before: &Shown, now: &Shown, cx: &mut App) {
    let title = now.now.as_ref().map(Track::line);
    let turned = before.now != now.now;
    if turned {
        if let Some(lapis_model::Track::Episode(episode)) = now.now.as_ref().map(|now| now.track) {
            let thumbs = services(cx).thumbs.clone();
            thumbs.update(cx, |thumbs, cx| thumbs.want(episode, cx));
        }
        let title = title.clone().unwrap_or_else(|| "lapis".to_owned());
        let icon = tray_icon();
        let main = cx.global::<Desktop>().main;
        let _ = main.update(cx, |_, window, _| window.set_window_title(&title));
        let system = cx.global::<Desktop>().running.as_ref().map(|it| &it.system);
        if let (Some(system), Ok(icon)) = (system, icon)
            && let Err(error) = system.set_tray(icon, &title)
        {
            log::warn!("the icon in the notification area is out of date: {error}");
        }
    }
    let buttons = buttons(now, cx);
    if let Some(taskbar) = &cx.global::<Desktop>().taskbar
        && let Err(error) = taskbar.set_buttons(buttons)
    {
        log::warn!("the buttons on the taskbar are out of date: {error}");
    }
    if let Err(error) = tell_media(before, now, turned, cx) {
        log::warn!("the media controls are out of date: {error}");
    }
    tell_position(true, cx);
    notices::follow(now, cx);
}

fn tell_media(
    before: &Shown,
    now: &Shown,
    turned: bool,
    cx: &mut App,
) -> windows::core::Result<()> {
    let running = cx.global::<Desktop>().running.as_ref();
    let Some(media) = running.and_then(|running| running.media.as_ref()) else {
        return Ok(());
    };
    if before.media_keys != now.media_keys {
        media.set_enabled(now.media_keys)?;
    }
    let Some(track) = &now.now else {
        return media.clear();
    };
    if turned {
        media.set_track(&track.playing(None))?;
        ask_for_cover(track.clone(), cx);
    }
    let running = cx.global::<Desktop>().running.as_ref();
    match running.and_then(|running| running.media.as_ref()) {
        Some(media) => media.set_playing(now.playing),
        None => Ok(()),
    }
}

impl Track {
    fn playing<'a>(&'a self, cover: Option<&'a [u8]>) -> Playing<'a> {
        Playing {
            title: &self.title,
            artist: &self.by,
            album: &self.album,
            cover,
        }
    }
}

/// The track shows at once, and its cover when that is there.
fn ask_for_cover(track: Track, cx: &mut App) {
    let file = artwork::file(&track.artwork, 300, cx);
    let background = cx.background_executor().clone();
    let asking = cx.spawn(async move |cx| {
        let Ok(file) = file.await else {
            return;
        };
        // The system does not read every format covers come in.
        let picture = background.spawn(async move { artwork::square_jpeg(&file) });
        let Some(picture) = picture.await else {
            return;
        };
        cx.update(|cx| {
            let running = cx.global::<Desktop>().running.as_ref();
            let running = running.filter(|running| running.shown.now.as_ref() == Some(&track));
            if let Some(media) = running.and_then(|running| running.media.as_ref())
                && let Err(error) = media.set_track(&track.playing(Some(&picture)))
            {
                log::warn!("the media controls have no cover: {error}");
            }
        });
    });
    if let Some(running) = &mut cx.global_mut::<Desktop>().running {
        running.cover = asking;
    }
}

/// The media controls hear of it now and then, unless they have to at once.
fn tell_position(at_once: bool, cx: &App) {
    let desktop = cx.global::<Desktop>();
    let Some(running) = &desktop.running else {
        return;
    };
    let position = services(cx).engine.player().position();
    let snapshot = services(cx).playback.read(cx).snapshot();
    let is_there = matches!(snapshot.state, PlayState::Playing | PlayState::Paused);
    let length = position
        .length
        .filter(|length| is_there && !length.is_zero());
    if let Some(taskbar) = &desktop.taskbar {
        let done = length.map(|length| position.at.as_secs_f32() / length.as_secs_f32());
        let told = taskbar.set_progress(done.map(|done| (done.min(1.), !running.shown.playing)));
        if let Err(error) = told {
            log::warn!("the progress on the taskbar is out of date: {error}");
        }
    }
    if (at_once || position.at.as_secs().is_multiple_of(TOLD_EVERY))
        && let (Some(media), Some(length)) = (&running.media, length)
        && let Err(error) = media.set_position(position.at, length)
    {
        log::warn!("the media controls have the wrong position: {error}");
    }
}

/// Like, back, play, on, and the lyrics on the desktop.
fn buttons(now: &Shown, cx: &App) -> Vec<Button> {
    let is_there = now.now.is_some();
    let like = match now.liked {
        Some(true) if now.is_episode => (IconName::ThumbsUp, "取消点赞"),
        _ if now.is_episode => (IconName::ThumbsUp, "点赞"),
        Some(true) => (IconName::HeartFilled, "取消喜欢"),
        _ => (IconName::Heart, "喜欢"),
    };
    let back = if now.is_episode {
        (IconName::Rewind, "退 15 秒")
    } else if now.is_roaming {
        (IconName::ThumbsDown, "不喜欢")
    } else {
        (IconName::SkipBackFilled, "上一首")
    };
    let play = if now.playing {
        (IconName::PauseFilled, "暂停")
    } else {
        (IconName::PlayFilled, "播放")
    };
    let on = if now.is_episode {
        (IconName::FastForward, "进 15 秒")
    } else {
        (IconName::SkipForwardFilled, "下一首")
    };
    let lyrics = if now.lyrics {
        "关闭桌面歌词"
    } else {
        "打开桌面歌词"
    };
    let ink = if now.light_taskbar {
        [0x1b; 3]
    } else {
        [0xff; 3]
    };
    [
        (like, now.liked.is_some()),
        (back, is_there),
        (play, is_there),
        (on, is_there && !now.is_waiting),
        ((IconName::Captions, lyrics), true),
    ]
    .into_iter()
    .filter_map(|((icon, tip), enabled)| {
        let strength = coverage(icon, PICTURE, cx)?;
        let [red, green, blue] = ink;
        let picture: Vec<_> = strength
            .into_iter()
            .map(|strength| [blue, green, red, strength])
            .collect();
        Some(Button {
            icon: Icon::new(PICTURE, &picture).ok()?,
            tip: tip.to_owned(),
            enabled,
        })
    })
    .collect()
}

/// How much of every pixel an icon covers.
fn coverage(icon: IconName, side: i32, cx: &App) -> Option<Vec<u8>> {
    let renderer = cx.svg_renderer();
    let drawing = renderer.parse_svg(icon.source().as_bytes()).ok()?;
    let side = px(side as f32);
    let size = size(side, side).map(|side| gpui::DevicePixels(side.as_f32() as i32));
    let picture = renderer.render_parsed(&drawing, SvgSize::Size(size)).ok()?;
    let pixels = picture.as_bytes(0)?.as_chunks::<4>().0;
    Some(pixels.iter().map(|pixel| pixel[3]).collect())
}

fn tray_icon() -> windows::core::Result<Icon> {
    Icon::of_lapis(unsafe { GetSystemMetrics(SM_CXSMICON) })
}
