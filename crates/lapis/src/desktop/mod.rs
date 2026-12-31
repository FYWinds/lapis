//! Desktop integration outside the main window: the notification area icon and
//! its menu, the taskbar buttons and progress, the system media controls,
//! notifications, autostart, links from the website, global shortcuts, desktop
//! lyrics, the mini player and the Discord activity.

pub mod autostart;
pub mod discord;
mod geometry;
pub mod hotkeys;
mod icon;
pub mod logo;
pub mod lyrics;
mod media;
pub mod mini;
mod notices;
mod system;
mod taskbar;
mod toast;
pub mod tray_menu;
pub mod web_links;
mod window;

use std::time::Duration;

use async_channel::{Receiver, Sender};
use gpui::{AnyWindowHandle, App, Global, SharedString, SvgSize, Task, Window, px, size};
use lapis_model::{Artwork, PlayState};
use lapis_store::{
    Settings,
    settings::{CloseButton, Remembered},
};
use lapis_ui::{IconName, LogoPaint};
use windows::Win32::Foundation::RECT;

use self::{
    hotkeys::Hotkeys,
    icon::Icon,
    logo::WindowIcons,
    media::{MediaControls, MediaEvent, Playing},
    notices::Notices,
    system::{SystemEvent, SystemWindow},
    taskbar::{Button, Does, Taskbar},
    toast::Press,
    window::Handle,
};
use crate::app::{looks, place, scale};
use crate::data::artwork;
use crate::playing::{
    now::{self, Now},
    transport::{self, Back, Buttons},
};
use crate::seams;
use crate::services::services;
use crate::shell::navigator;
use crate::text::{common, desktop as text};

/// Events from all parts of the system integration.
#[derive(Debug, Clone, Copy)]
enum Event {
    System(SystemEvent),
    Media(MediaEvent),
    /// A click on one of the taskbar buttons.
    Button(Does),
    Toast(Press),
}

struct Desktop {
    main: AnyWindowHandle,
    handle: Handle,
    /// The taskbar and the media controls are optional.
    taskbar: Option<Taskbar>,
    events: (Sender<Event>, Receiver<Event>),
    /// Scale factor of the main window's monitor.
    scale: f32,
    icons: WindowIcons,
    light_taskbar: bool,
    /// Set by [`start`], once the engine is running.
    running: Option<Running>,
}

impl Global for Desktop {}

struct Running {
    hotkeys: Hotkeys,
    system: SystemWindow,
    /// The logo and size of the current notification area icon.
    tray: Option<(LogoPaint, i32)>,
    media: Option<MediaControls>,
    shown: Shown,
    menu: Option<AnyWindowHandle>,
    notices: Notices,
    /// Loads the cover for the media controls.
    cover: Task<()>,
}

