//! How this copy of the program was installed, according to Velopack's files,
//! and how a new version replaces it.
//!
//! Velopack keeps the program in `current`. `Update.exe` next to that folder
//! replaces its contents while no program in it is running.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process,
    sync::OnceLock,
};

use semver::Version;
use velopack::{
    UpdateManager, VelopackApp, constants,
    locator::{VelopackLocatorConfig, create_config_from_root_dir},
    sources::{NoneSource, UpdateSource},
};
use windows_registry::{CURRENT_USER, Key};

/// Registry key of the installed programs. The installer adds an entry named
/// after the package id.
const INSTALLED: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// File next to the packages with the version of the last attempted update.
const TRIED: &str = "lapis-tried";

/// Handles the calls from the installer and the updater, then exits: no window
/// may open, and none of the program's files may be touched. `forget` removes
/// what the program has registered with Windows before it is uninstalled.
pub fn answer_updater(forget: impl FnOnce()) {
    let mut args = std::env::args().skip(1);
    if args.next().is_some_and(|it| it.starts_with("--veloapp-")) {
        VelopackApp::build()
            .on_before_uninstall_fast_callback(|_| forget())
            .run();
        process::exit(0);
    }
}

/// A copy that updates itself. All others are updated by a package manager or by
/// the user.
pub struct Home {
    paths: VelopackLocatorConfig,
}

impl Home {
    /// The copy this process runs from.
    pub fn here() -> Option<&'static Self> {
        static HERE: OnceLock<Option<Home>> = OnceLock::new();
        let find = || Self::of(&std::env::current_exe().ok()?, CURRENT_USER);
        HERE.get_or_init(find).as_ref()
    }

    fn of(program: &Path, user: &Key) -> Option<Self> {
        let folder = program.parent()?;
        // Velopack's own lookup checks every `current` in the path, and creates
        // folders along the way.
        if !folder.file_name()?.eq_ignore_ascii_case("current") {
            return None;
        }
        let paths = create_config_from_root_dir(folder.parent()?);
        if !paths.UpdateExePath.is_file() || !paths.ManifestPath.is_file() {
            return None;
        }
        // The folder of an installed copy can be duplicated. The duplicate does
        // not count as installed: after an update, Windows would treat it as the
        // installed one.
        (paths.IsPortable || is_installed(&paths, user)).then_some(Self { paths })
    }

    /// The data directory of a portable copy. It is outside `current`, whose
    /// contents are replaced by every update.
    pub fn data(&self) -> Option<PathBuf> {
        let is_portable = self.paths.IsPortable;
        is_portable.then(|| self.paths.RootAppDir.join("data"))
    }

    pub(super) fn manager(
        &self,
        source: impl UpdateSource + 'static,
    ) -> Result<UpdateManager, velopack::Error> {
        UpdateManager::new(source, None, Some(self.paths.clone()))
    }

    /// Removes incomplete downloads. Velopack only does so before the next
    /// download.
    pub(super) fn sweep(&self) {
        let files = fs::read_dir(&self.paths.PackagesDir).into_iter().flatten();
        let paths = files.flatten().map(|file| file.path());
        for path in paths.filter(|path| path.extension().is_some_and(|it| it == "partial")) {
            if let Err(error) = fs::remove_file(path) {
                log::warn!("an incomplete download cannot be removed: {error}");
            }
        }
    }

    /// Removes downloaded previews that would be installed at the next start.
    pub(super) fn withdraw_previews(&self) -> Result<(), velopack::Error> {
        let manager = self.manager(NoneSource {})?;
        while let Some(next) = manager.get_update_pending_restart()
            && Version::parse(&next.Version).is_ok_and(|version| !version.pre.is_empty())
        {
            fs::remove_file(self.paths.PackagesDir.join(&next.FileName))?;
            log::info!("lapis {} will not be installed", next.Version);
        }
        Ok(())
    }

    /// Changes the working directory, which is usually the program folder. Every
    /// program started from here inherits it, and the folder cannot be replaced
    /// by an update while one of them uses it.
    pub fn step_out(&self) {
        let elsewhere = dirs::home_dir().ok_or(io::ErrorKind::NotFound.into());
        if let Err(error) = elsewhere.and_then(std::env::set_current_dir) {
            log::warn!("programs opened from lapis may block an update: {error}");
        }
    }

    /// Installs the downloaded version once this process has exited, and starts
    /// it with these arguments. If that fails, this version starts again.
    pub fn hand_over(
        &self,
        args: impl IntoIterator<Item: AsRef<OsStr>>,
    ) -> Result<(), velopack::Error> {
        let manager = self.manager(NoneSource {})?;
        let next = manager
            .get_update_pending_restart()
            .ok_or_else(|| velopack::Error::Other("no downloaded update found".into()))?;
        if let Err(error) = self.note_try(&next.Version) {
            log::warn!("a failed update will not be detected: {error}");
        }
        log::info!("updating to lapis {}", next.Version);
        manager.wait_exit_then_apply_updates(next, true, true, args)
    }

    /// The same for a version that was downloaded in an earlier run. Each
    /// version is only tried once automatically, because a failing update would
    /// otherwise slow down every start. Returns false if there is none. Call
    /// only while no other process uses the data: the updater ends all running
    /// instances.
    pub fn finish_update(&self) -> bool {
        match self.try_finish() {
            Ok(is_leaving) => is_leaving,
            Err(error) => {
                log::error!("the new version cannot be installed: {error}");
                false
            }
        }
    }

    fn try_finish(&self) -> Result<bool, velopack::Error> {
        let manager = self.manager(NoneSource {})?;
        let Some(next) = manager.get_update_pending_restart() else {
            return Ok(false);
        };
        if self.tried().as_deref() == Some(&next.Version) {
            return Ok(false);
        }
        // Without this record a failing update would be retried forever.
        self.note_try(&next.Version)?;
        self.hand_over(std::env::args_os().skip(1))?;
        Ok(true)
    }

    /// Whether this version was started again because the update failed.
    pub fn has_failed(&self) -> bool {
        std::env::var_os(constants::HOOK_ENV_RESTART).is_some()
            && self.tried().is_some_and(|tried| is_newer(&tried))
    }

    fn tried(&self) -> Option<String> {
        fs::read_to_string(self.paths.PackagesDir.join(TRIED)).ok()
    }

    fn note_try(&self, version: &str) -> io::Result<()> {
        fs::create_dir_all(&self.paths.PackagesDir)?;
        fs::write(self.paths.PackagesDir.join(TRIED), version)
    }
}

