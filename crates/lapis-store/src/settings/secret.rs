//! Settings that nobody else should read.
//!
//! In the file they are `{ sealed = "…" }`, which only this Windows user on
//! this machine can open. Plain text counts, too, so that they can be typed in
//! by hand; [`seal`] replaces it.

use std::{fmt, io, ptr, slice, sync::Arc};

use base64::{Engine, prelude::BASE64_STANDARD};
use toml_edit::{InlineTable, Item, TableLike, Value as Toml};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    },
};

use super::value::Value;

/// Every setting that is a [`Secret`], as table and key of the file.
const SECRETS: [(&str, &str); 2] = [("proxy", "password"), ("signing", "token")];
const SEALED: &str = "sealed";

/// A password or the like. It does not get into logs, and into the file only
/// encrypted.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(State);

#[derive(Clone, Default, PartialEq, Eq)]
enum State {
    #[default]
    Empty,
    Text(Arc<str>),
    /// What the file has. It is good again where it came from.
    Unreadable(Arc<str>),
}

impl Secret {
    pub fn new(text: impl Into<Arc<str>>) -> Self {
        let text = text.into();
        Self(if text.is_empty() {
            State::Empty
        } else {
            State::Text(text)
        })
    }

    /// `None` if there is none, or none that can be read.
    pub fn text(&self) -> Option<&str> {
        match &self.0 {
            State::Text(text) => Some(text),
            State::Empty | State::Unreadable(_) => None,
        }
    }

    /// There is one in the file, but of another machine or another user. It has
    /// to be entered again.
    pub fn is_unreadable(&self) -> bool {
        matches!(self.0, State::Unreadable(_))
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.0 {
            State::Empty => "Secret(empty)",
            State::Text(_) => "Secret(..)",
            State::Unreadable(_) => "Secret(unreadable)",
        })
    }
}

impl Value for Secret {
    fn read(value: &Toml) -> Option<Self> {
        if let Some(text) = value.as_str() {
            return Some(Self::new(text));
        }
        let sealed = value.as_inline_table()?.get(SEALED)?.as_str()?;
        Some(open(sealed).map_or_else(
            || {
                log::warn!("a secret among the settings cannot be decrypted here");
                Self(State::Unreadable(sealed.into()))
            },
            Self::new,
        ))
    }

    /// Text is left for [`seal`], which can fail.
    fn write(&self) -> Toml {
        match &self.0 {
            State::Empty => "".into(),
            State::Text(text) => text.write(),
            State::Unreadable(sealed) => sealed_value(sealed),
        }
    }
}

/// Encrypts the secrets that are plain text. Has to be done before a file is
/// written. Returns whether there were any.
pub(crate) fn seal(file: &mut dyn TableLike) -> io::Result<bool> {
    let mut any = false;
    for (group, key) in SECRETS {
        let table = file.get_mut(group).and_then(Item::as_table_like_mut);
        let value = table
            .and_then(|table| table.get_mut(key))
            .and_then(Item::as_value_mut);
        if let Some(value) = value
            && let Some(text) = value.as_str().filter(|text| !text.is_empty())
        {
            let sealed = BASE64_STANDARD.encode(protect(text.as_bytes())?);
            let mut sealed = sealed_value(&sealed);
            *sealed.decor_mut() = value.decor().clone();
            *value = sealed;
            any = true;
        }
    }
    Ok(any)
}

fn sealed_value(sealed: &str) -> Toml {
    let mut table = InlineTable::new();
    table.insert(SEALED, sealed.into());
    table.into()
}

fn open(sealed: &str) -> Option<String> {
    let sealed = BASE64_STANDARD.decode(sealed).ok()?;
    String::from_utf8(unprotect(&sealed).ok()?).ok()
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
/// `ok` and `output` must come from the same call of one of the two functions
/// above.
unsafe fn take(ok: i32, output: CRYPT_INTEGER_BLOB) -> io::Result<Vec<u8>> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if output.pbData.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: on success the system allocated `cbData` bytes at `pbData`, and
    // they are ours to free.
    unsafe {
        let data = slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}
