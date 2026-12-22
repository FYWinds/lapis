//! Settings that nobody else should read.
//!
//! In the file they are `{ sealed = "…" }`, which only this Windows user on
//! this machine can open. Plain text counts, too, so that they can be typed in
//! by hand; [`seal`] replaces it.

use std::{fmt, io, sync::Arc};

use base64::{Engine, prelude::BASE64_STANDARD};
use lapis_disk::{protect, unprotect};
use toml_edit::{InlineTable, Item, TableLike, Value as Toml};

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

/// Takes the secrets that are plain text out of a file that cannot be
/// understood. It goes by what the lines look like, and a bit too far if in
/// doubt.
pub(crate) fn mask(text: &str) -> String {
    let mut masked = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let end = SECRETS.iter().filter_map(|(_, key)| secret_in(line, key));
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

/// Where the value of a secret begins in a line.
fn secret_in(line: &str, key: &str) -> Option<usize> {
    let lower = line.to_ascii_lowercase();
    lower.match_indices(key).find_map(|(at, _)| {
        let after = &line[at + key.len()..];
        // The name may be in quotes, and what follows need not be right.
        let value = after
            .trim_start_matches(['"', '\''])
            .trim_start()
            .strip_prefix(['=', ':'])?;
        let sealed = value.trim_start().strip_prefix('{');
        let sealed = sealed.is_some_and(|rest| rest.trim_start().starts_with(SEALED));
        (!sealed && !value.trim().is_empty()).then(|| line.len() - value.len())
    })
}
