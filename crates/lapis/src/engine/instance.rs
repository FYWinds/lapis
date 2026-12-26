//! Single instance: starting lapis again brings up the window of the running
//! one.
//!
//! The lock on the data directory decides which process is first. The second
//! one signals it through an event named after the directory. A message is passed
//! in a file there.

use std::{ffi::c_void, fs, io, path::Path, ptr, thread, time::Duration};

use windows_sys::Win32::{
    Foundation::{CloseHandle, WAIT_OBJECT_0},
    System::Threading::{
        CreateEventW, EVENT_MODIFY_STATE, INFINITE, OpenEventW, SetEvent, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::{
        ASFW_ANY, AllowSetForegroundWindow, MB_ICONERROR, MB_OK, MessageBoxW,
    },
};

/// The first instance may have only just taken the lock and not be listening
/// yet.
const TRIES: u32 = 60;
const PAUSE: Duration = Duration::from_millis(50);
/// The file with the message.
const MESSAGE: &str = "message";

struct Event(*mut c_void);

// SAFETY: Windows allows a handle to be used from any thread.
unsafe impl Send for Event {}

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is ours and no longer used.
        unsafe { CloseHandle(self.0) };
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The name is local to this Windows session, because a window on another
/// user's desktop cannot be brought up.
fn name(dir: &Path) -> Vec<u16> {
    // Only the prefix may contain a backslash, and Windows paths are not case
    // sensitive.
    let dir = dir.to_string_lossy().to_lowercase().replace('\\', "/");
    wide(&format!("Local\\lapis {dir}"))
}

/// Calls `ring` with the message whenever another process calls [`call`] with the
/// same directory, until this process ends.
pub fn answer(dir: &Path, ring: impl Fn(Option<String>) + Send + 'static) -> io::Result<()> {
    let name = name(dir);
    let message = dir.join(MESSAGE);
    // Left behind if the previous instance ended before reading it.
    let _ = fs::remove_file(&message);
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
                let said = fs::read_to_string(&message).ok();
                if said.is_some() {
                    let _ = fs::remove_file(&message);
                }
                ring(said);
            }
        })?;
    Ok(())
}

/// Makes the instance that uses this directory show its window, and passes it the
/// message. Returns false if it is not listening.
pub fn call(dir: &Path, message: Option<&str>) -> bool {
    let name = name(dir);
    for _ in 0..TRIES {
        // SAFETY: the name ends with a zero and outlives the call.
        let event = unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) };
        if event.is_null() {
            thread::sleep(PAUSE);
            continue;
        }
        let event = Event(event);
        // Not earlier: an instance that is starting removes old messages.
        if let Some(message) = message
            && let Err(error) = lapis_disk::replace(dir.join(MESSAGE), message.as_bytes())
        {
            log::error!("cannot pass a message to the running instance: {error}");
        }
        // Only a process started by the user may bring a window to the front or
        // let another process do so. If Windows refuses, the window flashes in
        // the taskbar instead.
        // SAFETY: takes no pointers, and the handle is open.
        return unsafe {
            AllowSetForegroundWindow(ASFW_ANY);
            SetEvent(event.0) != 0
        };
    }
    false
}

/// Shows a message box that explains why no window opens.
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
        // Different case, as a shortcut may have it.
        let same = dir.path().to_string_lossy().to_uppercase();
        answer(dir.path(), move |message| {
            let _ = sender.send(message);
        })?;
        // Only a failure takes this long.
        let heard = || rings.recv_timeout(Duration::from_secs(20)).ok().flatten();
        assert!(call(Path::new(&same), Some("hello")));
        assert_eq!(heard().as_deref(), Some("hello"));
        assert!(call(Path::new(&same), None));
        assert_eq!(heard(), None);
        Ok(())
    }
}
