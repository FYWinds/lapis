//! Controls the windows from a script, to inspect states that otherwise require
//! the pointer: hovering, dragging, the middle of an animation. The input is
//! sent to the window directly, so it does not affect the real pointer or the
//! focus of the user.
//!
//! `LAPIS_DEV_REMOTE` names a directory. When a file `run` appears there, it is
//! executed as a script with one command per line. When the script ends, `done`
//! is written with its output. Times are in milliseconds. Distances are in
//! layout pixels: `say` reports how many physical pixels each of them has,
//! including the scale of the system and the one from the settings. Divide
//! coordinates read from a picture by that number.
//!
//! ```text
//! cursor X Y               sets the desktop pointer position that windows see,
//!                          in physical pixels; `off` removes it
//! move X Y                 all input accepts `ctrl` or `shift` at the end
//! down X Y [right]
//! up X Y [right]
//! click X Y [right] [double]
//! drag X Y X Y TIME        presses, moves along the line, and keeps holding
//! glide X Y X Y TIME       the same without a button
//! wheel X Y LINES          positive is down
//! pad X Y PIXELS           vertical scrolling on a touchpad
//! swipe X Y PIXELS         scrolls to the right on a touchpad
//! key ctrl-a
//! text WORDS
//! compose LETTERS          sets the composition text of an input method
//! commit WORDS             commits the text of an input method
//! hold ctrl-alt            holds modifiers from now on; `hold none` releases
//! wait TIME
//! shot NAME [X Y W H]      writes NAME.png
//! carry X Y PATH           drags a file or folder in from another program
//! drop X Y                 drops it
//! leave                    drags it out of the window again
//! burst NAME COUNT TIME [X Y W H]
//! size W H
//! set CHOICE OPTION        selects an option in the development panel
//! open PAGE                opens a page by its saved route, like `playlist/2`
//! theme dark
//! quit
//! say                      reports the state of the app
//! even                     lists elements that should be centered but are not
//! on NAME                  selects the window for the following commands:
//!                          `main`, or a window that was given a name
//! ```

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::str::SplitWhitespace;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AsyncApp, ExternalPaths, FileDropEvent, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, OperatingSystem, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window,
    point, px, size,
};
use lapis_ui::AppearanceMode;

use crate::DevTools;

const LOOK: Duration = Duration::from_millis(30);
/// Time between two positions of a moving pointer.
const STEP: Duration = Duration::from_millis(8);

/// Describes the state of the app for a script.
pub type Report = Box<dyn Fn(&mut Window, &mut App) -> String>;

pub(crate) fn dir() -> Option<PathBuf> {
    std::env::var_os("LAPIS_DEV_REMOTE").map(PathBuf::from)
}

/// Runs scripts until the app exits.
pub(crate) fn listen(window: AnyWindowHandle, cx: &App) {
    let Some(dir) = dir() else {
        return;
    };
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(LOOK).await;
            let script = dir.join("run");
            let Ok(text) = std::fs::read_to_string(&script) else {
                continue;
            };
            // The writer renames the file into place, so it is complete.
            let _ = std::fs::remove_file(&script);
            let mut said = String::new();
            let mut at = window;
            for line in text.lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Err(error) = run(line, &dir, window, &mut at, &mut said, cx).await {
                    let _ = writeln!(said, "{line}: {error}");
                }
            }
            let part = dir.join("done.part");
            if std::fs::write(&part, said).is_ok() {
                let _ = std::fs::rename(part, dir.join("done"));
            }
        }
    })
    .detach();
}

type Outcome<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn number(words: &mut SplitWhitespace) -> Outcome<f32> {
    Ok(words.next().ok_or("a number is missing")?.parse()?)
}

fn place(words: &mut SplitWhitespace) -> Outcome<Point<Pixels>> {
    Ok(point(px(number(words)?), px(number(words)?)))
}