pub(super) fn current() -> Version {
    let version = Version::parse(env!("CARGO_PKG_VERSION"));
    version.expect("cargo only accepts valid versions")
}

/// Whether the program was built without a version, which only packaging sets.
pub fn is_from_source() -> bool {
    current() == Version::new(0, 0, 0)
}

fn is_newer(version: &str) -> bool {
    Version::parse(version).is_ok_and(|version| version > current())
}

fn is_installed(paths: &VelopackLocatorConfig, user: &Key) -> bool {
    let is_here = || {
        let id = paths.load_manifest().ok()?.id;
        let entry = user.open(format!(r"{INSTALLED}\{id}")).ok()?;
        let noted = fs::canonicalize(entry.get_string("InstallLocation").ok()?).ok()?;
        Some(noted == fs::canonicalize(&paths.RootAppDir).ok()?)
    };
    is_here().unwrap_or(false)
}

#[cfg(test)]
impl Home {
    pub(super) fn portable(root: &Path) -> io::Result<Self> {
        tests::lay_out(root)?;
        fs::write(root.join(".portable"), "")?;
        Ok(Self {
            paths: create_config_from_root_dir(root),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outcome = Result<(), Box<dyn std::error::Error>>;

    const MANIFEST: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2010/07/nuspec.xsd"><metadata>
<id>Test.Lapis</id><title>lapis</title><description>lapis</description><authors>test</authors>
<version>0.0.1</version><channel>win</channel><mainExe>lapis.exe</mainExe>
</metadata></package>"#;

    /// Creates the files of a package, and returns the path of the program.
    pub(super) fn lay_out(root: &Path) -> io::Result<PathBuf> {
        let current = root.join("current");
        fs::create_dir_all(&current)?;
        fs::write(root.join("Update.exe"), "")?;
        fs::write(current.join("sq.version"), MANIFEST)?;
        Ok(current.join("lapis.exe"))
    }

    #[test]
    fn only_what_velopack_has_put_there_updates_itself() -> Outcome {
        let path = format!(r"Software\lapis-test-setup-{}", process::id());
        let user = CURRENT_USER.create(&path)?;
        let dir = tempfile::tempdir()?;

        // A package manager may use the same folder name, but nothing else.
        let plain = dir.path().join(r"scoop\current\lapis.exe");
        assert!(Home::of(&plain, &user).is_none());

        let program = lay_out(&dir.path().join("installed"))?;
        assert!(Home::of(&program, &user).is_none(), "not registered");
        let entry = user.create(format!(r"{INSTALLED}\Test.Lapis"))?;
        let place = dir.path().join("INSTALLED");
        entry.set_string("InstallLocation", place.to_string_lossy())?;
        let installed = Home::of(&program, &user).ok_or("not recognized as installed")?;
        assert_eq!(installed.data(), None);
        let copy = lay_out(&dir.path().join("copy"))?;
        assert!(Home::of(&copy, &user).is_none(), "only a duplicate");

        let program = lay_out(&dir.path().join("portable"))?;
        fs::write(dir.path().join(r"portable\.portable"), "")?;
        let portable = Home::of(&program, &user).ok_or("not recognized as portable")?;
        assert_eq!(portable.data(), Some(dir.path().join(r"portable\data")));
        fs::remove_file(dir.path().join(r"portable\Update.exe"))?;
        assert!(Home::of(&program, &user).is_none(), "no updater");
        CURRENT_USER.remove_tree(&path)?;
        Ok(())
    }
}
