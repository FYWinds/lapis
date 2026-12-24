//! The settings at runtime, and the file that stores them.

use std::{
    fs, io,
    path::{Path, PathBuf},
    str,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use event_listener::Event;
use lapis_disk::{Signal, Watch, backup_path, replace};
use lapis_model::{Error, ErrorKind, Result};
use toml_edit::DocumentMut;

use crate::{
    Settings,
    settings::{mask, seal},
};

const FILE: &str = "settings.toml";
const HEADER: &str = "# Settings of lapis. Settings that are not listed have their default.\n\n";

/// How long changes are collected before they are written together.
const GATHER: Duration = Duration::from_millis(500);
/// How long to wait after the file could not be read or written. Virus scanners
/// keep new files open for a while.
const RETRY: Duration = Duration::from_secs(5);
/// Number of attempts to read the file at startup, and the pause between them,
/// before continuing without it.
const TRIES: u32 = 10;
const PAUSE: Duration = Duration::from_millis(50);
/// Maximum number of errors to remove from a damaged file before giving up.
const REPAIRS: usize = 50;

/// Holds the settings. A change takes effect immediately. It is written to the
/// file a little later, together with others, at the latest when this is dropped.
pub struct Preferences {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
}

struct Shared {
    state: Mutex<State>,
    /// Wakes the thread that writes the file.
    wake: Condvar,
    changed: Signal,
    /// Notified when an attempt to read or write has finished.
    attempted: Event,
}

struct State {
    settings: Arc<Settings>,
    /// Incremented with every change.
    version: u64,
    /// The version that is in the file.
    written: u64,
    /// The version of the last attempt to write, the number of attempts so far,
    /// and the error of the last one.
    attempted: u64,
    attempts: u64,
    problem: Option<Error>,
    hurry: bool,
    closing: bool,
    /// Why the file has not been read yet.
    unread: Option<Error>,
    backup: Option<PathBuf>,
}

impl Preferences {
    /// Reads `settings.toml` in `dir`, which does not have to exist. Always
    /// returns usable settings. See [`Self::unread`] and [`Self::backup`] for
    /// possible problems. This is the only call that blocks on disk access.
    pub fn open(dir: impl AsRef<Path>) -> Self {
        Self::open_with(dir, PAUSE)
    }

    /// Same as [`Self::open`], with a custom pause between attempts to read a
    /// file that another program has locked.
    pub fn open_with(dir: impl AsRef<Path>, pause: Duration) -> Self {
        let mut file = SettingsFile {
            path: dir.as_ref().join(FILE),
            known: Settings::default(),
        };
        let mut tries = 1;
        let opened = loop {
            match file.open() {
                Err(_) if tries < TRIES => thread::sleep(pause),
                opened => break opened,
            }
            tries += 1;
        };
        let (backup, unread) = match opened {
            Ok(backup) => (backup, None),
            Err(error) => {
                log::warn!("cannot read the settings: {error}");
                (None, Some(failure(&error)))
            }
        };
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                settings: Arc::new(file.known.clone()),
                version: 0,
                written: 0,
                attempted: 0,
                attempts: 0,
                problem: None,
                hurry: false,
                closing: false,
                unread,
                backup,
            }),
            wake: Condvar::new(),
            changed: Signal::new(),
            attempted: Event::new(),
        });
        let writer = thread::Builder::new()
            .name("lapis settings".into())
            .spawn({
                let shared = shared.clone();
                move || shared.work(file)
            })
            .expect("cannot start the settings thread");
        Self {
            shared,
            writer: Some(writer),
        }
    }

    /// Returns the error if the file could not be read yet. The settings are then
    /// the defaults and not what the user has chosen, so they must not cause
    /// anything the user may not want. Reading is retried regularly. Once it
    /// succeeds, the changes made here are merged with the file, and
    /// [`Self::watch`] notifies.
    pub fn unread(&self) -> Option<Error> {
        self.shared.state().unread.clone()
    }

    /// Returns the path of the backup from the last time the file was found
    /// damaged: at startup, or later, after someone edited it. In the second case
    /// [`Self::watch`] notifies as well. At startup, all settings that can still
    /// be read are used. Later, the loaded settings stay in use. Secrets that
    /// were not encrypted are removed from the backup.
    pub fn backup(&self) -> Option<PathBuf> {
        self.shared.state().backup.clone()
    }

    pub fn get(&self) -> Arc<Settings> {
        self.shared.state().settings.clone()
    }

    /// Changes some of the settings. Values outside their limits are clamped.
    /// `change` must not use this `Preferences`, which is locked during the call.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) {
        let state = self.shared.state();
        let mut settings = Settings::clone(&state.settings);
        change(&mut settings);
        self.shared.replace(state, settings);
    }

    /// Notifies when the settings or the state of the file have changed.
    pub fn watch(&self) -> Watch {
        self.shared.changed.watch()
    }

    /// Writes all pending changes and returns the result.
    pub fn flush(&self) -> impl Future<Output = Result<()>> + Send + 'static {
        let shared = self.shared.clone();
        let (version, attempts) = {
            let mut state = shared.state();
            state.hurry = true;
            (state.version, state.attempts)
        };
        shared.wake.notify_one();
        async move {
            loop {
                let attempted = shared.attempted.listen();
                {
                    let state = shared.state();
                    if state.written >= version {
                        return Ok(());
                    }
                    if state.attempts > attempts
                        && state.attempted >= version
                        && let Some(problem) = &state.problem
                    {
                        return Err(problem.clone());
                    }
                }
                attempted.await;
            }
        }
    }
}