/// Everything the system was last told, so that only changes are sent.
#[derive(Default, Clone, PartialEq)]
struct Shown {
    now: Option<Track>,
    buttons: Buttons,
    /// Whether the song is liked. `None` if it cannot be liked.
    liked: Option<bool>,
    lyrics: bool,
    media_keys: bool,
    /// Whether the taskbar shows the progress.
    progress: bool,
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

/// Size of the taskbar button icons. The system scales them down as needed.
const PICTURE: i32 = 32;
/// Interval between position updates for the media controls, in seconds. They
/// advance the position themselves in between.
const TOLD_EVERY: u64 = 5;
/// Maximum wait for the taskbar. At sign-in lapis may start long before it.
const ICON_TAKES: Duration = Duration::from_secs(20);

/// Call before any window is opened.
pub fn identify(cx: &App) {
    cx.set_app_identity(notices::APP_ID, "lapis");
}

/// Removes everything registered with the system. Called by the uninstaller.
pub fn forget() {
    let told = [
        ("autostart entry", autostart::forget()),
        ("notification registration", toast::forget(notices::APP_ID)),
        ("registration for links", web_links::forget()),
    ];
    for (what, forgotten) in told {
        if let Err(error) = forgotten {
            log::warn!("cannot remove the {what}: {error}");
        }
    }
}

/// Call where gpui builds the main window, before it is on the taskbar.
pub fn attach(window: &mut Window, cx: &mut App) {
    let Some(handle) = Handle::of(window) else {
        return;
    };
    let events = async_channel::unbounded();
    let buttons = buttons(&Shown::default(), cx);
    let scale = window.display_scale_factor();
    let mut icons = WindowIcons::default();
    icons.begin(handle, looks::logo(cx), scale);
    let taskbar = Taskbar::new(handle.hwnd(), buttons, events.0.clone());
    cx.set_global(Desktop {
        main: window.window_handle(),
        handle,
        taskbar: taskbar.map_err(unavailable("the taskbar")).ok(),
        events,
        scale,
        icons,
        light_taskbar: system_uses_light_theme(cx),
        running: None,
    });
    window.on_window_should_close(cx, |window, cx| {
        place::keep(window, cx);
        let hides = hides_on_close(cx);
        if hides {
            hide(cx);
        } else {
            cx.quit();
        }
        !hides
    });
}

/// Whether to start with only the notification area icon.
pub fn starts_hidden(settings: &Settings) -> bool {
    settings.system.start_hidden && autostart::is_by_system()
}

fn unavailable(what: &'static str) -> impl FnOnce(windows::core::Error) {
    move |error| log::warn!("cannot set up {what}: {error}")
}

/// Only if the setting says so and there is an icon to reopen the window with.
fn hides_on_close(cx: &App) -> bool {
    let running = cx
        .try_global::<Desktop>()
        .and_then(|it| it.running.as_ref());
    running.is_some_and(|running| running.system.has_icon())
        && services(cx).settings.read(cx).system.close_button == CloseButton::Hide
}

/// Call once, after the services are set up.
pub fn start(cx: &mut App) {
    lyrics::start(cx);
    discord::start(cx);
    let Some(desktop) = cx.try_global::<Desktop>() else {
        return;
    };
    let (sender, receiver) = desktop.events.clone();
    let system = match SystemWindow::new(sender.clone()) {
        Ok(system) => system,
        Err(error) => {
            // The window may have started hidden, with no icon to open it.
            show_main(cx);
            return unavailable("the notification area")(error);
        }
    };
    let media = MediaControls::new(system.hwnd(), sender);
    cx.global_mut::<Desktop>().running = Some(Running {
        hotkeys: Hotkeys::new(system.hwnd()),
        system,
        tray: None,
        media: media.map_err(unavailable("the media controls")).ok(),
        shown: Shown {
            // The controls are enabled by default.
            media_keys: true,
            ..Shown::default()
        },
        menu: None,
        notices: Notices::default(),
        cover: Task::ready(()),
    });
    let paint = looks::logo(cx);
    if let Some(running) = &mut cx.global_mut::<Desktop>().running
        && let Err(error) = logo::show_in_tray(running, paint)
    {
        log::warn!("cannot add the icon to the notification area yet: {error}");
        come_without_icon(cx);
    }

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
        logo::follow(cx);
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

/// Whether the user is signing out or shutting down the computer.
pub fn is_session_ending(cx: &App) -> bool {
    let desktop = cx.try_global::<Desktop>();
    let running = desktop.and_then(|desktop| desktop.running.as_ref());
    running.is_some_and(|running| running.system.is_session_ending())
}

/// Shows a hidden window if the notification area icon does not appear in time.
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
            say(text::still_here(), text::still_here_text(), cx);
        },
    );
}

/// Runs `then` the first time only, for hints the user needs to see once.
fn once(
    told: fn(&mut Remembered) -> &mut bool,
    cx: &mut App,
    then: impl FnOnce(&mut App) + 'static,
) {
    let mut remembered = services(cx).settings.read(cx).remembered.clone();
    if !*told(&mut remembered) {
        crate::settings::change(cx, |settings| *told(&mut settings.remembered) = true);
        cx.defer(then);
    }
}

/// Shows a system notification, for when no window is open.
fn say(title: &str, text: &str, cx: &App) {
    let running = cx.global::<Desktop>().running.as_ref();
    if let Some(Err(error)) = running.map(|running| running.system.say(title, text)) {
        log::warn!("cannot show the notification {title}: {error}");
    }
}

/// Whether this is the main window.
pub fn is_main(window: &Window, cx: &App) -> bool {
    let desktop = cx.try_global::<Desktop>();
    desktop.is_none_or(|desktop| desktop.main == window.window_handle())
}

/// Shows the main window, even if it is hidden or minimized.
pub fn show_main(cx: &App) {
    let to_front = !seams::is_in_background();
    if let Some(desktop) = cx.try_global::<Desktop>() {
        let handle = desktop.handle;
        cx.spawn(async move |cx| {
            handle.show(to_front);
            if !to_front {
                handle.raise();
            }
            cx.update(tell_player);
        })
        .detach();
    }
}

/// Bounds of the mini player on the desktop while it is open.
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

