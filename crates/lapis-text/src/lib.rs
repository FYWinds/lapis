//! What the interface says is in files, one directory for each language, and not
//! in the code. The files are [Fluent](https://projectfluent.org), which tools
//! for translators know.
//!
//! A crate that says something has `locales/zh-CN/<name>.ftl`, a build script
//! that calls [`generate`](generate::generate), and a module with
//!
//! ```text
//! include!(concat!(env!("OUT_DIR"), "/text.rs"));
//! ```
//!
//! Each message is a function there: `common-songs` in `common.ftl` is
//! `text::common::songs`, and what it has a place for is what the function
//! takes. So a message that does not exist, or lacks something, does not
//! compile, and one that nobody says any more is dead code. Nothing is looked up
//! while the client runs: a message without places is a `&'static str`.
//!
//! A number in a place for an amount, such as `$count`, is written as `1,234`.
//!
//! The attributes of a message are functions, too: `.hint` of `common-songs`
//! is `songs_hint`.

use std::{
    borrow::Cow,
    sync::atomic::{AtomicUsize, Ordering},
};

#[cfg(any(test, feature = "generate"))]
pub mod generate;
mod script;

pub use script::{Company, Script};

/// The language in use, by its place in the list of a crate. All crates have
/// the same list.
static LANGUAGE: AtomicUsize = AtomicUsize::new(0);

/// Used by the functions that are made.
pub fn language() -> usize {
    LANGUAGE.load(Ordering::Relaxed)
}

/// From the next message on. Zero is the language everything is there in.
pub fn set_language(index: usize) {
    LANGUAGE.store(index, Ordering::Relaxed);
}

/// How many there are: a number, or one that is already written.
pub trait Amount {
    fn written(&self) -> Cow<'_, str>;
}

impl<T: Amount + ?Sized> Amount for &T {
    fn written(&self) -> Cow<'_, str> {
        (**self).written()
    }
}

impl Amount for str {
    fn written(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }
}

impl Amount for String {
    fn written(&self) -> Cow<'_, str> {
        Cow::Borrowed(self)
    }
}

/// `1,234,567`.
pub fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.char_indices() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// A number that decides how something is said.
pub trait Count {
    fn count(&self) -> u64;
}

macro_rules! counts {
    ($($of:ty)*) => {
        $(impl Count for $of {
            fn count(&self) -> u64 {
                u64::try_from(*self).unwrap_or_default()
            }
        }

        impl Amount for $of {
            fn written(&self) -> Cow<'_, str> {
                Cow::Owned(grouped(self.count()))
            }
        })*
    };
}

counts! { u8 u16 u32 u64 usize i32 i64 }

/// Whether a number is a single one where that makes a difference.
pub fn is_one(language: &str, count: u64) -> bool {
    // The others that are written here have no singular.
    count == 1 && language.starts_with("en")
}
