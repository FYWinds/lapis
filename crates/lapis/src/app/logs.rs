//! What the program notes about itself: files in the data directory, which
//! somebody can send along with a report. So nothing in them may tell what they
//! listen to or who they are. Whoever logs leaves that out; what other
//! libraries put into their errors is cut here.

use std::{
    borrow::Cow,
    ffi::c_void,
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{self, Write as _},
    os::windows::io::AsRawHandle as _,
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    ptr,
    sync::{
        atomic::{AtomicPtr, AtomicU32, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

use jiff::{Timestamp, tz::TimeZone};
use log::{Level, LevelFilter, Log, Metadata, Record};
use windows_sys::Win32::{
    Storage::FileSystem::WriteFile,
    System::{
        Diagnostics::Debug::{
            EXCEPTION_CONTINUE_SEARCH, EXCEPTION_POINTERS, SetUnhandledExceptionFilter,
        },
        LibraryLoader::{
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            GetModuleFileNameW, GetModuleHandleExW,
        },
    },
};

/// A file is put aside at this size, and so many of those are kept.
const SIZE: u64 = 1 << 20;
const KEPT: usize = 3;
/// Lines that may wait to be written. Whoever logs never waits for the disk.
const WAITING: usize = 4_096;
/// How much of the way to a panic is written down.
const WAY: usize = 12 << 10;
/// How long the end of the program may wait for the last lines.
const PATIENCE: Duration = Duration::from_secs(1);

const NAME: &str = "lapis.log";

/// The file that is written to, for what cannot wait for the thread.
static CURRENT: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

enum Message {
    Line(Timestamp, Level, Cow<'static, str>, String),
    /// Everything before this is to be on the disk.
    Flush(mpsc::Sender<()>),
}

struct Logger {
    lines: SyncSender<Message>,
}

/// Lines there was no room for.
static LOST: AtomicU32 = AtomicU32::new(0);

/// Writes to `logs` in this directory from now on. Without a file the program
/// goes on as well.
pub fn start(dir: &Path) {
    let writer = match Writer::open(dir.join("logs"), SIZE) {
        Ok(writer) => writer,
        Err(error) => return eprintln!("there is no log: {error}"),
    };
    let (lines, written) = mpsc::sync_channel(WAITING);
    let spawned = thread::Builder::new()
        .name("lapis-log".into())
        .spawn(move || writer.run(&written));
    if let Err(error) = spawned {
        return eprintln!("there is no log: {error}");
    }
    if log::set_boxed_logger(Box::new(Logger { lines })).is_err() {
        return;
    }
    log::set_max_level(if cfg!(debug_assertions) {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    });
    watch_for_crashes();
    log::info!(
        "lapis {} starts, {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
}

/// Call last: has everything written that was logged.
pub fn finish() {
    log::info!("lapis ends");
    log::logger().flush();
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let target = metadata.target();
        // Libraries say what they like, addresses and names among it, and some
        // all that comes over the network.
        target.starts_with("lapis")
            || (target.starts_with("gpui") && metadata.level() <= Level::Warn)
            // Which graphics card there is, and how it came back.
            || (target.starts_with("gpui_renderer_d3d11") && metadata.level() <= Level::Info)
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // What gpui says about failed calls has a target only.
        let from = record
            .module_path_static()
            .map_or_else(|| Cow::Owned(record.target().to_owned()), Cow::Borrowed);
        let text = clean(&record.args().to_string());
        #[cfg(debug_assertions)]
        eprintln!("{} {from}: {text}", record.level());
        let line = Message::Line(Timestamp::now(), record.level(), from, text);
        if self.lines.try_send(line).is_err() {
            LOST.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn flush(&self) {
        let until = Instant::now() + PATIENCE;
        let (done, is_done) = mpsc::channel();
        let mut message = Message::Flush(done);
        // There is no room while the disk does not take what is there.
        while let Err(TrySendError::Full(back)) = self.lines.try_send(message) {
            if Instant::now() >= until {
                return;
            }
            message = back;
            thread::sleep(Duration::from_millis(10));
        }
        let _ = is_done.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

struct Writer {
    dir: PathBuf,
    file: File,
    size: u64,
    limit: u64,
    zone: TimeZone,
    line: String,
}

impl Writer {
    fn open(dir: PathBuf, limit: u64) -> io::Result<Self> {
        fs::create_dir_all(&dir)?;
        let file = append(&dir.join(NAME))?;
        let size = file.metadata()?.len();
        CURRENT.store(file.as_raw_handle(), Ordering::Release);
        Ok(Self {
            dir,
            file,
            size,
            limit,
            zone: TimeZone::system(),
            line: String::new(),
        })
    }

    fn run(mut self, lines: &Receiver<Message>) {
        // Lines are only lost while others wait here, so there is one after them
        // that tells of it.
        while let Ok(message) = lines.recv() {
            let lost = LOST.swap(0, Ordering::Relaxed);
            if lost > 0 {
                let text = format!("{lost} lines were not written");
                self.write(Timestamp::now(), Level::Warn, module_path!(), &text);
            }
            match message {
                Message::Line(at, level, from, text) => self.write(at, level, &from, &text),
                Message::Flush(done) => {
                    let _ = self.file.sync_data();
                    let _ = done.send(());
                }
            }
        }
    }

    /// There is nobody to tell when it fails.
    fn write(&mut self, at: Timestamp, level: Level, from: &str, text: &str) {
        if self.size >= self.limit
            && let Err(error) = self.put_aside()
        {
            eprintln!("the log goes on in the same file: {error}");
            self.size = 0;
        }
        self.line.clear();
        let at = self.zone.to_datetime(at);
        let at = at.strftime("%Y-%m-%d %H:%M:%S%.3f");
        let _ = write!(self.line, "{at} {level:5} {from}: ");
        // One entry is one line, except for those that say more on lines of
        // their own.
        self.line.push_str(&text.replace('\n', "\n    "));
        self.line.push('\n');
        if self.file.write_all(self.line.as_bytes()).is_ok() {
            self.size += self.line.len() as u64;
        }
    }

    /// Begins a new file. The latest of the old ones is number 1.
    fn put_aside(&mut self) -> io::Result<()> {
        let old = |number: usize| self.dir.join(format!("lapis.{number}.log"));
        for number in (1..KEPT).rev() {
            match fs::rename(old(number), old(number + 1)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        fs::rename(self.dir.join(NAME), old(1))?;
        let file = append(&self.dir.join(NAME))?;
        CURRENT.store(file.as_raw_handle(), Ordering::Release);
        self.file = file;
        self.size = 0;
        Ok(())
    }
}

fn append(path: &Path) -> io::Result<File> {
    OpenOptions::new().append(true).create(true).open(path)
}

/// Takes out of an error what tells about the user: where their files are and
/// what they are called, and what an address asks for.
fn clean(text: &str) -> String {
    let mut rest = text;
    let mut clean = String::with_capacity(text.len());
    while let Some((at, is_address)) = next_place(rest) {
        let (before, place) = rest.split_at(at);
        clean.push_str(before);
        let quote = before.chars().next_back().filter(|c| "\"'`".contains(*c));
        // Without quotes there is no telling where a path ends.
        let end = match quote {
            Some(quote) => place.find(quote),
            None if is_address => place.find(|c: char| c.is_whitespace() || ")>,".contains(c)),
            None => place.find('\n'),
        };
        let (place, after) = place.split_at(end.unwrap_or(place.len()));
        if is_address {
            let (scheme, address) = place.split_once("://").unwrap_or(("", place));
            let host = address.split(['/', '?', '#']).next().unwrap_or_default();
            // A name and a password may be in front of it.
            let host = host.rsplit('@').next().unwrap_or_default();
            let _ = write!(clean, "{scheme}://{host}/…");
        } else {
            clean.push_str("<path>");
        }
        rest = after;
    }
    clean.push_str(rest);
    clean
}

/// Where the next path or address begins, and whether it is an address.
fn next_place(text: &str) -> Option<(usize, bool)> {
    let bytes = text.as_bytes();
    let is_start = |at: usize| at == 0 || !bytes[at - 1].is_ascii_alphanumeric();
    (0..bytes.len()).find_map(|at| {
        if !is_start(at) {
            return None;
        }
        match &bytes[at..] {
            // The debug format doubles the backslashes.
            [b'\\', b'\\', next, ..] if next.is_ascii_alphanumeric() || *next == b'?' => {
                Some((at, false))
            }
            [drive, b':', b'\\' | b'/', next, ..]
                if drive.is_ascii_alphabetic() && *next != b'/' =>
            {
                Some((at, false))
            }
            [first, ..] if first.is_ascii_alphabetic() => {
                let word = bytes[at..]
                    .iter()
                    .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'+')
                    .count();
                bytes[at + word..].starts_with(b"://").then_some((at, true))
            }
            _ => None,
        }
    })
}

/// Has a panic, and whatever else ends the program by force, leave a trace.
fn watch_for_crashes() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_now(&panic_entry(info));
        usual(info);
    }));
    // SAFETY: the function is there for as long as the program runs.
    unsafe { SetUnhandledExceptionFilter(Some(note_exception)) };
}

fn panic_entry(info: &PanicHookInfo<'_>) -> String {
    let payload = info.payload();
    let said = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("(says nothing)");
    let at = TimeZone::system().to_datetime(Timestamp::now());
    let at = at.strftime("%Y-%m-%d %H:%M:%S%.3f");
    let thread = thread::current();
    let mut entry = format!(
        "{at} PANIC {}: {}\n",
        thread.name().unwrap_or("(a thread)"),
        about_code(said)
    );
    if let Some(location) = info.location() {
        let file = without_home(location.file());
        let _ = writeln!(entry, "    at {file}:{}", location.line());
    }
    let way = std::backtrace::Backtrace::force_capture().to_string();
    let end = way.floor_char_boundary(WAY);
    entry.push_str(&without_home(&way[..end]));
    entry.push('\n');
    entry
}

/// What a panic says, without the text it may be about: slicing a text in the
/// middle of a character quotes all of it.
fn about_code(said: &str) -> String {
    let said = said.split(" of `").next().unwrap_or_default();
    let said = said.split("; it is inside").next().unwrap_or_default();
    clean(said)
}

/// Where the sources were built is no secret, but whose home that is.
fn without_home(text: &str) -> String {
    match dirs::home_dir() {
        Some(home) => text.replace(&*home.to_string_lossy(), "~"),
        None => text.to_owned(),
    }
}

/// Writes past the thread, which may never get to it again.
fn write_now(entry: &str) {
    let file = CURRENT.load(Ordering::Acquire);
    if file.is_null() {
        return;
    }
    let mut written = 0;
    // SAFETY: the handle is that of the file in use. If it is closed in this
    // very moment the call fails.
    unsafe {
        WriteFile(
            file,
            entry.as_ptr(),
            entry.len() as u32,
            &mut written,
            ptr::null_mut(),
        );
    }
}

/// Text on the stack: the heap may be what is broken.
struct Short {
    bytes: [u8; 256],
    len: usize,
}

impl std::fmt::Write for Short {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let room = &mut self.bytes[self.len..];
        let text = &text.as_bytes()[..text.len().min(room.len())];
        room[..text.len()].copy_from_slice(text);
        self.len += text.len();
        Ok(())
    }
}

/// The system calls this when nothing else has taken care of an exception, such
/// as reading memory that is not there.
unsafe extern "system" fn note_exception(info: *const EXCEPTION_POINTERS) -> i32 {
    // SAFETY: the system passes both for as long as this runs.
    let record = unsafe { &*(*info).ExceptionRecord };
    let address = record.ExceptionAddress;
    let mut module = ptr::null_mut();
    let mut name = [0u16; 260];
    // SAFETY: both only write to what they are given; the address does not have
    // to be valid.
    let len = unsafe {
        let flags =
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
        GetModuleHandleExW(flags, address.cast(), &mut module);
        if module.is_null() {
            // It went where no code is; without a module this would name the
            // program itself.
            0
        } else {
            GetModuleFileNameW(module, name.as_mut_ptr(), name.len() as u32)
        }
    };
    let name = &name[..(len as usize).min(name.len())];
    let file = name
        .rsplit(|unit| *unit == u16::from(b'\\'))
        .next()
        .unwrap_or_default();
    let mut entry = Short {
        bytes: [0; 256],
        len: 0,
    };
    let _ = write!(
        entry,
        "CRASH exception {:#010x} at ",
        record.ExceptionCode as u32
    );
    for unit in char::decode_utf16(file.iter().copied()) {
        let _ = entry.write_char(unit.unwrap_or('?'));
    }
    let offset = (address as usize).wrapping_sub(module as usize);
    let _ = writeln!(entry, "+{offset:#x}");
    if let Ok(entry) = std::str::from_utf8(&entry.bytes[..entry.len]) {
        write_now(entry);
    }
    EXCEPTION_CONTINUE_SEARCH
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leaves_out_what_tells_about_the_user() {
        let cases = [
            (
                r#"cannot open "D:\\Music\\曲名 - 歌手.flac": denied"#,
                r#"cannot open "<path>": denied"#,
            ),
            (
                r"cannot open D:\Music\曲名 - 歌手.flac: denied",
                "cannot open <path>",
            ),
            (r"cannot open \\nas\music\a.flac", "cannot open <path>"),
            (
                "asking (https://user:secret@example.com/song?token=1) failed",
                "asking (https://example.com/…) failed",
            ),
            ("socks5h://a:b@10.0.0.1:1080", "socks5h://10.0.0.1:1080/…"),
            (
                "/api/song/url: HTTP 200, code -460",
                "/api/song/url: HTTP 200, code -460",
            ),
            ("服务器: 没有回应", "服务器: 没有回应"),
        ];
        for (said, kept) in cases {
            assert_eq!(clean(said), kept);
        }
    }

    #[test]
    fn what_others_say_is_not_written_down_at_any_level() {
        let (lines, _written) = mpsc::sync_channel(1);
        let logger = Logger { lines };
        let hears = |target: &str, level| {
            let metadata = Metadata::builder().target(target).level(level).build();
            logger.enabled(&metadata)
        };
        for level in Level::iter() {
            assert!(hears("lapis::engine::releases", level));
            for other in [
                "velopack::manager",
                "ureq_proto::util",
                "hyper_util",
                "reqwest",
            ] {
                assert!(!hears(other, level), "{other} says something, {level}");
            }
        }
    }

    #[test]
    fn a_panic_does_not_quote_the_text_it_is_about() {
        let title = "曲名 (live)";
        let caught = std::panic::catch_unwind(|| title[..1].len());
        let payload = caught.expect_err("not between two characters");
        let said = payload.downcast_ref::<String>().expect("a message");
        assert!(said.contains('曲'));
        assert!(!about_code(said).contains('曲'));
    }

    #[test]
    fn keeps_a_few_files_and_no_more() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let mut writer = Writer::open(dir.path().to_owned(), 400)?;
        for number in 0..60 {
            writer.write(
                Timestamp::now(),
                Level::Info,
                "test",
                &format!("<{number}>"),
            );
        }
        let read = |name: &str| fs::read_to_string(dir.path().join(name));
        assert!(read(NAME)?.contains("<59>"));
        assert_eq!(fs::read_dir(dir.path())?.count(), KEPT + 1);
        // Nothing is lost between a file and the next.
        let all = read("lapis.2.log")? + &read("lapis.1.log")? + &read(NAME)?;
        let numbers: Vec<u32> = all
            .lines()
            .filter_map(|line| line.split_once('<')?.1.strip_suffix('>')?.parse().ok())
            .collect();
        assert!(numbers.is_sorted_by(|one, next| one + 1 == *next));
        Ok(())
    }
}
