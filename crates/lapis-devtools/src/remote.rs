//! Works the windows from a script, for looking at states a person gets
//! into with the pointer: hovering, dragging, the middle of an animation. The
//! input goes into the window itself, so the pointer and the focus of whoever
//! uses the computer stay where they are.
//!
//! With `LAPIS_DEV_REMOTE` set to a directory, a file `run` that appears there
//! is taken as a script, one command to a line, and `done` is written when it
//! is over, with what was said on the way. Times are milliseconds. Distances
//! are the pixels that the interface is laid out in: `say` tells how many
//! physical ones each of them has, with the scale of the system and that of the
//! settings in it. A place that is read off a picture is divided by that.
//!
//! ```text
//! cursor X Y               where windows find the pointer when they look for it
//!                          on the desktop, in physical pixels; `off` ends it
//! move X Y                 with `ctrl` or `shift` after it, like all input
//! down X Y [right]
//! up X Y [right]
//! click X Y [right] [double]
//! drag X Y X Y TIME        down, along the line, and still held
//! glide X Y X Y TIME       the same without a button
//! wheel X Y LINES          downwards positive
//! pad X Y PIXELS
//! swipe X Y PIXELS       to the right on a touch pad
//! key ctrl-a
//! text WORDS
//! compose LETTERS          what an input method has put together so far
//! commit WORDS             and what became of it
//! hold ctrl-alt            what is held down from now on; `hold none`
//! wait TIME
//! shot NAME [X Y W H]      writes NAME.png
//! carry X Y PATH           a file or folder of another program, still held
//! drop X Y                 lets go of it
//! leave                    or takes it away again
//! burst NAME COUNT TIME [X Y W H]
//! size W H
//! set CHOICE OPTION        a choice of the development panel
//! open PAGE                as it is saved, such as `playlist/2`
//! theme dark
//! quit
//! say                      what the app has to say about itself
//! even                     what is to be in the middle of something and is not
//! on NAME                  the window that is worked from here on: `main`, or one
//!                          that was given a name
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
/// Between two positions of a pointer on its way.
const STEP: Duration = Duration::from_millis(8);

/// What the app says about itself when a script asks.
pub type Report = Box<dyn Fn(&mut Window, &mut App) -> String>;

pub(crate) fn dir() -> Option<PathBuf> {
    std::env::var_os("LAPIS_DEV_REMOTE").map(PathBuf::from)
}

/// Follows the scripts for as long as the window is there.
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
            // Renamed into place by whoever writes it, so it is complete.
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

/// The words after the places: buttons, keys held.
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
        // What it hits is only known once the last one was drawn.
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
                // As the system has it.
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
            // Not the event for it: that brings the window to the front.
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
            let held = words.next().ok_or("nothing to hold")?;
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
        _ => return Err("not a command".into()),
    }
    Ok(())
}

fn press(window: AnyWindowHandle, key: Keystroke, cx: &mut AsyncApp) -> Outcome {
    let down = key.clone();
    window.update(cx, |_, window, cx| {
        if matches!(down.key.as_str(), "enter" | "tab") {
            // Otherwise it is taken for the character as well where no action
            // is, which Windows does not do.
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
    // A button is only pressed when the key comes up. That is an event of its
    // own: what the first one put off has happened by then.
    window.update(cx, |_, window, cx| {
        window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke: key }), cx)
    })?;
    Ok(())
}

/// Has Windows tell the window the same as when an input method is at work.
#[cfg(windows)]
fn compose(window: AnyWindowHandle, words: &str, is_done: bool, cx: &mut AsyncApp) -> Outcome {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::Input::Ime::{
        COMPOSITIONSTRING, GCS_COMPSTR, GCS_RESULTSTR, HIMC, INPUTCONTEXT, ImmCreateIMCC,
        ImmGetCompositionStringW, ImmGetContext, ImmLockIMCC, ImmReleaseContext, ImmUnlockIMC,
        ImmUnlockIMCC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_IME_COMPOSITION};

    // Missing in the bindings.
    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmLockIMC(context: HIMC) -> *mut INPUTCONTEXT;
    }

    let handle = window.update(cx, |_, window, _| {
        HasWindowHandle::window_handle(window).map(|handle| handle.as_raw())
    })?;
    let Ok(RawWindowHandle::Win32(handle)) = handle else {
        return Err("not a window of Windows".into());
    };
    let handle = handle.hwnd.get() as windows_sys::Win32::Foundation::HWND;
    let words: Vec<u16> = words.encode_utf16().collect();
    let what = if is_done { GCS_RESULTSTR } else { GCS_COMPSTR };
    let head = size_of::<COMPOSITIONSTRING>();
    // SAFETY: the window belongs to this thread and is still there. It is not
    // borrowed now, since the message comes back to it. The memory is as large
    // as it says it is, and stays with the input context.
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

/// Writes what the window showed last. The file is made in the background, so
/// that a series of pictures does not slow down what it is of.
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
            // On black, where nothing or little is drawn: as it is, what fades
            // away in a window without a ground would look all there.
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
        // Whoever waits for it finds all of it or nothing.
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
