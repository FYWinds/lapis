//! The settings while the program runs, and the file they are kept in.

use std::{
    fs, io,
    path::{Path, PathBuf},
    str,
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use event_listener::Event;
use lapis_model::{Error, ErrorKind, Result};
use toml_edit::DocumentMut;

use crate::{Settings, files, settings::seal};

const FILE: &str = "settings.toml";
const HEADER: &str = "# The settings of lapis. What is not in here has its default.\n\n";

/// How long changes are gathered before they are written together.
const GATHER: Duration = Duration::from_millis(500);
/// How long to wait after the file could not be written. Virus scanners hold on
/// to files that are new.
const RETRY: Duration = Duration::from_secs(5);
/// Lines that are taken out of a damaged file before giving up on it.
const REPAIRS: usize = 50;

/// Holds the settings. A change counts at once; it gets into the file a little
/// later, together with others, at the latest when this is dropped.
pub struct Preferences {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
    backup: Option<PathBuf>,
}

struct Shared {
    state: Mutex<State>,
    /// For the thread that writes.
    wake: Condvar,
    changed: Event,
    /// An attempt to write is over.
    attempted: Event,
}

struct State {
    settings: Arc<Settings>,
    /// Counts the changes.
    version: u64,
    /// The version that is in the file.
    written: u64,
    /// The version of the last attempt to write, how many there were, and what
    /// was wrong.
    attempted: u64,
    attempts: u64,
    problem: Option<Error>,
    hurry: bool,
    closing: bool,
}

impl Preferences {
    /// Reads `settings.toml` in `dir`, which need not exist. Always gives
    /// something to work with. The only call here that waits for the disk.
    pub fn open(dir: impl AsRef<Path>) -> Self {
        let mut file = SettingsFile {
            path: dir.as_ref().join(FILE),
            known: Settings::default(),
        };
        let backup = file.open().unwrap_or_else(|error| {
            // It is read again before anything is written to it.
            log::warn!("cannot read the settings: {error}");
            None
        });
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
            }),
            wake: Condvar::new(),
            changed: Event::new(),
            attempted: Event::new(),
        });
        let writer = thread::Builder::new()
            .name("lapis settings".into())
            .spawn({
                let shared = shared.clone();
                move || shared.write_changes(file)
            })
            .expect("a thread");
        Self {
            shared,
            writer: Some(writer),
            backup,
        }
    }

    /// Where the file was put if it was damaged. As much of it as could be
    /// understood is in use.
    pub fn backup(&self) -> Option<&Path> {
        self.backup.as_deref()
    }

    pub fn get(&self) -> Arc<Settings> {
        self.shared.state().settings.clone()
    }

    /// Changes some of the settings. Values outside their limits are brought
    /// back within. `change` must not use the `Preferences` itself: they are
    /// locked meanwhile.
    pub fn update(&self, change: impl FnOnce(&mut Settings)) {
        let state = self.shared.state();
        let mut settings = Settings::clone(&state.settings);
        change(&mut settings);
        self.replace(state, settings);
    }

    /// Takes all settings from somewhere else, like the ones from before a
    /// change that is undone.
    pub fn set(&self, settings: Settings) {
        self.replace(self.shared.state(), settings);
    }

    fn replace(&self, mut state: MutexGuard<'_, State>, mut settings: Settings) {
        settings.tidy();
        if *state.settings == settings {
            return;
        }
        state.settings = Arc::new(settings);
        state.version += 1;
        drop(state);
        self.shared.changed.notify(usize::MAX);
        self.shared.wake.notify_one();
    }

    pub fn watch(&self) -> Watch {
        Watch {
            seen: self.shared.state().version,
            shared: self.shared.clone(),
        }
    }

    /// Writes what is not in the file yet and tells how that went.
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
        self.shared.changed.notify(usize::MAX);
    }
}

/// Tells when the settings are other ones.
pub struct Watch {
    shared: Arc<Shared>,
    seen: u64,
}