/// The words after the coordinates: buttons and modifier keys.
struct Manner {
    button: MouseButton,
    count: usize,
    modifiers: Modifiers,
}

impl Manner {
    fn of(words: SplitWhitespace) -> Self {
        let mut manner = Self {
            button: MouseButton::Left,
            count: 1,
            modifiers: Modifiers::default(),
        };
        for word in words {
            match word {
                "right" => manner.button = MouseButton::Right,
                "double" => manner.count = 2,
                "ctrl" => manner.modifiers.control = true,
                "shift" => manner.modifiers.shift = true,
                _ => {}
            }
        }
        manner
    }

    fn moved(&self, position: Point<Pixels>, held: bool) -> PlatformInput {
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: held.then_some(self.button),
            modifiers: self.modifiers,
        })
    }

    fn down(&self, position: Point<Pixels>, click_count: usize) -> PlatformInput {
        PlatformInput::MouseDown(MouseDownEvent {
            button: self.button,
            position,
            modifiers: self.modifiers,
            click_count,
            first_mouse: false,
        })
    }

    fn up(&self, position: Point<Pixels>, click_count: usize) -> PlatformInput {
        PlatformInput::MouseUp(MouseUpEvent {
            button: self.button,
            position,
            modifiers: self.modifiers,
            click_count,
        })
    }
}

async fn send(
    window: AnyWindowHandle,
    cx: &mut AsyncApp,
    events: impl IntoIterator<Item = PlatformInput>,
) -> Outcome {
    for event in events {
        window.update(cx, |_, window, cx| {
            window.dispatch_event(event, cx);
        })?;
        // Hit testing uses the last frame, so wait until it was drawn.
        cx.background_executor().timer(STEP * 2).await;
    }
    Ok(())
}

