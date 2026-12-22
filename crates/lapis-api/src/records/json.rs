//! Reading the service's JSON.
//!
//! Fields are missing or null more often than one would think. What a record
//! can do without has a default; a record that lacks what it needs is left out
//! of its list, and the rest of the list stays.

use std::sync::Arc;

use lapis_model::{Error, ErrorKind, Result};
use serde::{
    Deserialize, Deserializer,
    de::{Error as _, IgnoredAny},
};
use serde_json::value::RawValue;

/// What every answer may start with.
#[derive(Deserialize)]
pub struct Head {
    #[serde(default)]
    pub code: Code,
    pub msg: Option<String>,
    pub message: Option<String>,
}

/// Some endpoints write their code as text.
#[derive(Default)]
pub struct Code(pub Option<i64>);

impl<'de> Deserialize<'de> for Code {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Number(i64),
            Text(String),
            Other(IgnoredAny),
        }
        Ok(Self(match Form::deserialize(deserializer)? {
            Form::Number(code) => Some(code),
            // Text that is no number is no success either.
            Form::Text(text) => Some(text.trim().parse().unwrap_or(-1)),
            Form::Other(_) => None,
        }))
    }
}

/// The readable records of a list; empty for null. Something else in its place
/// counts as one unreadable record.
pub struct List<T> {
    pub items: Vec<T>,
    pub skipped: usize,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            skipped: 0,
        }
    }
}

impl<T> List<T> {
    /// How many records the service sent.
    pub fn received(&self) -> usize {
        self.items.len() + self.skipped
    }
    /// The records, unless there are some and none is readable: that is not an
    /// empty list. `label` names the endpoint.
    pub fn usable(self, label: &str) -> Result<Vec<T>> {
        if self.skipped > 0 {
            log::warn!("{label}: {} unreadable records left out", self.skipped);
            if self.items.is_empty() {
                let detail = format!("{label}: none of {} records is readable", self.skipped);
                return Err(Error::new(ErrorKind::Protocol, detail));
            }
        }
        Ok(self.items)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <&'de RawValue>::deserialize(deserializer)?.get();
        let mut list = Self::default();
        match serde_json::from_str::<Option<Vec<&RawValue>>>(text) {
            Ok(records) => {
                for record in records.unwrap_or_default() {
                    match serde_json::from_str(record.get()) {
                        Ok(item) => list.items.push(item),
                        Err(_) => list.skipped += 1,
                    }
                }
            }
            Err(_) => list.skipped = 1,
        }
        Ok(list)
    }
}

/// Null means the same as missing.
pub fn lax<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// A value of another type than expected means the same as missing. For what the
/// rest of an answer can be shown without.
pub fn loose<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    let value = <&'de RawValue>::deserialize(deserializer)?;
    Ok(serde_json::from_str(value.get()).unwrap_or_default())
}

/// A number, also one written as text.
pub fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    optional_number(deserializer)?.ok_or_else(|| D::Error::custom("not a number"))
}

pub fn optional_number<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Number(number) => number.as_u64(),
        serde_json::Value::String(text) => text.trim().parse().ok(),
        _ => None,
    })
}

/// Text if it is text; nobody knows what other types would mean.
pub fn text_only<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(text) => Some(text),
        _ => None,
    })
}

/// Empty text means the same as none.
pub fn text(text: Option<Arc<str>>) -> Option<Arc<str>> {
    text.filter(|text| !text.is_empty())
}

pub fn first(list: List<Arc<str>>) -> Option<Arc<str>> {
    list.items.into_iter().find(|text| !text.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_come_as_numbers_and_as_text() {
        for (text, code) in [
            (r#"{"code":200}"#, Some(200)),
            (r#"{"code":"200"}"#, Some(200)),
            (r#"{"code":"-1x"}"#, Some(-1)),
            (r#"{"code":null}"#, None),
            ("{}", None),
        ] {
            let head: Head = serde_json::from_str(text).expect("a head");
            assert_eq!(head.code.0, code, "{text}");
        }
    }

    #[test]
    fn a_bad_record_does_not_take_its_neighbours_along() {
        #[derive(Deserialize)]
        struct Record {
            id: u64,
        }
        #[derive(Deserialize)]
        struct Reply {
            #[serde(default)]
            list: List<Record>,
        }
        let read = |text: &str| serde_json::from_str::<Reply>(text).expect("a reply").list;

        let list = read(r#"{"list":[{"id":1},{"id":"?"},null,{"id":4}]}"#);
        assert_eq!(list.skipped, 2);
        let ids: Vec<u64> = list
            .usable("x")
            .expect("some")
            .iter()
            .map(|record| record.id)
            .collect();
        assert_eq!(ids, [1, 4]);

        for text in [r#"{"list":null}"#, r#"{"list":[]}"#, "{}"] {
            assert!(read(text).usable("x").expect("none").is_empty());
        }
        for text in [r#"{"list":[{}]}"#, r#"{"list":{"1":2}}"#, r#"{"list":"x"}"#] {
            assert!(read(text).usable("x").is_err(), "{text}");
        }
    }
}
