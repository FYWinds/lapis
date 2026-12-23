//! The texts of the interface are in files, with one directory per language.
//! The files use [Fluent](https://projectfluent.org), a format that translation
//! tools support.
//!
//! A crate with interface texts has `locales/zh-CN/<name>.ftl`, a build script
//! that calls [`generate`](generate::generate), and a module with
//!
//! ```text
//! include!(concat!(env!("OUT_DIR"), "/text.rs"));
//! ```
//!
//! Each message becomes a function: `common-songs` in `common.ftl` is
//! `text::common::songs`, and the variables of the message are its parameters.
//! A missing message or argument is therefore a compile error, and an unused
//! message is reported as dead code. Nothing is looked up at runtime: a message
//! without variables is a `&'static str`.
//!
//! A number in a variable for an amount, such as `$count`, is written as
//! `1,234`.
//!
//! The attributes of a message are functions, too: `.hint` of `common-songs`
//! is `songs_hint`.

use std::{
    borrow::Cow,
    sync::atomic::{AtomicUsize, Ordering},
};

#[cfg(feature = "generate")]
pub mod generate;
mod script;

pub use script::{Company, Script};

/// The current language, as an index into a crate's list of languages. All
/// crates have the same list.
static LANGUAGE: AtomicUsize = AtomicUsize::new(0);

/// Used by the generated functions.
pub fn language() -> usize {
    LANGUAGE.load(Ordering::Relaxed)
}

/// Applies to texts created from now on. Zero is the base language, which has
/// every message.
pub fn set_language(index: usize) {
    LANGUAGE.store(index, Ordering::Relaxed);
}

/// An amount: a number, or text that is already formatted.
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

/// A number that selects a variant of a message.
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

/// Whether `count` requires the singular in this language.
pub fn is_one(language: &str, count: u64) -> bool {
    // The other supported languages have no singular.
    count == 1 && language.starts_with("en")
}