async fn run(
    line: &str,
    dir: &Path,
    main: AnyWindowHandle,
    at: &mut AnyWindowHandle,
    said: &mut String,
    cx: &mut AsyncApp,
) -> Outcome {
    let mut words = line.split_whitespace();
    let command = words.next().unwrap_or_default();
    let window = *at;
    match command {
        "cursor" => {
            let at = match words.clone().next() {
                Some("off") => None,
                _ => Some((number(&mut words)? as i32, number(&mut words)? as i32)),
            };
            cx.update(|_| crate::CURSOR.set(at));
        }
        "move" => {
            let at = place(&mut words)?;
            send(window, cx, [Manner::of(words).moved(at, false)]).await?;
        }
        "down" => {
            let at = place(&mut words)?;
            let manner = Manner::of(words);
            send(window, cx, [manner.moved(at, false), manner.down(at, 1)]).await?;
        }
        "up" => {
            let at = place(&mut words)?;
            let manner = Manner::of(words);
            send(window, cx, [manner.up(at, 1), manner.moved(at, false)]).await?;
        }
        "click" => {
            let at = place(&mut words)?;
            let manner = Manner::of(words);
            send(window, cx, [manner.moved(at, false)]).await?;
            for count in 1..=manner.count {
                send(window, cx, [manner.down(at, count), manner.up(at, count)]).await?;
            }
        }
        "drag" | "glide" => {
            let (from, to) = (place(&mut words)?, place(&mut words)?);
            let length = Duration::from_millis(number(&mut words)? as u64);
            let manner = Manner::of(words);
            let held = command == "drag";
            send(window, cx, [manner.moved(from, false)]).await?;
            if held {
                send(window, cx, [manner.down(from, 1)]).await?;
            }
            let start = Instant::now();
            loop {
                let part = (start.elapsed().as_secs_f32() / length.as_secs_f32()).min(1.);
                let at = from + (to - from) * part;
                window.update(cx, |_, window, cx| {
                    window.dispatch_event(manner.moved(at, held), cx);
                })?;
                cx.background_executor().timer(STEP).await;
                if part >= 1. {
                    break;
                }
            }
        }
        "leave" => {
            let event = PlatformInput::FileDrop(FileDropEvent::Exited);
            send(window, cx, [event]).await?;
        }
        "wheel" | "pad" | "swipe" => {
            let position = place(&mut words)?;
            let way = number(&mut words)?;
            let manner = Manner::of(words);
            let delta = match command {
                // The system turns Shift and the wheel into horizontal scrolling.
                "wheel" if manner.modifiers.shift => ScrollDelta::Lines(point(-way, 0.)),
                "wheel" => ScrollDelta::Lines(point(0., -way)),
                "pad" => ScrollDelta::Pixels(point(px(0.), px(-way))),
                _ => ScrollDelta::Pixels(point(px(-way), px(0.))),
            };
            let event = PlatformInput::Scroll(ScrollEvent {
                position,
                delta,
                modifiers: manner.modifiers,
                ..ScrollEvent::default()
            });
            send(window, cx, [event]).await?;
        }
        "carry" => {
            let position = place(&mut words)?;
            let path = words.collect::<Vec<_>>().join(" ");
            let paths = ExternalPaths([PathBuf::from(path)].into_iter().collect());
            let events = [
                FileDropEvent::Entered { position, paths },
                FileDropEvent::Pending { position },
            ];
            send(window, cx, events.map(PlatformInput::FileDrop)).await?;
        }
        "drop" => {
            // The drop event would bring the window to the front, so release
            // the mouse button instead.
            let manner = Manner::of("".split_whitespace());
            send(window, cx, [manner.up(place(&mut words)?, 1)]).await?;
            window.update(cx, |_, window, cx| {
                let over = PlatformInput::FileDrop(FileDropEvent::Exited);
                window.dispatch_event(over, cx);
            })?;
        }
        "key" => {
            let key = words.next().ok_or("no key")?;
            let key = Keystroke::parse_with_os(key, OperatingSystem::Windows)
                .map_err(|error| error.to_string())?;
            press(window, key, cx)?;
        }
        "hold" => {
            let held = words.next().ok_or("no keys to hold")?;
            let modifiers = match held {
                "none" => Modifiers::default(),
                held => {
                    let key =
                        Keystroke::parse_with_os(&format!("{held}-a"), OperatingSystem::Windows);
                    key.map_err(|error| error.to_string())?.modifiers
                }
            };
            let event = PlatformInput::ModifiersChanged(ModifiersChangedEvent {
                modifiers,
                ..ModifiersChangedEvent::default()
            });
            send(window, cx, [event]).await?;
        }
        "text" => {
            let text = line.strip_prefix("text").unwrap_or_default().trim();
            for letter in text.chars() {
                let key = Keystroke {
                    key: letter.to_string(),
                    key_char: Some(letter.to_string()),
                    ..Keystroke::default()
                };
                press(window, key, cx)?;
            }
        }
        #[cfg(windows)]
        "compose" | "commit" => {
            let words = line.split_once(' ').map_or("", |(_, words)| words.trim());
            compose(window, words, line.starts_with("commit"), cx)?;
        }
        "wait" => {
            let time = Duration::from_millis(number(&mut words)? as u64);
            cx.background_executor().timer(time).await;
        }
        "shot" => {
            let name = words.next().ok_or("no name")?;
            let region = region(&mut words);
            let file = dir.join(name).with_extension("png");
            capture(window, region, file, cx)?;
        }
        "burst" => {
            let name = words.next().ok_or("no name")?;
            let count = number(&mut words)? as usize;
            let every = Duration::from_millis(number(&mut words)? as u64);
            let region = region(&mut words);
            let start = Instant::now();
            for index in 0..count {
                let _ = writeln!(
                    said,
                    "{name}-{index:02} at {} ms",
                    start.elapsed().as_millis()
                );
                let file = dir.join(format!("{name}-{index:02}.png"));
                capture(window, region, file, cx)?;
                let next = every * (index as u32 + 1);
                let rest = next.saturating_sub(start.elapsed());
                cx.background_executor().timer(rest).await;
            }
        }
        "size" => {
            let (width, height) = (number(&mut words)?, number(&mut words)?);
            window.update(cx, |_, window, _| {
                window.resize(size(px(width), px(height)))
            })?;
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
        }
        "set" => {
            let (id, option) = (words.next().ok_or("no choice")?, words.next());
            let option = option.ok_or("no option")?;
            cx.update(|cx| {
                let choices = &cx.global::<DevTools>().choices;
                let choice = choices.iter().position(|choice| choice.id == id)?;
                let options = &choices[choice].options;
                let index = options.iter().position(|(id, _)| *id == option)?;
                crate::choose(cx, choice, index);
                Some(())
            })
            .ok_or("no such choice")?;
        }
        "on" => {
            let name = words.next().ok_or("no name")?;
            let named = cx.update(|cx| {
                let windows = &cx.global::<DevTools>().windows;
                let mut named = windows.iter().filter(|(own, _)| *own == name);
                named.next_back().map(|(_, window)| *window)
            });
            *at = match name {
                "main" => main,
                _ => named.ok_or("no such window")?,
            };
        }
        "open" => {
            let page = words.next().ok_or("no page")?;
            let open = cx.update(|cx| {
                let open = cx.global::<DevTools>().open?;
                open(page, cx).then_some(())
            });
            open.ok_or("no such page")?;
        }
        "quit" => cx.update(|cx| cx.quit()),
        "exercise" => cx.update(crate::frame_log::exercise),
        "theme" => {
            let mode = words.next().and_then(AppearanceMode::from_id);
            let mode = mode.ok_or("no such theme")?;
            cx.update(|cx| lapis_ui::set_appearance_mode(cx, mode));
        }
        "even" => {
            let uneven = window.update(cx, |_, window, _| crate::uneven(window))?;
            for (what, count) in uneven {
                let _ = writeln!(said, "{count} times {what}");
            }
        }
        "say" => {
            let report = main.update(cx, |_, window, cx| {
                let report = cx.global_mut::<DevTools>().report.take()?;
                let text = report(window, cx);
                cx.global_mut::<DevTools>().report = Some(report);
                Some(text)
            })?;
            let _ = writeln!(said, "{}", report.unwrap_or_default());
        }
        _ => return Err("unknown command".into()),
    }
    Ok(())
}

