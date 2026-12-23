//! How this copy of the program came to be where it is, as Velopack has noted
//! it down, and what that has to do when a new version takes its place.
//!
//! Velopack keeps the program in `current` and beside it `Update.exe`, which
//! puts another version there while nothing of it runs.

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

/// What the installer has told the system, by the id of the package.
const INSTALLED: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
/// Which version was to take over the last time, beside the packages.
const TRIED: &str = "lapis-tried";

/// Does what the installer and the updater start the program for, and ends it
/// then: it is not to be seen, and none of its files are to be touched.
/// `forget` removes what the system knows of it before it is uninstalled.
pub fn answer_updater(forget: impl FnOnce()) {
    let mut args = std::env::args().skip(1);
    if args.next().is_some_and(|it| it.starts_with("--veloapp-")) {
        VelopackApp::build()
            .on_before_uninstall_fast_callback(|_| forget())
            .run();
        process::exit(0);
    }
}

/// A copy that updates itself. All others are looked after by whoever has put
/// them where they are: a package manager, or the user.
pub struct Home {
    paths: VelopackLocatorConfig,
}

impl Home {
    /// The one of this process.
    pub fn here() -> Option<&'static Self> {
        static HERE: OnceLock<Option<Home>> = OnceLock::new();
        let find = || Self::of(&std::env::current_exe().ok()?, CURRENT_USER);
        HERE.get_or_init(find).as_ref()
    }

    fn of(program: &Path, user: &Key) -> Option<Self> {
        let folder = program.parent()?;
        // Velopack's own search looks at every `current` in the path, and makes
        // folders on the way.
        if !folder.file_name()?.eq_ignore_ascii_case("current") {
            return None;
        }
        let paths = create_config_from_root_dir(folder.parent()?);
        if !paths.UpdateExePath.is_file() || !paths.ManifestPath.is_file() {
            return None;
        }
        // The folder of an installed one can be copied. The copy is none: its
        // updates would have the system take it for the installed one.
        (paths.IsPortable || is_installed(&paths, user)).then_some(Self { paths })
    }

    /// Where a portable one keeps everything. What is in `current` would be
    /// gone with the next version.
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

    /// Removes what is left of files that did not come to their end. Velopack
    /// only does so before it loads the next one.
    pub(super) fn sweep(&self) {
        let files = fs::read_dir(&self.paths.PackagesDir).into_iter().flatten();
        let paths = files.flatten().map(|file| file.path());
        for path in paths.filter(|path| path.extension().is_some_and(|it| it == "partial")) {
            if let Err(error) = fs::remove_file(path) {
                log::warn!("a part of a new version stays: {error}");
            }
        }
    }

    /// Forgets the previews that were loaded and wait to take over: they would at
    /// the next start.
    pub(super) fn withdraw_previews(&self) -> Result<(), velopack::Error> {
        let manager = self.manager(NoneSource {})?;
        while let Some(next) = manager.get_update_pending_restart()
            && Version::parse(&next.Version).is_ok_and(|version| !version.pre.is_empty())
        {
            fs::remove_file(self.paths.PackagesDir.join(&next.FileName))?;
            log::info!("lapis {} is not to take over any more", next.Version);
        }
        Ok(())
    }

    /// Leaves the folder of the program, which it is usually started in. It is
    /// passed on to every program that is started from here, and as long as one
    /// of them is in it no other version can take its place.
    pub fn step_out(&self) {
        let elsewhere = dirs::home_dir().ok_or(io::ErrorKind::NotFound.into());
        if let Err(error) = elsewhere.and_then(std::env::set_current_dir) {
            log::warn!("programs that are opened may be in the way of an update: {error}");
        }
    }

    /// Has the version that was loaded take over once this process is gone, and
    /// start with these arguments. If that cannot be, this one starts again.
    pub fn hand_over(
        &self,
        args: impl IntoIterator<Item: AsRef<OsStr>>,
    ) -> Result<(), velopack::Error> {
        let manager = self.manager(NoneSource {})?;
        let next = manager
            .get_update_pending_restart()
            .ok_or_else(|| velopack::Error::Other("there is no other version".into()))?;
        if let Err(error) = self.note_try(&next.Version) {
            log::warn!("an update that fails will not be noticed: {error}");
        }
        log::info!("lapis {} takes over", next.Version);
        manager.wait_exit_then_apply_updates(next, true, true, args)
    }

    /// The same for a version that was loaded in an earlier run. Each is tried
    /// once without being asked for: one that fails takes its time, and would
    /// do so at every start. False if there is none. Only while no other
    /// process works with the data: the updater ends all that run.
    pub fn finish_update(&self) -> bool {
        match self.try_finish() {
            Ok(is_leaving) => is_leaving,
            Err(error) => {
                log::error!("the new version does not take over: {error}");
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
        // Without the note it could go on forever.
        self.note_try(&next.Version)?;
        self.hand_over(std::env::args_os().skip(1))?;
        Ok(true)
    }

    /// Whether this version was started again because the new one could not
    /// take over.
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

/// The version of this program.
pub(super) fn current() -> Version {
    let version = Version::parse(env!("CARGO_PKG_VERSION"));
    version.expect("cargo takes no other")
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

    /// Puts down what the packages have, and gives the path of the program.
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

        // As a package manager has it: the same name for a folder, but no more.
        let plain = dir.path().join(r"scoop\current\lapis.exe");
        assert!(Home::of(&plain, &user).is_none());

        let program = lay_out(&dir.path().join("installed"))?;
        assert!(Home::of(&program, &user).is_none(), "nobody installed it");
        let entry = user.create(format!(r"{INSTALLED}\Test.Lapis"))?;
        let place = dir.path().join("INSTALLED");
        entry.set_string("InstallLocation", place.to_string_lossy())?;
        let installed = Home::of(&program, &user).ok_or("it is installed")?;
        assert_eq!(installed.data(), None);
        let copy = lay_out(&dir.path().join("copy"))?;
        assert!(Home::of(&copy, &user).is_none(), "another one is installed");

        let program = lay_out(&dir.path().join("portable"))?;
        fs::write(dir.path().join(r"portable\.portable"), "")?;
        let portable = Home::of(&program, &user).ok_or("it is portable")?;
        assert_eq!(portable.data(), Some(dir.path().join(r"portable\data")));
        fs::remove_file(dir.path().join(r"portable\Update.exe"))?;
        assert!(Home::of(&program, &user).is_none(), "nothing can update it");
        CURRENT_USER.remove_tree(&path)?;
        Ok(())
    }
}
