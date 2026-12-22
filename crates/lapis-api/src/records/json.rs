//! Reading the service's JSON.
//!
//! Fields are missing or null more often than one would think. What a record
//! can do without has a default; a record that lacks what it needs is left out
//! of its list, and the rest of the list stays.

use std::sync::Arc;

use lapis_model::{Error, ErrorKind, Result};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, Error as _, IgnoredAny},
};
use serde_json::value::RawValue;

/// What every answer may start with.
#[derive(Deserialize)]
pub struct Head {
    #[serde(default)]
    pub code: Code,
    /// What was done stays done, whatever these look like.
    #[serde(default, deserialize_with = "text_only")]
    pub msg: Option<String>,
    #[serde(default, deserialize_with = "text_only")]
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
    /// What was wrong with the first of them.
    pub reason: Option<Box<str>>,
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            skipped: 0,
            reason: None,
        }
    }
}

impl<T> List<T> {
    /// Its records if every single one can be read.
    pub fn complete(self, label: &str) -> Result<Vec<T>> {
        if self.skipped > 0 {
            let detail = format!("{label}: {} unreadable records", self.skipped);
            return Err(Error::new(ErrorKind::Protocol, detail));
        }
        Ok(self.items)
    }

    /// How many records the service sent.
    pub fn received(&self) -> usize {
        self.items.len() + self.skipped
    }

    /// The records, and how many could not be read. Says so in the log.
    pub fn readable(self, label: &str) -> (Vec<T>, usize) {
        if self.skipped > 0 {
            let reason = self.reason.as_deref().unwrap_or("not what was expected");
            log::warn!(
                "{label}: {} unreadable records left out, the first one for: {reason}",
                self.skipped
            );
        }
        (self.items, self.skipped)
    }

    /// The records, unless there are some and none is readable: that is not an
    /// empty list. `label` names the endpoint.
    pub fn usable(self, label: &str) -> Result<Vec<T>> {
        let (items, skipped) = self.readable(label);
        some_of(items, skipped, label)
    }
}

/// `items`, unless there are none because all of them were left out.
pub fn some_of<T>(items: Vec<T>, skipped: usize, label: &str) -> Result<Vec<T>> {
    if items.is_empty() && skipped > 0 {
        let detail = format!("{label}: none of {skipped} records is readable");
        return Err(Error::new(ErrorKind::Protocol, detail));
    }
    Ok(items)
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = <&'de RawValue>::deserialize(deserializer)?.get();
        let mut list = Self::default();
        match serde_json::from_str::<Option<Vec<&RawValue>>>(text) {
            Ok(records) => {
                for record in records.unwrap_or_default() {
                    match read(record.get()) {
                        Ok(item) => list.items.push(item),
                        Err(error) => {
                            list.skipped += 1;
                            list.reason.get_or_insert_with(|| what_is_wrong(&error));
                        }
                    }
                }
            }
            Err(error) => {
                list.skipped = 1;
                list.reason = Some(what_is_wrong(&error));
            }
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
    T: Default + DeserializeOwned,
{
    let value = <&'de RawValue>::deserialize(deserializer)?.get();
    Ok(read(value).unwrap_or_else(|error| {
        if value != "null" {
            log::debug!("a field left out: {}", what_is_wrong(&error));
        }
        T::default()
    }))
}

/// A point in time. The service writes zero, or something before it, for none.
pub fn moment<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    let at: Option<i64> = loose(deserializer)?;
    Ok(at.filter(|&at| at > 0))
}

/// Reads a record. The service writes some fields twice: once as part of the
/// record and once among its extensions.
pub fn read<T: DeserializeOwned>(text: &str) -> serde_json::Result<T> {
    serde_json::from_str(text).or_else(|error| match without_repetition(text, &error) {
        Some(text) => serde_json::from_str(&text),
        None => Err(error),
    })
}

/// The same JSON with the last one of fields that are there twice, if that is
/// what `error` is about.
pub fn without_repetition(text: &str, error: &serde_json::Error) -> Option<String> {
    if !error.to_string().starts_with("duplicate field") {
        return None;
    }
    let merged: serde_json::Value = serde_json::from_str(text).ok()?;
    Some(merged.to_string())
}

/// For logs: names the field, if it is known, and never a value.
pub fn what_is_wrong(error: &serde_json::Error) -> Box<str> {
    let text = error.to_string();
    for kind in ["missing field `", "duplicate field `"] {
        // At the start only: further on it could be a value.
        if let Some(rest) = text.strip_prefix(kind)
            && let Some((field, _)) = rest.split_once('`')
        {
            return format!("{kind}{field}`").into();
        }
    }
    "a value of another type".into()
}

/// A number, also one written as text.
pub fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    optional_number(deserializer)?.ok_or_else(|| D::Error::custom("not a number"))
}

/// The same, but as it was written: with the zeros in front.
pub fn digits<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Arc<str>, D::Error> {
    let text = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(text) => text,
        other => other.to_string(),
    };
    if !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()) {
        Ok(text.into())
    } else {
        Err(D::Error::custom("not a number"))
    }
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

/// Anything but null, as it is written.
pub fn anything<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text),
        other => Some(other.to_string()),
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

    #[test]
    fn what_is_there_twice_is_read_once() {
        #[derive(Debug, Default, Deserialize)]
        struct Record {
            id: u64,
            #[serde(default, deserialize_with = "loose")]
            inner: Option<Inner>,
        }
        #[derive(Debug, Deserialize)]
        struct Inner {
            flag: bool,
        }
        let text = r#"[{"id":1,"inner":{"flag":true,"flag":false},"id":2}]"#;
        let list: List<Record> = serde_json::from_str(text).expect("a list");
        assert_eq!((list.items.len(), list.items[0].id), (1, 2));
        assert!(
            list.items[0]
                .inner
                .as_ref()
                .is_some_and(|inner| !inner.flag)
        );
    }

    #[test]
    fn reasons_have_no_values_in_them() {
        #[derive(Deserialize)]
        struct Record {
            id: u64,
        }
        for (text, reason) in [
            ("{}", "missing field `id`"),
            (r#"{"id":1,"id":2}"#, "duplicate field `id`"),
            (
                r#"{"id":"missing field `secret`"}"#,
                "a value of another type",
            ),
            (r#"{"id":"secret"}"#, "a value of another type"),
        ] {
            let record = serde_json::from_str::<Record>(text).map(|record| record.id);
            let error = record.expect_err("not a record");
            assert_eq!(&*what_is_wrong(&error), reason);
        }
    }
}