fn press(window: AnyWindowHandle, key: Keystroke, cx: &mut AsyncApp) -> Outcome {
    let down = key.clone();
    window.update(cx, |_, window, cx| {
        if matches!(down.key.as_str(), "enter" | "tab") {
            // `dispatch_keystroke` would also type the character if no action
            // handles the key, which Windows does not do.
            let down = KeyDownEvent {
                keystroke: down,
                is_held: false,
                prefer_character_input: false,
            };
            window.dispatch_event(PlatformInput::KeyDown(down), cx);
        } else {
            window.dispatch_keystroke(down, cx);
        }
    })?;
    // Buttons react when the key is released. Send that in a separate update,
    // so that work deferred by the key press has run.
    window.update(cx, |_, window, cx| {
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx)
    })?;
    Ok(())
}

/// Makes Windows send the window the same messages as an input method.
#[cfg(windows)]
fn compose(window: AnyWindowHandle, words: &str, is_done: bool, cx: &mut AsyncApp) -> Outcome {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::Input::Ime::{
        COMPOSITIONSTRING, GCS_COMPSTR, GCS_RESULTSTR, HIMC, INPUTCONTEXT, ImmCreateIMCC,
        ImmGetCompositionStringW, ImmGetContext, ImmLockIMCC, ImmReleaseContext, ImmUnlockIMC,
        ImmUnlockIMCC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_IME_COMPOSITION};

    // Missing in `windows-sys`.
    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmLockIMC(context: HIMC) -> *mut INPUTCONTEXT;
    }

    let handle = window.update(cx, |_, window, _| {
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    })?;
    let Ok(RawWindowHandle::Win32(handle)) = handle else {
        return Err("not a Win32 window".into());
    };
    let handle = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let words: Vec<u16> = words.encode_utf16().collect();
    let what = if is_done { GCS_RESULTSTR } else { GCS_COMPSTR };
    let head = size_of::<COMPOSITIONSTRING>();
    // SAFETY: the window belongs to this thread and still exists. It is not
    // borrowed here, because the message is delivered back to it. The memory
    // block has the size it declares, and the input context keeps it.
    let kept = unsafe {
        let context = ImmGetContext(handle);
        if context.is_null() {
            return Err("the window has no input method".into());
        }
        let block = ImmCreateIMCC((head + words.len() * 2) as u32);
        let text = ImmLockIMCC(block).cast::<COMPOSITIONSTRING>();
        text.write(std::mem::zeroed());
        (*text).dwSize = (head + words.len() * 2) as u32;
        let (length, offset) = (words.len() as u32, head as u32);
        if is_done {
            ((*text).dwResultStrLen, (*text).dwResultStrOffset) = (length, offset);
        } else {
            ((*text).dwCompStrLen, (*text).dwCompStrOffset) = (length, offset);
        }
        let letters = text.cast::<u8>().add(head).cast::<u16>();
        letters.copy_from_nonoverlapping(words.as_ptr(), words.len());
        ImmUnlockIMCC(block);
        let input = ImmLockIMC(context);
        (*input).hCompStr = block;
        ImmUnlockIMC(context);
        let kept = ImmGetCompositionStringW(context, what, std::ptr::null_mut(), 0);
        ImmReleaseContext(handle, context);
        SendMessageW(handle, WM_IME_COMPOSITION, 0, what as isize);
        kept
    };
    if kept as usize != words.len() * 2 {
        return Err(format!("the input method kept {kept} bytes").into());
    }
    Ok(())
}