/// Tells the player which windows are open, for its reports. Call when one is
/// opened, closed or focused.
pub fn tell_player(cx: &mut App) {
    // Deferred, because one of the windows may be in the middle of an update.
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
        let state = lapis_player::Window {
            focused: is_active(main) || mini.is_some_and(&mut is_active),
            mini: mini.is_some() && !handle.is_shown(),
        };
        services(cx).engine.player().set_window(state);
    });
}

fn handle(event: Event, cx: &mut App) {
    let player = services(cx).engine.player();
    match event {
        Event::System(SystemEvent::TrayPressed) => show_main(cx),
        Event::System(SystemEvent::TrayMenu) => tray_menu::open(None, cx),
        Event::System(SystemEvent::Look) => look_again(cx),
        Event::System(SystemEvent::Hotkey(action)) => hotkeys::press(action, cx),
        Event::System(SystemEvent::Screens) => {
            lyrics::surroundings_changed(cx);
            lyrics::taskbar::taskbar_changed(cx);
            logo::follow(cx);
            navigator::in_window(cx, scale::follow);
        }
        Event::System(SystemEvent::Taskbar) => lyrics::taskbar::taskbar_changed(cx),
        Event::Media(MediaEvent::Play) => player.resume(),
        Event::Media(MediaEvent::Pause | MediaEvent::Stop) => player.pause(),
        Event::Media(MediaEvent::Next) => player.next(),
        Event::Media(MediaEvent::Previous) => player.previous(),
        Event::Media(MediaEvent::Seek(to)) => {
            player.seek(to);
            tell_position(true, cx);
        }
        Event::Button(button) => press(button, cx),
        Event::Toast(Press::Song) => show_main(cx),
        Event::Toast(Press::Downloads) => notices::open_downloads(cx),
        Event::Toast(Press::Like) => notices::like(cx),
        Event::Toast(Press::Back) => transport::back(cx),
        Event::Toast(Press::On) => transport::on(cx),
    }
}

fn press(button: Does, cx: &mut App) {
    match button {
        Does::Like => {
            if let Some(now) = Now::get(cx) {
                now::like(&now, cx);
            }
        }
        Does::Back => transport::back(cx),
        Does::Play => services(cx).playback.read(cx).toggle(cx),
        Does::On => transport::on(cx),
        Does::Lyrics => {
            transport::toggle_desktop_lyrics(cx);
        }
    }
}

fn look(cx: &App) -> Shown {
    let services = services(cx);
    let settings = services.settings.read(cx);
    let now = Now::get(cx);
    let liked = now.as_ref().and_then(|now| now.is_liked(cx));
    Shown {
        now: now.map(|now| Track {
            track: now.track,
            title: now.title.text().clone(),
            by: now.by_text().text().clone(),
            album: now.origin(),
            artwork: now.artwork.clone(),
        }),
        buttons: Buttons::get(cx),
        liked,
        lyrics: settings.desktop_lyrics.shown,
        media_keys: settings.shortcuts.media_keys,
        progress: settings.system.taskbar_progress,
        light_taskbar: cx.global::<Desktop>().light_taskbar,
    }
}

/// Applies the colors of the taskbar, which may have changed.
pub fn look_again(cx: &mut App) {
    cx.global_mut::<Desktop>().light_taskbar = system_uses_light_theme(cx);
    refresh(cx);
    logo::follow(cx);
    lyrics::taskbar::taskbar_changed(cx);
}

pub fn is_taskbar_light(cx: &App) -> bool {
    cx.try_global::<Desktop>()
        .is_some_and(|desktop| desktop.light_taskbar)
}

