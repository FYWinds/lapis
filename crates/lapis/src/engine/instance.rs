//! One lapis at a time: starting it again brings the window up that is there.
//!
//! The lock of the data directory says who is first. An event that is named
//! after the directory is how the second one gets through to it.

use std::{ffi::c_void, io, path::Path, ptr, thread, time::Duration};

use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, MB_ICONERROR, MB_OK, MessageBoxW,
    },
};

/// The first one may have taken the lock just now and not listen yet.
const TRIES: u32 = 60;
const PAUSE: Duration = Duration::from_millis(50);

struct Event(*mut c_void);

// SAFETY: the system lets any thread use a handle.
unsafe impl Send for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and not used any more.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// For this Windows session: a window on the desktop of another user cannot be
/// brought up.
fn name(dir: &Path) -> Vec<u16> {
    // Only the prefix may have a backslash, and Windows does not care about the
    // case of a path.
    let dir = dir.to_string_lossy().to_lowercase().replace('\\', "/");
    wide(&format!("Local\\lapis {dir}"))
}

/// Calls `ring` whenever another process calls [`call`] with the same
/// directory, for as long as this one runs.
pub fn answer(dir: &Path, ring: impl Fn() + Send + 'static) -> io::Result<()> {
    let name = name(dir);
    // SAFETY: the name ends with a zero and outlives the call.
    let event = Event(unsafe { CreateEventW(ptr::null(), 0, 0, name.as_ptr()) });
    if event.0.is_null() {
        return Err(io::Error::last_os_error());
    }
    thread::Builder::new()
        .name("lapis-instance".into())
        .spawn(move || {
            let event = event;
            // SAFETY: the handle is open until the thread ends.
            while unsafe { WaitForSingleObject(event.0, INFINITE) } == WAIT_OBJECT_0 {
                ring();
            }
        })?;
    Ok(())
}

/// Has the lapis that works with this directory show its window. False if it
/// does not listen.
pub fn call(dir: &Path) -> bool {
    let name = name(dir);
    for _ in 0..TRIES {
        // SAFETY: the name ends with a zero and outlives the call.
        let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if event.is_null() {
            thread::sleep(PAUSE);
            continue;
        }
        let event = Event(event);
        // Only who was started by the user may bring a window to the front, or
        // let somebody else do so. If that is refused, the window blinks in the
        // task bar instead.
        // SAFETY: takes no pointers, and the handle is open.
        return unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(event.0) != 0
        };
    }
    false
}

/// Says why there will be no window.
pub fn complain(text: &str) {
    let (text, title) = (wide(text), wide("lapis"));
    // SAFETY: both texts end with a zero and outlive the call.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        )
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_one_hears_the_second() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let (sender, rings) = std::sync::mpsc::channel();
        // Written another way, as a shortcut may have it.
        let same = dir.path().to_string_lossy().to_uppercase();
        let caller = thread::spawn(move || call(Path::new(&same)));
        answer(dir.path(), move || {
            let _ = sender.send(());
        })?;
        assert!(caller.join().is_ok_and(|heard| heard));
        assert!(rings.recv_timeout(Duration::from_secs(10)).is_ok());
        Ok(())
    }
}