impl Drop for Preferences {
    fn drop(&mut self) {
        self.shared.state().closing = true;
        self.shared.wake.notify_one();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        self.shared.changed.close();
    }
}

fn failure(error: &io::Error) -> Error {
    Error::new(ErrorKind::Storage, error.to_string())
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // Ignores poisoning, because every change is made in a single step.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn replace(&self, mut state: MutexGuard<'_, State>, mut settings: Settings) {
        settings.tidy();
        if *state.settings == settings {
            return;
        }
        state.settings = Arc::new(settings);
        state.version += 1;
        drop(state);
        self.changed.notify();
        self.wake.notify_one();
    }

    /// Reads the file if that failed at startup, and writes changes to it.
    fn work(&self, mut file: SettingsFile) {
        let mut state = self.state();
        loop {
            let unread = state.unread.is_some();
            if state.version == state.written && (!unread || state.closing) {
                state.hurry = false;
                if state.closing {
                    return;
                }
                state = self.wait(state, None);
                continue;
            }
            let pause = if unread || state.problem.is_some() {
                RETRY
            } else {
                GATHER
            };
            let until = Instant::now() + pause;
            while !state.hurry && !state.closing && Instant::now() < until {
                state = self.wait(state, Some(until));
            }
            state.hurry = false;
            let last = state.closing;
            if unread {
                drop(state);
                let opened = file.open();
                state = self.state();
                match opened {
                    Ok(backup) => {
                        // So far, all changes were made to the defaults.
                        let settings = state.settings.rebase(&Settings::default(), &file.known);
                        state.settings = Arc::new(settings);
                        state.version += 1;
                        state.unread = None;
                        state.backup = backup;
                        self.changed.notify();
                    }
                    Err(error) => {
                        log::warn!("still cannot read the settings: {error}");
                        state.attempts += 1;
                        state.attempted = state.version;
                        state.problem = Some(failure(&error));
                        self.attempted.notify(usize::MAX);
                        if last {
                            return;
                        }
                        continue;
                    }
                }
            }
            let version = state.version;
            let settings = state.settings.clone();
            drop(state);

            let result = file.save(&settings);
            state = self.state();
            state.attempts += 1;
            state.attempted = version;
            state.problem = match result {
                Ok(backup) => {
                    state.written = version;
                    if backup.is_some() {
                        state.backup = backup;
                        self.changed.notify();
                    }
                    None
                }
                Err(error) => {
                    log::warn!("cannot write the settings: {error}");
                    Some(failure(&error))
                }
            };
            self.attempted.notify(usize::MAX);
            if last && state.problem.is_some() {
                return;
            }
        }
    }

    fn wait<'a>(
        &self,
        state: MutexGuard<'a, State>,
        until: Option<Instant>,
    ) -> MutexGuard<'a, State> {
        match until {
            None => self
                .wake
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner),
            Some(until) => {
                let time = until.saturating_duration_since(Instant::now());
                let woken = self.wake.wait_timeout(state, time);
                woken.unwrap_or_else(PoisonError::into_inner).0
            }
        }
    }
}

