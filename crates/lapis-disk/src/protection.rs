use std::{fs, io, path::Path, ptr, slice};

use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

/// The result of reading a file written by [`write_protected`].
#[derive(Clone, PartialEq, Eq)]
pub enum Protected {
    /// The file does not exist.
    Missing,
    Open(Vec<u8>),
    /// The file is damaged, or was encrypted by another user or on another
    /// machine. It may still be readable there, so call
    /// [`put_aside`](crate::put_aside) before writing a new one.
    Unreadable,
}

/// Reads and decrypts a file. An error means that the file could not be read this
/// time, and must not be treated like [`Protected::Missing`].
pub fn read_protected(path: impl AsRef<Path>) -> io::Result<Protected> {
    match fs::read(path) {
        Ok(sealed) => Ok(unprotect(&sealed).map_or(Protected::Unreadable, Protected::Open)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Protected::Missing),
        Err(error) => Err(error),
    }
}

/// Encrypts data and writes it to a file with [`replace`](crate::replace).
pub fn write_protected(path: impl AsRef<Path>, plain: &[u8]) -> io::Result<()> {
    crate::replace(path, &protect(plain)?)
}

/// Encrypts data so that only this Windows user on this machine can decrypt it.
pub fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(plain)?;
    let mut output = EMPTY;
    // SAFETY: `input` points to `plain` for the whole call and is only read;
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

pub fn unprotect(sealed: &[u8]) -> io::Result<Vec<u8>> {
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
/// `ok` and `output` must come from the same call of one of the two functions
/// above.
unsafe fn take(ok: i32, output: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if output.pbData.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: on success, the system allocated `cbData` bytes at `pbData`, and
    // the caller has to free them.
    unsafe {
        let data = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_there_is_not_the_same_as_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.dat");
        assert!(read_protected(&path).unwrap() == Protected::Missing);
        for plain in [&b"made-up secret"[..], b""] {
            write_protected(&path, plain).unwrap();
            assert!(read_protected(&path).unwrap() == Protected::Open(plain.into()));
        }

        write_protected(&path, b"made-up secret").unwrap();
        let mut sealed = fs::read(&path).unwrap();
        assert!(!sealed.windows(6).any(|part| part == b"secret"));
        *sealed.last_mut().unwrap() ^= 1;
        for broken in [&sealed[..], &sealed[..20], b""] {
            fs::write(&path, broken).unwrap();
            assert!(read_protected(&path).unwrap() == Protected::Unreadable);
        }
        // Reading a directory is an error, not one of the three states.
        assert!(read_protected(dir.path()).is_err());
    }
}
