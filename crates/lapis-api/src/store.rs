//! Data saved between runs, in files that only this Windows user can read.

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
const RANDOM_DEVICE: &str = "device-random.dat";

/// Loads one of the two identities in `dir`, each of which has its own file. If
/// the file is missing or unreadable, `machine` creates the identity of this
/// machine; the other identity is random. Once saved, they stay the same.
pub fn identity(dir: &Path, random: bool, machine: fn() -> Identity) -> io::Result<Identity> {
    let (name, make) = if random {
        (RANDOM_DEVICE, Identity::random as fn() -> Identity)
    } else {
        (DEVICE, machine)
    };
    let path = dir.join(name);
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
    /// The device this data was issued to.
    pub device_id: String,
    pub cookies: Jar,
    pub account: Option<Account>,
    /// The client version last reported by the signing service.
    pub version: Option<Version>,
    pub key: Option<SavedKey>,
}

impl Saved {
    /// The state of a device on which nobody has signed in yet.
    pub fn of_device(device_id: String, version: Option<Version>) -> Self {
        Self {
            device_id,
            version,
            ..Self::default()
        }
    }
}

/// Key material of the signing service, valid for one device and one version.
#[derive(Clone, Serialize, Deserialize)]
pub struct SavedKey {
    pub appver: String,
    pub blob: String,
}

pub struct Store {
    path: PathBuf,
    /// Prevents an older state from being written after a newer one.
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

    /// Waits for other writes, then calls `snapshot` and writes the result.
    pub fn save(&self, snapshot: impl FnOnce() -> Saved) -> io::Result<()> {
        let _turn = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        write(&self.path, &snapshot())
    }
}

/// Reads a protected file. If its content is invalid, it is treated as missing
/// and set aside, because it may become readable again once Windows has its
/// keys back. If the file cannot be read, this fails so that it is not
/// overwritten.
pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let value = match read_protected(path)? {
        Protected::Missing => return Ok(None),
        Protected::Open(plain) => serde_json::from_slice(&plain).ok(),
        Protected::Unreadable => None,
    };
    if value.is_none() {
        put_aside(path)?;
        let name = path.file_name().unwrap_or_default().display();
        log::warn!("{name} is unreadable and was set aside; starting without it");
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
    fn a_damaged_file_counts_as_none() {
        let dir = tempfile::tempdir().expect("a directory");
        let store = Store::new(dir.path());
        fs::write(&store.path, b"garbage").expect("written");
        assert!(store.load().expect("loaded").account.is_none());
        store.save(Saved::default).expect("saved");
        // The damaged file still exists.
        let files = fs::read_dir(dir.path()).expect("a directory").flatten();
        let mut contents = files.map(|file| fs::read(file.path()).expect("a file"));
        assert!(contents.any(|content| content == b"garbage"));
    }
}
