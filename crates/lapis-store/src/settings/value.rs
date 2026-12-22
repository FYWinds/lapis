//! How settings are read from and written to the text file.
//!
//! Every setting is read on its own: one that makes no sense has its default
//! and takes nothing else with it. Only what changed is written, so everything
//! that is not understood here stays in the file as it is.

use std::{
    fmt,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::Arc,
};

use lapis_model::Quality;
use toml_edit::{Array, Item, Table, TableLike, Value as Toml};

/// What one key of the file holds.
pub(super) trait Value: Sized {
    /// `None` if it makes no sense.
    fn read(value: &Toml) -> Option<Self>;
    fn write(&self) -> Toml;
    /// Brings a value set by the program within its limits.
    fn tidy(&mut self) {}
}

/// Settings that share a table of the file.
pub(super) trait Group: Default {
    fn read(name: &str, table: &dyn TableLike) -> Self;
    /// Writes what is different from `known`, which is what the table says
    /// already. A default is not written: it may be another one some day.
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
    let item = table.get(key).filter(|item| !item.is_none())?;
    let value = item.as_value().and_then(V::read);
    if value.is_none() {
        // Not what it says: there are passwords among the settings.
        log::warn!("the setting {group}.{key} makes no sense, its default is used");
    }
    value
}

/// Comments around the old value stay.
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
        // Not a number.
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
                $(
                    if self.$field != known.$field {
                        let value = (self.$field != default.$field)
                            .then(|| $crate::settings::value::Value::write(&self.$field));
                        $crate::settings::value::write_value(stringify!($field), value, table);
                    }
                )*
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

/// One of several, by its name in the file.
macro_rules! choice {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $variant:ident = $text:literal,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($(#[$doc])* $variant,)*
        }

        impl $name {
            /// In the order to offer them.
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

/// Several values that only make sense together.
macro_rules! record {
    ($(#[$meta:meta])* $name:ident { $($(#[$doc:meta])* $field:ident: $type:ty,)* }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $($(#[$doc])* pub $field: $type,)*
        }

        impl $crate::settings::value::Value for $name {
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
        // By its shortest text: a plain conversion makes 0.1 into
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

/// Empty text stands for nothing.
impl<V: Value> Value for Option<V> {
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

/// Entries that make no sense are left out.
impl<V: Value> Value for Vec<V> {
    fn read(value: &Toml) -> Option<Self> {
        Some(value.as_array()?.iter().filter_map(V::read).collect())
    }

    fn write(&self) -> Toml {
        self.iter().map(V::write).collect::<Array>().into()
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

/// Text that must not get into logs. In the file it can be read like all other
/// text.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub Arc<str>);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Value for Secret {
    fn read(value: &Toml) -> Option<Self> {
        Value::read(value).map(Self)
    }

    fn write(&self) -> Toml {
        self.0.write()
    }
}
