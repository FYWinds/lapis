//! What is kept between two runs, in files only this Windows user can read.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use lapis_device::Identity;
use lapis_disk::{Protected, put_aside, read_protected, write_protected};
use lapis_model::Account;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{cookies::Jar, version::Version};

const SESSION: &str = "session.dat";
const DEVICE: &str = "device.dat";

/// The identity kept in `dir`; the first time, or when the file is unreadable,
/// the one `make` returns, which is kept from then on.
pub fn saved_identity(dir: &Path, make: impl FnOnce() -> Identity) -> io::Result<Identity> {
    let path = dir.join(DEVICE);
    if let Some(identity) = read(&path)? {
        return Ok(identity);
    }
    let identity = make();
    write(&path, &identity)?;
    Ok(identity)
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    /// The device all of this was handed out to.
    pub device_id: String,
    pub cookies: Jar,
    pub account: Option<Account>,
    /// What the sign service last said to be.
    pub version: Option<Version>,
    pub key: Option<SavedKey>,
}

/// Key material of the sign service, good for one device and one version.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedKey {
    pub appver: String,
    pub blob: String,
}

pub struct Store {
    path: PathBuf,
    /// Keeps an older state from overtaking a newer one on its way to the disk.
    writing: Mutex<()>,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(SESSION),
            writing: Mutex::new(()),
        }
    }

    pub fn load(&self) -> io::Result<Saved> {
        Ok(read(&self.path)?.unwrap_or_default())
    }

    /// Writes what `snapshot` returns once it is this call's turn.
    pub fn save(&self, snapshot: impl FnOnce() -> Saved) -> io::Result<()> {
        let _turn = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        write(&self.path, &snapshot())
    }
}

/// A file that makes no sense counts as none, and is put aside: it may be good
/// again once Windows has its keys back. One that cannot be read is an error,
/// so that it is not overwritten.
pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let value = match read_protected(path)? {
        Protected::Missing => return Ok(None),
        Protected::Open(plain) => serde_json::from_slice(&plain).ok(),
        Protected::Unreadable => None,
    };
    if value.is_none() {
        put_aside(path)?;
        let name = path.file_name().unwrap_or_default().display();
        log::warn!("{name} is unreadable and was put aside; starting without it");
    }
    Ok(value)
}

pub fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    write_protected(path, &serde_json::to_vec(value)?)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_session_survives_and_is_not_readable() {
        let dir = tempfile::tempdir().expect("a directory");
        let store = Store::new(&dir.path().join("not there yet"));
        for value in ["first-secret", "second-secret"] {
            store
                .save(|| {
                    let mut saved = Saved::default();
                    saved
                        .cookies
                        .absorb([format!("MUSIC_U={value}").as_str()], 0);
                    saved
                })
                .expect("saved");
        }

        let mut line = String::new();
        let saved = store.load().expect("loaded");
        saved.cookies.write("/", 0, &mut line);
        assert_eq!(line, "; MUSIC_U=second-secret");

        let raw = fs::read(&store.path).expect("the file");
        assert!(!raw.windows(6).any(|part| part == b"secret"));
    }

    #[test]
    fn an_identity_is_made_once() {
        let dir = tempfile::tempdir().expect("a directory");
        let first = saved_identity(dir.path(), Identity::random).expect("saved");
        let again = saved_identity(dir.path(), Identity::random).expect("loaded");
        assert!(first == again);

        let raw = fs::read(dir.path().join(DEVICE)).expect("the file");
        let id = first.device_id.as_bytes();
        assert!(!raw.windows(id.len()).any(|part| part == id));
    }

    #[test]
    fn a_damaged_file_counts_as_none() {
        let dir = tempfile::tempdir().expect("a directory");
        let store = Store::new(dir.path());
        fs::write(&store.path, b"garbage").expect("written");
        assert!(store.load().expect("loaded").account.is_none());
        store.save(Saved::default).expect("saved");
        // It is still there.
        let files = fs::read_dir(dir.path()).expect("a directory").flatten();
        let mut contents = files.map(|file| fs::read(file.path()).expect("a file"));
        assert!(contents.any(|content| content == b"garbage"));
    }
}
