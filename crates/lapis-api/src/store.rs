//! What is kept between two runs, in files only this Windows user can read.

use std::{
    fs, io,
    io::Write,
    path::{Path, PathBuf},
    ptr,
    sync::{Mutex, PoisonError},
};

use lapis_device::Identity;
use lapis_model::Account;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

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

/// A file that cannot be opened by this user, or makes no sense, counts as
/// none. One that cannot be read for another reason is an error, so that it is
/// not overwritten.
pub fn read<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let sealed = match fs::read(path) {
        Ok(sealed) => sealed,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let value = unprotect(&sealed)
        .ok()
        .and_then(|plain| serde_json::from_slice(&plain).ok());
    if value.is_none() {
        let name = path.file_name().unwrap_or_default().display();
        log::warn!("{name} is unreadable; starting without it");
    }
    Ok(value)
}

pub fn write(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let sealed = protect(&serde_json::to_vec(value)?)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Renaming replaces the old file in one step; whatever happens before that
    // leaves it as it was.
    let temporary = path.with_extension("tmp");
    let mut file = fs::File::create(&temporary)?;
    file.write_all(&sealed)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)
}

fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(plain)?;
    let mut output = EMPTY;
    // SAFETY: `input` points at `plain` for the whole call and is only read;
    // the optional pointers may be null; `output` receives an allocation that
    // `take` copies and frees.
    unsafe {
        let ok = CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        take(ok, output)
    }
}

fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(sealed)?;
    let mut output = EMPTY;
    // SAFETY: as in `protect`.
    unsafe {
        let ok = CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        );
        take(ok, output)
    }
}

const EMPTY: CRYPT_INTEGER_BLOB = CRYPT_INTEGER_BLOB {
    cbData: 0,
    pbData: ptr::null_mut(),
};

fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    Ok(CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(data.len()).map_err(io::Error::other)?,
        pbData: data.as_ptr().cast_mut(),
    })
}

/// # Safety
///
/// `ok` and `output` must come from the same successful or failed call of one of
/// the two functions above.
unsafe fn take(ok: i32, output: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: on success the system allocated `cbData` bytes at `pbData`, and
    // they are ours to free.
    unsafe {
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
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
    }
}