struct SettingsFile {
    path: PathBuf,
    /// The contents of the file, as far as they are known.
    known: Settings,
}

enum Found {
    Nothing,
    Intact(DocumentMut),
    Damaged { rest: DocumentMut, backup: PathBuf },
}

impl SettingsFile {
    /// Returns the path of the backup if the file was damaged.
    fn open(&mut self) -> io::Result<Option<PathBuf>> {
        // Writing is tried again with the next change.
        let warn = |error| log::warn!("cannot write the settings: {error}");
        match self.load()? {
            Found::Nothing => Ok(None),
            Found::Intact(mut document) => {
                self.known = Settings::read(document.as_table());
                match seal(document.as_table_mut()) {
                    Ok(false) => {}
                    Ok(true) => self.write(&document).unwrap_or_else(warn),
                    Err(error) => warn(error),
                }
                Ok(None)
            }
            Found::Damaged { mut rest, backup } => {
                self.known = Settings::read(rest.as_table());
                // Otherwise there would be another backup at every start.
                seal(rest.as_table_mut())
                    .and_then(|_| self.write(&rest))
                    .unwrap_or_else(warn);
                Ok(Some(backup))
            }
        }
    }

    /// The file may have been edited since it was last read, so it is read again
    /// and only receives the changes made here. Returns the path of the backup if
    /// the file is damaged.
    fn save(&mut self, settings: &Settings) -> io::Result<Option<PathBuf>> {
        let mut damaged = None;
        let mut document = match self.load()? {
            Found::Intact(document) => document,
            Found::Nothing => {
                self.known = Settings::default();
                let mut document = DocumentMut::new();
                document.decor_mut().set_prefix(HEADER);
                document
            }
            Found::Damaged { rest, backup } => {
                self.known = Settings::read(rest.as_table());
                damaged = Some(backup);
                rest
            }
        };
        settings.write(&self.known, document.as_table_mut());
        seal(document.as_table_mut())?;
        self.write(&document)?;
        self.known = settings.clone();
        Ok(damaged)
    }

    fn write(&self, document: &DocumentMut) -> io::Result<()> {
        replace(&self.path, document.to_string().as_bytes())
    }

    fn load(&self) -> io::Result<Found> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Found::Nothing),
            Err(error) => return Err(error),
        };
        if let Ok(text) = str::from_utf8(&bytes)
            && let Ok(document) = text.parse()
        {
            return Ok(Found::Intact(document));
        }
        let text = String::from_utf8_lossy(&bytes);
        let backup = backup_path(&self.path);
        let masked = mask(&text);
        // An exact copy, unless there are secrets to remove.
        let kept = if masked == text {
            &bytes
        } else {
            masked.as_bytes()
        };
        replace(&backup, kept)?;
        log::warn!("the settings file is damaged; a backup of it was saved");
        Ok(Found::Damaged {
            rest: repair(&text),
            backup,
        })
    }
}

/// Removes the lines that cannot be parsed, so that a mistake in one of them does
/// not affect all other settings.
fn repair(text: &str) -> DocumentMut {
    let mut lines: Vec<&str> = text.lines().collect();
    for _ in 0..REPAIRS {
        let error = match lines.join("\n").parse::<DocumentMut>() {
            Ok(document) => return document,
            Err(error) => error,
        };
        let Some(span) = error.span() else { break };
        let mut start = 0;
        let bad = lines.iter().position(|line| {
            start += line.len() + 1;
            span.start < start
        });
        let Some(bad) = bad.or(lines.len().checked_sub(1)) else {
            break;
        };
        // Without its header, a table would become part of the previous one.
        let count = if lines[bad].trim_start().starts_with('[') {
            let rest = &lines[bad + 1..];
            let next = rest
                .iter()
                .position(|line| line.trim_start().starts_with('['));
            1 + next.unwrap_or(rest.len())
        } else {
            1
        };
        lines.drain(bad..bad + count);
    }
    DocumentMut::new()
}