/// Left, top, width and height.
type Region = Option<[f32; 4]>;

fn region(words: &mut SplitWhitespace) -> Region {
    let mut next = || number(words).ok();
    Some([next()?, next()?, next()?, next()?])
}

/// Saves the last frame of the window. The file is encoded in the background,
/// so that taking a series of pictures does not slow down the window.
fn capture(window: AnyWindowHandle, region: Region, file: PathBuf, cx: &mut AsyncApp) -> Outcome {
    let (picture, scale) = window.update(cx, |_, window, _| {
        (window.render_to_image(), window.scale_factor())
    })?;
    let picture = picture.map_err(|error| error.to_string())?;
    let work = async move {
        let (width, height) = (
            i32::from(picture.size().width) as u32,
            i32::from(picture.size().height) as u32,
        );
        let mut pixels = picture.as_bytes().to_vec();
        for [blue, green, red, alpha] in pixels.as_chunks_mut::<4>().0 {
            std::mem::swap(blue, red);
            // Blend with black. Without this, content that fades out in a
            // window without a background would look fully opaque.
            for part in [blue, green, red] {
                *part = (u16::from(*part) * u16::from(*alpha) / 0xff) as u8;
            }
            *alpha = 0xff;
        }
        let Some(mut image) = image::RgbaImage::from_raw(width, height, pixels) else {
            return;
        };
        if let Some(region) = region {
            let [x, y, w, h] = region.map(|side| (side * scale).max(0.) as u32);
            image = image::imageops::crop_imm(&image, x, y, w, h).to_image();
        }
        // Rename the finished file, so that readers never see a partial one.
        let part = file.with_extension("part");
        if image
            .save_with_format(&part, image::ImageFormat::Png)
            .is_ok()
        {
            let _ = std::fs::rename(part, file);
        }
    };
    cx.background_executor().spawn(work).detach();
    Ok(())
}