impl Watch {
    /// Waits for a change since the last call. Several changes may be told as
    /// one. False when the [`Preferences`] are gone. Can be awaited on any
    /// executor.
    pub async fn changed(&mut self) -> bool {
        loop {
            let changed = self.shared.changed.listen();
            {
                let state = self.shared.state();
                if state.version != self.seen {
                    self.seen = state.version;
                    return true;
                }
                if state.closing {
                    return false;
                }
            }
            changed.await;
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        // Every change of it is done in one step.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_changes(&self, mut file: SettingsFile) {
        let mut state = self.state();
        loop {
            if state.version == state.written {
                state.hurry = false;
                if state.closing {
                    return;
                }
                state = self.wait(state, None);
                continue;
            }
            let pause = if state.problem.is_some() {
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
            let version = state.version;
            let settings = state.settings.clone();
            drop(state);

            let result = file.save(&settings);
            state = self.state();
            state.attempts += 1;
            state.attempted = version;
            state.problem = match result {
                Ok(()) => {
                    state.written = version;
                    None
                }
                Err(error) => {
                    log::warn!("cannot write the settings: {error}");
                    Some(Error::new(ErrorKind::Storage, error.to_string()))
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
    /// What it says, as far as we know.
    known: Settings,
}

enum Found {
    Nothing,
    Intact(DocumentMut),
    Damaged { rest: DocumentMut, backup: PathBuf },
}

impl SettingsFile {
    /// Returns where the file was put if it was damaged.
    fn open(&mut self) -> io::Result<Option<PathBuf>> {
        // It is tried again with the next change.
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
                // Or there would be another backup at every start.
                seal(rest.as_table_mut())
                    .and_then(|_| self.write(&rest))
                    .unwrap_or_else(warn);
                Ok(Some(backup))
            }
        }
    }

    /// Somebody may have edited the file since it was read, so it is read again
    /// and only gets what changed here.
    fn save(&mut self, settings: &Settings) -> io::Result<()> {
        let mut document = match self.load()? {
            Found::Intact(document) => document,
            Found::Nothing => {
                self.known = Settings::default();
                let mut document = DocumentMut::new();
                document.decor_mut().set_prefix(HEADER);
                document
            }
            Found::Damaged { rest, .. } => {
                self.known = Settings::read(rest.as_table());
                rest
            }
        };
        settings.write(&self.known, document.as_table_mut());
        seal(document.as_table_mut())?;
        self.write(&document)?;
        self.known = settings.clone();
        Ok(())
    }

    fn write(&self, document: &DocumentMut) -> io::Result<()> {
        files::replace(&self.path, document.to_string().as_bytes())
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
        let backup = files::backup_of(&self.path);
        fs::copy(&self.path, &backup)?;
        log::warn!("the settings are damaged; the file is kept beside the new one");
        Ok(Found::Damaged {
            rest: repair(&String::from_utf8_lossy(&bytes)),
            backup,
        })
    }
}

/// What is left without the lines that cannot be understood. A slip in one of
/// them should not cost all the others.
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
        // Without its name a table would run into the one before it.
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
    use futures_lite::future::{block_on, poll_once};
    use tempfile::TempDir;

    use super::*;
    use crate::settings::{Accent, Action, Reach, Secret, Theme};

    fn dir_with(text: impl AsRef<[u8]>) -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(FILE), text).unwrap();
        dir
    }

    fn text(dir: &TempDir) -> String {
        fs::read_to_string(dir.path().join(FILE)).unwrap()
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
        // It does not have to exist.
        let inner = dir.path().join("not there yet");
        let preferences = Preferences::open(&inner);
        assert_eq!(*preferences.get(), Settings::default());
        preferences.update(|settings| {
            settings.appearance.theme = Theme::Dark;
            settings.sound.normalize = false;
            settings.equalizer.gains.0[0] = 0.1;
        });
        assert_eq!(preferences.get().appearance.theme, Theme::Dark);
        let settings = preferences.get();
        drop(preferences);
        assert_eq!(Preferences::open(&inner).get(), settings);
        let text = fs::read_to_string(inner.join(FILE)).unwrap();
        assert!(text.contains("theme = \"dark\"") && text.contains("[0.1, 0.0,"));
        assert!(!text.contains("accent"), "defaults are not written: {text}");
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

        // Nothing but what changes gets another value, not even the bad ones: a
        // newer version may have written them.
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
        let backup = preferences.backup().unwrap().to_owned();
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
    fn a_file_from_an_editor_that_marks_it_is_not_damaged() {
        let dir = dir_with("\u{feff}[appearance]\r\ntheme = \"dark\"\r\n");
        let preferences = Preferences::open(dir.path());
        assert_eq!(preferences.backup(), None);
        assert_eq!(preferences.get().appearance.theme, Theme::Dark);
    }

    #[test]
    fn an_interrupted_write_loses_nothing() {
        let dir = dir_with("[appearance]\ntheme = \"dark\"\n");
        let temporary = dir.path().join("settings.toml.tmp");
        fs::write(&temporary, "[appearance]\nthe").unwrap();
        let preferences = Preferences::open(dir.path());
        assert_eq!(preferences.get().appearance.theme, Theme::Dark);

        // The new file cannot even be begun.
        fs::remove_file(&temporary).unwrap();
        fs::create_dir(&temporary).unwrap();
        preferences.update(|settings| settings.appearance.theme = Theme::Light);
        let error = block_on(preferences.flush()).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Storage);
        assert!(text(&dir).contains("dark"));

        fs::remove_dir(&temporary).unwrap();
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains("light"));
    }

