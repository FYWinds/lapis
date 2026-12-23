//! What there is of lapis outside of its window: the icon in the notification
//! area and its menu, the buttons and the progress on the taskbar, the media
//! controls of the system, and its notifications. And what the system does for
//! lapis: starting it, and passing on keys that are pressed elsewhere. And what
//! another program shows of it.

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

/// What the system reports, from wherever.
#[derive(Debug, Clone, Copy)]
enum Event {
    System(SystemEvent),
    Media(MediaEvent),
    /// One of those on the taskbar.
    Button(Does),
    Toast(Press),
}

struct Desktop {
    main: AnyWindowHandle,
    handle: Handle,
    /// The taskbar and the media controls are extras: lapis runs without.
    taskbar: Option<Taskbar>,
    events: (Sender<Event>, Receiver<Event>),
    /// How many pixels the screen of the main window has to a logical one.
    scale: f32,
    icons: WindowIcons,
    light_taskbar: bool,
    /// From when the engine runs.
    running: Option<Running>,
}

impl Global for Desktop {}

struct Running {
    hotkeys: Hotkeys,
    system: SystemWindow,
    /// What the icon in the notification area shows, and how large it is.
    tray: Option<(LogoPaint, i32)>,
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
    buttons: Buttons,
    /// Whether the song is liked, if it can be.
    liked: Option<bool>,
    lyrics: bool,
    media_keys: bool,
    /// Whether the taskbar has how far it is.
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

/// Removes what the system was told about this program, before it is
/// uninstalled.
pub fn forget() {
    let told = [
        ("starts it", autostart::forget()),
        ("knows it", toast::forget(notices::APP_ID)),
    ];
    for (what, forgotten) in told {
        if let Err(error) = forgotten {
            log::warn!("the system still {what}: {error}");
        }
    }
}

/// Call where gpui builds the main window: it is not on the taskbar yet.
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
        light_taskbar: is_taskbar_light(),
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
    discord::start(cx);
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
    let media = MediaControls::new(system.hwnd(), sender);
    cx.global_mut::<Desktop>().running = Some(Running {
        hotkeys: Hotkeys::new(system.hwnd()),
        system,
        tray: None,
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
    let paint = looks::logo(cx);
    if let Some(running) = &mut cx.global_mut::<Desktop>().running
        && let Err(error) = logo::show_in_tray(running, paint)
    {
        log::warn!("there is no icon in the notification area yet: {error}");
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
            say(text::still_here(), text::still_here_text(), cx);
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
    let mut remembered = services(cx).settings.read(cx).remembered.clone();
    if !*told(&mut remembered) {
        crate::settings::change(cx, |settings| *told(&mut settings.remembered) = true);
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
        Event::System(SystemEvent::TrayMenu) => tray_menu::open(cx),
        Event::System(SystemEvent::Look) => {
            cx.global_mut::<Desktop>().light_taskbar = is_taskbar_light();
            refresh(cx);
            logo::follow(cx);
        }
        Event::System(SystemEvent::Hotkey(action)) => hotkeys::press(action, cx),
        Event::System(SystemEvent::Screens) => {
            lyrics::surroundings_changed(cx);
            logo::follow(cx);
            navigator::in_window(cx, scale::follow);
        }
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
        } else if now.buttons.is_playing() {
            // Another second of it is over.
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
            log::warn!("the icon in the notification area says what was before: {error}");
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
        let shown = length.filter(|_| running.shown.progress);
        let done = shown.map(|length| position.at.as_secs_f32() / length.as_secs_f32());
        let is_paused = !running.shown.buttons.is_playing();
        let told = taskbar.set_progress(done.map(|done| (done.min(1.), is_paused)));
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