#[cfg(test)]
mod tests {
    use std::os::windows::fs::OpenOptionsExt;

    use futures_lite::future::block_on;
    use tempfile::TempDir;

    use super::*;
    use crate::settings::{Accent, Gains, Preset, Secret, Theme};

    fn dir_with(text: impl AsRef<[u8]>) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), text).unwrap();
        dir
    }

    fn text(dir: &TempDir) -> String {
        fs::read_to_string(dir.path().join(FILE)).unwrap()
    }

    /// Opens the file like a virus scanner: others can read but not replace it.
    fn hold(dir: &TempDir) -> fs::File {
        open_shared(dir, 1)
    }

    /// Opens the file so that nobody else can access it.
    fn seize(dir: &TempDir) -> fs::File {
        open_shared(dir, 0)
    }

    fn open_shared(dir: &TempDir, share: u32) -> fs::File {
        let mut options = fs::File::options();
        options.read(true).share_mode(share);
        options.open(dir.path().join(FILE)).unwrap()
    }

    fn backups(dir: &TempDir) -> Vec<PathBuf> {
        let files = fs::read_dir(dir.path()).unwrap();
        let paths = files.map(|file| file.unwrap().path());
        paths
            .filter(|path| path.to_str().unwrap().contains("broken"))
            .collect()
    }

    #[test]
    fn a_change_counts_at_once_and_is_there_next_time() {
        let dir = tempfile::tempdir().unwrap();
        // The directory does not have to exist.
        let inner = dir.path().join("not there yet");
        let preferences = Preferences::open(&inner);
        assert_eq!(*preferences.get(), Settings::default());
        preferences.update(|settings| {
            settings.appearance.theme = Theme::Dark;
        });
        let settings = preferences.get();
        assert_eq!(settings.appearance.theme, Theme::Dark);
        drop(preferences);
        assert_eq!(Preferences::open(&inner).get(), settings);
    }

    #[test]
    fn bad_values_have_their_default_and_unknown_ones_stay() {
        let dir = dir_with(
            "# mine\n\
             future = 1\n\
             [appearance]\n\
             theme = \"purple\" # hm\n\
             accent = \"blue\"\n\
             sparkle = true\n\
             [desktop_lyrics]\n\
             size = 500\n\
             outline = false\n\
             [equalizer]\n\
             gains = [1, 2, 3]\n\
             presets = [{ name = \"broken\" }, { name = \"flat\", gains = [0,0,0,0,0,0,0,0,0,0] }]\n\
             [later.on]\n\
             x = 1\n",
        );
        let before = text(&dir);
        let preferences = Preferences::open(dir.path());
        let settings = preferences.get();
        assert_eq!(settings.appearance.theme, Theme::System);
        assert_eq!(settings.appearance.accent, Accent::Blue);
        assert_eq!(settings.desktop_lyrics.size, 34);
        assert!(!settings.desktop_lyrics.outline);
        assert_eq!(settings.equalizer.gains.0, [0.0; 10]);
        assert_eq!(settings.equalizer.presets.len(), 1);
        assert_eq!(preferences.backup(), None);

        // Only the changed setting gets another value. Invalid ones stay as well,
        // because a newer version may have written them.
        preferences.update(|settings| settings.appearance.accent = Accent::Pink);
        block_on(preferences.flush()).unwrap();
        assert_eq!(text(&dir), before.replace("blue", "pink"));
        preferences.update(|settings| settings.appearance.theme = Theme::Light);
        preferences.update(|settings| settings.appearance.accent = Accent::Coral);
        block_on(preferences.flush()).unwrap();
        let expected = before
            .replace("purple", "light")
            .replace("accent = \"blue\"\n", "");
        assert_eq!(text(&dir), expected);
    }

    #[test]
    fn a_slip_costs_one_line_and_leaves_a_backup() {
        let broken = "[appearance]\n\
                      theme = dark\n\
                      accent = \"blue\"\n\
                      [desktop_lyrics\n\
                      shown = true\n\
                      [lyrics]\n\
                      size = \"large\"\n";
        let dir = dir_with(broken);
        let preferences = Preferences::open(dir.path());
        let settings = preferences.get();
        assert_eq!(settings.appearance.theme, Theme::System);
        assert_eq!(settings.appearance.accent, Accent::Blue);
        assert!(!settings.desktop_lyrics.shown);
        assert_ne!(settings.lyrics, Settings::default().lyrics);
        let backup = preferences.backup().unwrap();
        assert_eq!(fs::read_to_string(&backup).unwrap(), broken);

        drop(preferences);
        assert_eq!(Preferences::open(dir.path()).backup(), None);
        assert_eq!(backups(&dir), [backup]);
    }

    #[test]
    fn garbage_is_put_aside() {
        for garbage in [&[0u8; 4096][..], b"\xff\xfe\x00garbage\n\x01", b"][\n]["] {
            let dir = dir_with(garbage);
            let preferences = Preferences::open(dir.path());
            assert_eq!(*preferences.get(), Settings::default());
            assert_eq!(fs::read(preferences.backup().unwrap()).unwrap(), garbage);
            preferences.update(|settings| settings.remembered.volume = 30);
            drop(preferences);
            let preferences = Preferences::open(dir.path());
            assert_eq!(preferences.get().remembered.volume, 30);
            assert_eq!(preferences.backup(), None);
        }
    }

    #[test]
    fn what_could_not_be_written_is_written_later() {
        let dir = dir_with("[appearance]\ntheme = \"dark\"\n");
        let preferences = Preferences::open(dir.path());
        let reading = hold(&dir);
        preferences.update(|settings| settings.appearance.theme = Theme::Light);
        let error = block_on(preferences.flush()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Storage);
        assert!(text(&dir).contains("dark"));

        drop(reading);
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains("light"));
    }

    #[test]
    fn secrets_are_encrypted_and_can_be_typed_in() {
        let dir =
            dir_with("[signing]\ntoken = \"typed-in\" # mine\n[proxy]\npassword = \"typed-in\"\n");
        let preferences = Preferences::open(dir.path());
        assert!(!text(&dir).contains("typed-in"), "not encrypted at startup");
        assert!(text(&dir).contains("# mine"));
        let settings = preferences.get();
        assert_eq!(settings.signing.token.text(), Some("typed-in"));
        preferences.update(|settings| settings.proxy.password = Secret::new("chosen"));
        drop(preferences);
        assert!(!text(&dir).contains("chosen"));

        let settings = Preferences::open(dir.path()).get();
        assert_eq!(settings.signing.token.text(), Some("typed-in"));
        assert_eq!(settings.proxy.password.text(), Some("chosen"));
        let shown = format!("{settings:?}");
        assert!(!shown.contains("typed-in") && !shown.contains("chosen"));
    }

    #[test]
    fn a_secret_of_another_machine_has_to_be_entered_again() {
        let foreign = "token = { sealed = \"AAECAwQFBgc=\" }";
        let dir = dir_with(format!("[signing]\n{foreign}\n"));
        let preferences = Preferences::open(dir.path());
        let before = preferences.get();
        assert!(before.signing.token.is_unreadable());
        assert_eq!(before.signing.token.text(), None);
        // The secret stays, in case the file is moved back.
        preferences.update(|settings| settings.remembered.muted = true);
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains(foreign));

        preferences.update(|settings| settings.signing.token = Secret::new("new"));
        block_on(preferences.flush()).unwrap();
        assert!(!text(&dir).contains(foreign));
        assert_eq!(preferences.get().signing.token.text(), Some("new"));
        preferences.update(|settings| *settings = Settings::clone(&before));
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains(foreign));
    }

    fn preset(name: &str) -> Preset {
        Preset {
            name: name.into(),
            gains: Gains([1.0; 10]),
        }
    }

    fn presets(preferences: &Preferences) -> Vec<String> {
        let settings = preferences.get();
        let presets = settings.equalizer.presets.iter();
        presets.map(|preset| preset.name.to_string()).collect()
    }

    const FLAT: &str = "gains = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]";

    #[test]
    fn a_file_that_cannot_be_read_at_the_start_is_not_overwritten() {
        let dir = dir_with(format!(
            "[privacy]\nreport_plays = false\n\
             [appearance]\ntheme = \"dark\"\naccent = \"blue\"\n\
             [equalizer]\npresets = [{{ name = \"old\", {FLAT} }}]\n"
        ));
        let before = text(&dir);
        let seized = seize(&dir);
        let preferences = Preferences::open_with(dir.path(), Duration::ZERO);
        assert_eq!(preferences.unread().unwrap().kind, ErrorKind::Storage);
        let mut watch = preferences.watch();
        preferences.update(|settings| {
            settings.appearance.theme = Theme::Light;
            settings.equalizer.presets.push(preset("new"));
        });
        assert!(block_on(watch.changed()));
        assert!(block_on(preferences.flush()).is_err());
        drop(seized);
        assert_eq!(text(&dir), before);

        block_on(preferences.flush()).unwrap();
        assert!(block_on(watch.changed()));
        assert_eq!(preferences.unread(), None);
        let settings = preferences.get();
        assert!(!settings.privacy.report_plays);
        assert_eq!(settings.appearance.theme, Theme::Light);
        assert_eq!(settings.appearance.accent, Accent::Blue);
        assert_eq!(presets(&preferences), ["new", "old"]);
        drop(preferences);
        assert_eq!(Preferences::open(dir.path()).get(), settings);
    }

    #[test]
    fn entries_of_a_list_that_make_no_sense_stay() {
        let dir = dir_with(format!(
            "[[equalizer.presets]]\nname = \"loud\"\ngains = [99, 0, 0, 0, 0, 0, 0, 0, 0, 0]\n\
             [[equalizer.presets]]\nname = \"flat\"\n{FLAT}\n"
        ));
        let preferences = Preferences::open(dir.path());
        assert_eq!(presets(&preferences), ["flat"]);
        preferences.update(|settings| settings.equalizer.presets.push(preset("new")));
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains("loud") && text(&dir).contains("99"));

        // An entry that was added by hand in the meantime stays, and one that was
        // removed does not come back.
        let edited = text(&dir)
            .replace("\"loud\"", "\"louder\"")
            .replace("\"flat\"", "\"by hand\"");
        fs::write(dir.path().join(FILE), edited).unwrap();
        preferences.update(|settings| settings.equalizer.presets.retain(|one| &*one.name != "new"));
        drop(preferences);
        let preferences = Preferences::open(dir.path());
        assert_eq!(presets(&preferences), ["by hand"]);
        assert!(text(&dir).contains("louder"));
        preferences.update(|settings| settings.equalizer.presets.clear());
        drop(preferences);
        assert!(text(&dir).contains("louder") && !text(&dir).contains("by hand"));
    }

    #[test]
    fn a_file_that_is_damaged_while_running_is_told_about_without_its_secrets() {
        let dir = dir_with("[signing]\ntoken = \"typed-in\"\n");
        let preferences = Preferences::open(dir.path());
        let mut watch = preferences.watch();
        let sealed = text(&dir);
        let broken = format!(
            "{sealed}[proxy]\r\n'password' = \"typed-in\r\nmode = none\r\n[appearance\r\n\
             signing = {{ token = \"typed-in\" }}\r\nhost = \"example\"\r\n"
        );
        fs::write(dir.path().join(FILE), broken).unwrap();
        preferences.update(|settings| settings.remembered.muted = true);
        assert!(block_on(watch.changed()));
        block_on(preferences.flush()).unwrap();
        assert!(block_on(watch.changed()));
        let backup = fs::read_to_string(preferences.backup().unwrap()).unwrap();
        assert!(!backup.contains("typed-in"), "{backup}");
        assert!(backup.contains("sealed = ") && backup.contains("host = \"example\"\r\n"));
        assert_eq!(backup.lines().count(), sealed.lines().count() + 6);

        drop(preferences);
        let settings = Preferences::open(dir.path()).get();
        assert!(settings.remembered.muted);
        assert_eq!(settings.signing.token.text(), Some("typed-in"));
    }
}
