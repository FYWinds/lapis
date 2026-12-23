//! How settings are read from and written to the text file.
//!
//! Every setting is read on its own: an invalid one gets its default and does not
//! affect the others. Only changes are written, so everything that cannot be
//! interpreted here stays in the file as it is.

use std::{
    borrow::Cow,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::Arc,
};

use lapis_model::Quality;
use toml_edit::{Array, Item, Table, TableLike, Value as Toml};

/// The value of one key in the file.
pub(super) trait Value: Sized {
    /// Whether the value must be encrypted. See [`seal`](super::seal), which only
    /// finds secrets that are fields of a [`Group`].
    const SECRET: bool = false;
    /// Returns `None` if the value is invalid.
    fn read(value: &Toml) -> Option<Self>;
    fn write(&self) -> Toml;
    /// Returns the value that replaces `old`, which was read as `known`. `None`
    /// removes the key.
    fn update(&self, _known: &Self, default: &Self, _old: Option<&Toml>) -> Option<Toml>
    where
        Self: PartialEq,
    {
        (self != default).then(|| self.write())
    }
    /// Limits a value that was set by the program to its valid range.
    fn tidy(&mut self) {}
}

/// Settings that share a table in the file.
pub(super) trait Group: Default {
    /// The names of the settings, and whether they are [`Value::SECRET`].
    const FIELDS: &[(&str, bool)];
    fn read(name: &str, table: &dyn TableLike) -> Self;
    /// Writes the settings that differ from `known`, which is what the table
    /// already contains. Defaults are not written, because they may change in a
    /// later version.
    fn write(&self, known: &Self, table: &mut dyn TableLike);
    fn tidy(&mut self);
}

pub(super) fn read_group<G: Group>(name: &str, parent: &dyn TableLike) -> G {
    match parent.get(name).and_then(Item::as_table_like) {
        Some(table) => G::read(name, table),
        None => G::default(),
    }
}

pub(super) fn write_group<G: Group + PartialEq>(
    group: &G,
    known: &G,
    name: &str,
    parent: &mut dyn TableLike,
) {
    if group == known {
        return;
    }
    if !parent.get(name).is_some_and(Item::is_table_like) {
        parent.insert(name, Item::Table(Table::new()));
    }
    if let Some(table) = parent.get_mut(name).and_then(Item::as_table_like_mut) {
        group.write(known, table);
    }
}

pub(super) fn read_value<V: Value>(group: &str, key: &str, table: &dyn TableLike) -> Option<V> {
    let value = value_of(table.get(key)?)?;
    let value = V::read(&value);
    if value.is_none() {
        // The value is not logged, because some settings are passwords.
        log::warn!("the setting {group}.{key} is invalid, using its default");
    }
    value
}

/// Accepts both notations: `[[a.b]]` is the same as `b = [{ … }]`.
fn value_of(item: &Item) -> Option<Cow<'_, Toml>> {
    match item {
        Item::Value(value) => Some(Cow::Borrowed(value)),
        item => item.clone().into_value().ok().map(Cow::Owned),
    }
}

pub(super) fn update_value<V: Value + PartialEq>(
    value: &V,
    known: &V,
    default: &V,
    key: &str,
    table: &mut dyn TableLike,
) {
    if value != known {
        let old = table.get(key).and_then(value_of);
        let new = value.update(known, default, old.as_deref());
        write_value(key, new, table);
    }
}

/// Keeps the comments around the old value.
pub(super) fn write_value(key: &str, value: Option<Toml>, table: &mut dyn TableLike) {
    let Some(mut value) = value else {
        table.remove(key);
        return;
    };
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}

pub(super) fn limit<T: PartialOrd + Copy>(value: &mut T, range: RangeInclusive<T>, default: T) {
    if *value < *range.start() {
        *value = *range.start();
    } else if *value > *range.end() {
        *value = *range.end();
    } else if !range.contains(value) {
        // NaN.
        *value = default;
    }
}

macro_rules! group {
    ($(#[$meta:meta])* $name:ident {
        $($(#[$doc:meta])* $field:ident: $type:ty = $default:expr $(, within $range:expr)?;)*
    }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }

        impl $crate::settings::value::Group for $name {
            const FIELDS: &[(&str, bool)] = &[$((
                stringify!($field),
                <$type as $crate::settings::value::Value>::SECRET,
            ),)*];

            fn read(name: &str, table: &dyn toml_edit::TableLike) -> Self {
                let mut group = Self::default();
                $(
                    let value: Option<$type> =
                        $crate::settings::value::read_value(name, stringify!($field), table);
                    $(let value = value.filter(|value| ($range).contains(value));)?
                    if let Some(value) = value {
                        group.$field = value;
                    }
                )*
                group
            }

            fn write(&self, known: &Self, table: &mut dyn toml_edit::TableLike) {
                let default = Self::default();
                $($crate::settings::value::update_value(
                    &self.$field,
                    &known.$field,
                    &default.$field,
                    stringify!($field),
                    table,
                );)*
            }

            fn tidy(&mut self) {
                $(
                    $crate::settings::value::Value::tidy(&mut self.$field);
                    $($crate::settings::value::limit(&mut self.$field, $range, $default);)?
                )*
            }
        }
    };
}

/// An enum that is stored in the file as the name of the variant.
macro_rules! choice {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident = $text:literal,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$doc])* $variant,)*
        }

        impl $name {
            /// In the order in which they are shown.
            pub const ALL: &[Self] = &[$(Self::$variant,)*];
        }

        impl $crate::settings::value::Value for $name {
            fn read(value: &toml_edit::Value) -> Option<Self> {
                match value.as_str()? {
                    $($text => Some(Self::$variant),)*
                    _ => None,
                }
            }

            fn write(&self) -> toml_edit::Value {
                match self {
                    $(Self::$variant => $text.into(),)*
                }
            }
        }
    };
}