fn system_uses_light_theme(cx: &App) -> bool {
    if let Some(is_light) = seams::is_taskbar_light(cx) {
        return is_light;
    }
    windows_registry::CURRENT_USER
        .open(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize")
        .and_then(|key| key.get_u32("SystemUsesLightTheme"))
        .is_ok_and(|light| light != 0)
}

fn refresh(cx: &mut App) {
    // Deferred, because the main window may be in the middle of an update.
    cx.defer(|cx| {
        let now = look(cx);
        let Some(running) = &mut cx.global_mut::<Desktop>().running else {
            return;
        };
        let before = std::mem::replace(&mut running.shown, now.clone());
        if before != now {
            tell(&before, &now, cx);
        } else if now.buttons.is_playing() {
            // Only the position has changed.
            tell_position(false, cx);
        }
    });
}

fn tell(before: &Shown, now: &Shown, cx: &mut App) {
    let title = now.now.as_ref().map(Track::line);
    let turned = before.now != now.now;
    if turned {
        let title = title.clone().unwrap_or_else(|| "lapis".to_owned());
        let main = cx.global::<Desktop>().main;
        let _ = main.update(cx, |_, window, _| window.set_window_title(&title));
        let system = cx.global::<Desktop>().running.as_ref().map(|it| &it.system);
        if let Some(system) = system
            && let Err(error) = system.set_tip(&title)
        {
            log::warn!("cannot update the tooltip in the notification area: {error}");
        }
    }
    let buttons = buttons(now, cx);
    if let Some(taskbar) = &cx.global::<Desktop>().taskbar
        && let Err(error) = taskbar.set_buttons(buttons)
    {
        log::warn!("cannot update the taskbar buttons: {error}");
    }
    if let Err(error) = tell_media(before, now, turned, cx) {
        log::warn!("cannot update the media controls: {error}");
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
    media.set_can_go_back(now.buttons.back != Back::Dislike)?;
    let Some(track) = &now.now else {
        return media.clear();
    };
    if turned {
        media.set_track(&track.playing(None))?;
        ask_for_cover(track.clone(), cx);
    }
    let running = cx.global::<Desktop>().running.as_ref();
    match running.and_then(|running| running.media.as_ref()) {
        Some(media) => media.set_playing(now.buttons.is_playing()),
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

/// Adds the cover to the media controls once it is loaded.
fn ask_for_cover(track: Track, cx: &mut App) {
    let file = artwork::file(&track.artwork, 300, cx);
    let background = cx.background_executor().clone();
    let asking = cx.spawn(async move |cx| {
        let Ok(file) = file.await else {
            return;
        };
        // The system does not support every cover format.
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
                log::warn!("cannot set the cover in the media controls: {error}");
            }
        });
    });
    if let Some(running) = &mut cx.global_mut::<Desktop>().running {
        running.cover = asking;
    }
}

/// Updates the taskbar progress. The media controls are updated only every few
/// seconds, unless `at_once` is set.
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
        let shown = length.filter(|_| running.shown.progress);
        let done = shown.map(|length| position.at.as_secs_f32() / length.as_secs_f32());
        let is_paused = !running.shown.buttons.is_playing();
        let told = taskbar.set_progress(done.map(|done| (done.min(1.), is_paused)));
        if let Err(error) = told {
            log::warn!("cannot update the taskbar progress: {error}");
        }
    }
    if (at_once || position.at.as_secs().is_multiple_of(TOLD_EVERY))
        && let (Some(media), Some(length)) = (&running.media, length)
        && let Err(error) = media.set_position(position.at, length)
    {
        log::warn!("cannot update the position in the media controls: {error}");
    }
}

fn buttons(now: &Shown, cx: &App) -> Vec<Button> {
    let ink = if now.light_taskbar { 0x1b } else { 0xff };
    let button = |does: Does| {
        let ((icon, tip), enabled) = match does {
            Does::Like => {
                let liked = now.liked == Some(true);
                let face = match (now.buttons.is_episode(), liked) {
                    (true, true) => (IconName::ThumbsUp, common::thumb_undo()),
                    (true, false) => (IconName::ThumbsUp, common::thumb_up()),
                    (false, true) => (IconName::HeartFilled, common::unlike()),
                    (false, false) => (IconName::Heart, common::like()),
                };
                (face, now.liked.is_some())
            }
            Does::Back => (now.buttons.back_face(), now.buttons.is_there),
            Does::Play => (now.buttons.play_face(), now.buttons.is_there),
            Does::On => (now.buttons.on_face(), now.buttons.can_go_on()),
            Does::Lyrics if now.lyrics => {
                ((IconName::Captions, common::hide_desktop_lyrics()), true)
            }
            Does::Lyrics => ((IconName::Captions, common::show_desktop_lyrics()), true),
        };
        let strength = coverage(icon, PICTURE, cx)?;
        let picture = strength
            .into_iter()
            .map(|strength| [ink, ink, ink, strength]);
        Some(Button {
            does,
            icon: Icon::new(PICTURE, picture).ok()?,
            tip,
            enabled,
        })
    };
    Does::ALL.into_iter().filter_map(button).collect()
}

/// The alpha value of every pixel of an icon.
fn coverage(icon: IconName, side: i32, cx: &App) -> Option<Vec<u8>> {
    let renderer = cx.svg_renderer();
    let drawing = renderer.parse_svg(icon.source().as_bytes()).ok()?;
    let side = px(side as f32);
    let size = size(side, side).map(|side| gpui::DevicePixels(side.as_f32() as i32));
    let picture = renderer.render_parsed(&drawing, SvgSize::Size(size)).ok()?;
    let pixels = picture.as_bytes(0)?.as_chunks::<4>().0;
    Some(pixels.iter().map(|pixel| pixel[3]).collect())
}
