//! Settings that must be kept secret.
//!
//! In the file they are stored as `{ sealed = "…" }`, which only this Windows
//! user on this machine can decrypt. Plain text is accepted as well, so that
//! secrets can be entered by hand. [`seal`] encrypts it.

use std::{fmt, io, sync::Arc};

use base64::{Engine, prelude::BASE64_STANDARD};
use lapis_disk::{protect, unprotect};
use toml_edit::{InlineTable, Item, TableLike, Value as Toml};

use super::{Settings, value::Value};

const SEALED: &str = "sealed";

/// A password or a similar secret. It is not written to logs, and only written to
/// the file in encrypted form.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(State);

#[derive(Clone, Default, PartialEq, Eq)]
enum State {
    #[default]
    Empty,
    Text(Arc<str>),
    /// The encrypted value from the file. It is still valid where it came from.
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

    /// Returns `None` if there is no secret or it cannot be decrypted.
    pub fn text(&self) -> Option<&str> {
        match &self.0 {
            State::Text(text) => Some(text),
            State::Empty | State::Unreadable(_) => None,
        }
    }

    /// Whether the file contains a secret from another machine or another user.
    /// It has to be entered again.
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
    const SECRET: bool = true;

    fn read(value: &Toml) -> Option<Self> {
        if let Some(text) = value.as_str() {
            return Some(Self::new(text));
        }
        let sealed = value.as_inline_table()?.get(SEALED)?.as_str()?;
        Some(open(sealed).map_or_else(
            || {
                log::warn!("a secret in the settings cannot be decrypted here");
                Self(State::Unreadable(sealed.into()))
            },
            Self::new,
        ))
    }

    /// Leaves the encryption of text to [`seal`], because it can fail.
    fn write(&self) -> Toml {
        match &self.0 {
            State::Empty => "".into(),
            State::Text(text) => text.write(),
            State::Unreadable(sealed) => sealed_value(sealed),
        }
    }
}

/// Encrypts all secrets that are plain text. Must be called before a file is
/// written. Returns whether there were any.
pub(crate) fn seal(file: &mut dyn TableLike) -> io::Result<bool> {
    let mut any = false;
    for (group, key) in Settings::secrets() {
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

/// Removes all secrets that are plain text from a file that cannot be parsed.
/// This only looks at the shape of the lines, and may remove more than necessary.
pub(crate) fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let end = Settings::secrets().filter_map(|(_, key)| secret_in(line, key));
        match end.min() {
            Some(at) => {
                masked.push_str(&line[..at]);
                masked.push_str(" \"(removed)\"");
                masked.push_str(&line[line.trim_end().len()..]);
            }
            None => masked.push_str(line),
        }
    }
    masked
}

/// Returns the position where the value of a secret starts in a line.
fn secret_in(line: &str, key: &str) -> Option<usize> {
    let lower = line.to_ascii_lowercase();
    lower.match_indices(key).find_map(|(at, _)| {
        let after = &line[at + key.len()..];
        // The name may be in quotes, and the rest may have invalid syntax.
        let value = after
            .trim_start_matches(['"', '\''])
            .trim_start()
            .strip_prefix(['=', ':'])?;
        let sealed = value.trim_start().strip_prefix('{');
        let sealed = sealed.is_some_and(|rest| rest.trim_start().starts_with(SEALED));
        (!sealed && !value.trim().is_empty()).then(|| line.len() - value.len())
    })
}