    #[test]
    fn edits_by_hand_survive_a_running_program() {
        let dir = dir_with("[appearance]\ntheme = \"dark\"\n");
        let preferences = Preferences::open(dir.path());
        fs::write(
            dir.path().join(FILE),
            "[appearance]\ntheme = \"light\" # better\n",
        )
        .unwrap();
        preferences.update(|settings| settings.remembered.muted = true);
        drop(preferences);
        let settings = Preferences::open(dir.path()).get();
        assert!(settings.remembered.muted);
        assert_eq!(settings.appearance.theme, Theme::Light);
        assert!(text(&dir).contains("# better"));
    }

    #[test]
    fn many_changes_are_told_and_written_together() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::open(dir.path());
        let mut watch = preferences.watch();
        assert_eq!(block_on(poll_once(watch.changed())), None);
        for volume in 0..100 {
            preferences.update(|settings| settings.remembered.volume = volume);
        }
        assert!(block_on(watch.changed()));
        assert_eq!(block_on(poll_once(watch.changed())), None);
        preferences.update(|settings| settings.remembered.volume = 99);
        assert_eq!(
            block_on(poll_once(watch.changed())),
            None,
            "it was that already"
        );
        block_on(preferences.flush()).unwrap();
        assert!(preferences.shared.state().attempts <= 2);
        drop(preferences);
        assert!(!block_on(watch.changed()));
    }

    #[test]
    fn values_from_the_program_are_kept_within_limits() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::open(dir.path());
        preferences.update(|settings| {
            settings.crossfade.seconds = 200;
            settings.remembered.podcast_speed = f32::NAN;
            settings.equalizer.gains.0 = [-50.0; 10];
        });
        let settings = preferences.get();
        assert_eq!(settings.crossfade.seconds, 12);
        assert_eq!(settings.remembered.podcast_speed, 1.0);
        assert_eq!(settings.equalizer.gains.0, [-12.0; 10]);
    }

    #[test]
    fn secrets_are_encrypted_and_can_be_typed_in() {
        let dir =
            dir_with("[signing]\ntoken = \"typed-in\" # mine\n[proxy]\npassword = \"typed-in\"\n");
        let preferences = Preferences::open(dir.path());
        assert!(!text(&dir).contains("typed-in"), "at once");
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
        // It stays, in case the file goes back.
        preferences.update(|settings| settings.remembered.muted = true);
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains(foreign));

        preferences.update(|settings| settings.signing.token = Secret::new("new"));
        block_on(preferences.flush()).unwrap();
        assert!(!text(&dir).contains(foreign));
        assert_eq!(preferences.get().signing.token.text(), Some("new"));
        preferences.set(Settings::clone(&before));
        block_on(preferences.flush()).unwrap();
        assert!(text(&dir).contains(foreign));
        preferences.update(|settings| settings.signing.token = Secret::default());
        block_on(preferences.flush()).unwrap();
        assert!(!text(&dir).contains("token"));
    }

    #[test]
    fn a_reset_keeps_what_cannot_be_guessed_back() {
        let dir = tempfile::tempdir().unwrap();
        let preferences = Preferences::open(dir.path());
        preferences.update(|settings| {
            settings.appearance.theme = Theme::Dark;
            settings.signing.token = Secret::new("made-up");
            settings.remembered.volume = 10;
            settings.library.folders.push(r"D:\Music".into());
            let shortcut = "Ctrl+J".parse().ok();
            settings
                .shortcuts
                .set(Action::Like, Reach::App, shortcut)
                .unwrap();
        });
        let before = preferences.get();
        assert!(!format!("{before:?}").contains("made-up"));
        preferences.update(Settings::reset);
        let after = preferences.get();
        assert_eq!(after.appearance, Settings::default().appearance);
        assert_eq!(after.shortcuts, Settings::default().shortcuts);
        assert_eq!(after.signing, before.signing);
        assert_eq!(after.remembered, before.remembered);
        assert_eq!(after.library, before.library);

        // Undone.
        preferences.set(Settings::clone(&before));
        assert_eq!(preferences.get(), before);
    }
}