/// Several values that are only valid together.
macro_rules! record {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $field:ident: $type:ty,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl $crate::settings::value::Value for $name {
            const SECRET: bool = {
                $(assert!(!<$type as $crate::settings::value::Value>::SECRET);)*
                false
            };

            fn read(value: &toml_edit::Value) -> Option<Self> {
                let table = value.as_inline_table()?;
                Some(Self {
                    $($field: $crate::settings::value::Value::read(
                        table.get(stringify!($field))?,
                    )?,)*
                })
            }

            fn write(&self) -> toml_edit::Value {
                let mut table = toml_edit::InlineTable::new();
                $(table.insert(
                    stringify!($field),
                    $crate::settings::value::Value::write(&self.$field),
                );)*
                table.into()
            }

            fn tidy(&mut self) {
                $($crate::settings::value::Value::tidy(&mut self.$field);)*
            }
        }
    };
}

pub(super) use {choice, group, record};

impl Value for bool {
    fn read(value: &Toml) -> Option<Self> {
        value.as_bool()
    }

    fn write(&self) -> Toml {
        (*self).into()
    }
}

macro_rules! integers {
    ($($type:ty),*) => {$(
        impl Value for $type {
            fn read(value: &Toml) -> Option<Self> {
                value.as_integer()?.try_into().ok()
            }

            fn write(&self) -> Toml {
                i64::from(*self).into()
            }
        }
    )*};
}

integers!(u8, u16, u32);

impl Value for f32 {
    fn read(value: &Toml) -> Option<Self> {
        let whole = || value.as_integer().map(|value| value as f64);
        let value = value.as_float().or_else(whole)? as f32;
        value.is_finite().then_some(value)
    }

    fn write(&self) -> Toml {
        // Converted through text, because a plain conversion turns 0.1 into
        // 0.10000000149011612.
        let text = self.to_string();
        text.parse().unwrap_or(f64::from(*self)).into()
    }
}

impl Value for Arc<str> {
    fn read(value: &Toml) -> Option<Self> {
        value.as_str().map(Into::into)
    }

    fn write(&self) -> Toml {
        (&**self).into()
    }
}

impl Value for PathBuf {
    fn read(value: &Toml) -> Option<Self> {
        value.as_str().map(Into::into)
    }

    fn write(&self) -> Toml {
        Path::to_string_lossy(self).into_owned().into()
    }
}

/// Empty text stands for `None`.
impl<V: Value> Value for Option<V> {
    const SECRET: bool = V::SECRET;

    fn read(value: &Toml) -> Option<Self> {
        if value.as_str() == Some("") {
            return Some(None);
        }
        V::read(value).map(Some)
    }

    fn write(&self) -> Toml {
        self.as_ref().map_or_else(|| "".into(), V::write)
    }

    fn tidy(&mut self) {
        if let Some(value) = self {
            value.tidy();
        }
    }
}

/// Invalid entries are skipped, but stay in the file.
impl<V: Value + PartialEq> Value for Vec<V> {
    const SECRET: bool = {
        assert!(!V::SECRET);
        false
    };

    fn read(value: &Toml) -> Option<Self> {
        Some(value.as_array()?.iter().filter_map(V::read).collect())
    }

    fn write(&self) -> Toml {
        self.iter().map(V::write).collect::<Array>().into()
    }

    /// Updates entry by entry, because the file may contain entries that were
    /// added by hand or cannot be read.
    fn update(&self, known: &Self, _default: &Self, old: Option<&Toml>) -> Option<Toml> {
        let old = old.and_then(Toml::as_array);
        let mut found: Vec<(&Toml, Option<V>)> = old
            .into_iter()
            .flatten()
            .map(|entry| (entry, V::read(entry)))
            .collect();
        let mut entries = Vec::new();
        for value in self {
            let same = found
                .iter()
                .position(|(_, entry)| entry.as_ref() == Some(value));
            match same {
                Some(at) => entries.push(found.remove(at).0.clone()),
                None if known.contains(value) => {} // Removed from the file by hand.
                None => entries.push(value.write()),
            }
        }
        let others = found.into_iter().filter(|(_, entry)| {
            let removed = entry.as_ref().is_some_and(|entry| known.contains(entry));
            !removed
        });
        entries.extend(others.map(|(entry, _)| entry.clone()));
        // Every list here is empty by default, and defaults are not written.
        if entries.is_empty() {
            return None;
        }
        let mut new = old.cloned().unwrap_or_default();
        new.clear();
        for entry in entries {
            new.push_formatted(entry);
        }
        Some(new.into())
    }

    fn tidy(&mut self) {
        self.iter_mut().for_each(V::tidy);
    }
}

impl Value for Quality {
    fn read(value: &Toml) -> Option<Self> {
        let name = value.as_str()?;
        QUALITIES
            .iter()
            .find_map(|(quality, known)| (*known == name).then_some(*quality))
    }

    fn write(&self) -> Toml {
        let name = QUALITIES
            .iter()
            .find_map(|(quality, name)| (quality == self).then_some(*name));
        name.unwrap_or_default().into()
    }
}

const QUALITIES: [(Quality, &str); 10] = [
    (Quality::Standard, "standard"),
    (Quality::Higher, "higher"),
    (Quality::ExHigh, "exhigh"),
    (Quality::Lossless, "lossless"),
    (Quality::HiRes, "hires"),
    (Quality::JyEffect, "jyeffect"),
    (Quality::Dolby, "dolby"),
    (Quality::JyMaster, "jymaster"),
    (Quality::Sky, "sky"),
    (Quality::Vivid, "vivid"),
];
