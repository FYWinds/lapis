//! Serialization of request parameters.

use std::{borrow::Cow, fmt::Display};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Serialize, Serializer, ser::SerializeMap};
use serde_json::Value;

/// Everything but letters, digits and `-_.!~*'()`.
const ESCAPED: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

/// The parameters of one request in sending order, already converted to the
/// text that is sent.
#[derive(Clone, Default)]
pub struct Params(Vec<(Cow<'static, str>, String)>);

/// Values that the request layer appends to the parameters.
#[derive(Clone, Copy, Default)]
pub struct Extras<'a> {
    pub check_token: Option<&'a str>,
    pub cache_key: Option<&'a str>,
}

impl Params {
    pub fn with(mut self, name: impl Into<Cow<'static, str>>, value: impl Into<Value>) -> Self {
        self.0.push((name.into(), text(value.into())));
        self
    }

    /// The query string for signed requests.
    pub fn query(&self, extras: Extras) -> String {
        let mut out = String::new();
        for (name, value) in self.entries(extras) {
            push_pair(&mut out, name, value);
        }
        out
    }

    /// The input for a cache key: the query string with all parameters sorted
    /// by name.
    pub fn sorted_query(&self, extras: Extras) -> String {
        let mut entries: Vec<_> = self.entries(extras).collect();
        entries.sort_unstable();
        let mut out = String::new();
        for (name, value) in entries {
            push_pair(&mut out, name, value);
        }
        out
    }

    /// The JSON object for unsigned requests. `header` describes the device.
    pub fn json(&self, extras: Extras, header: &str) -> String {
        struct Object<'a>(&'a Params, Extras<'a>, &'a str);

        impl Serialize for Object<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let Self(params, extras, header) = self;
                let mut map = serializer.serialize_map(None)?;
                for (name, value) in &params.0 {
                    map.serialize_entry(name, value)?;
                }
                // The only value that is not converted to text.
                map.serialize_entry("e_r", &true)?;
                if let Some(token) = extras.check_token {
                    map.serialize_entry("checkToken", token)?;
                }
                if let Some(key) = extras.cache_key {
                    map.serialize_entry("cache_key", key)?;
                }
                map.serialize_entry("header", header)?;
                map.end()
            }
        }

        serde_json::to_string(&Object(self, extras, header))
            .expect("text under text keys always serializes")
    }

    fn entries<'a>(&'a self, extras: Extras<'a>) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.0
            .iter()
            .map(|(name, value)| (name.as_ref(), value.as_str()))
            .chain([("e_r", "true")])
            .chain(extras.check_token.map(|token| ("checkToken", token)))
            .chain(extras.cache_key.map(|key| ("cache_key", key)))
    }
}

pub fn escape(text: &str) -> impl Iterator<Item = &str> {
    utf8_percent_encode(text, ESCAPED)
}

/// Formats IDs as a JSON array of strings, which most endpoints expect.
pub fn id_list(ids: impl IntoIterator<Item = impl Display>) -> String {
    let ids: Vec<String> = ids.into_iter().map(|id| format!(r#""{id}""#)).collect();
    format!("[{}]", ids.join(","))
}

fn push_pair(out: &mut String, name: &str, value: &str) {
    if !out.is_empty() {
        out.push('&');
    }
    out.extend(escape(name));
    out.push('=');
    out.extend(escape(value));
}

/// Lists are not converted to JSON: their items are joined without quotes. For
/// endpoints that expect JSON, the caller passes it as text.
fn text(value: Value) -> String {
    match value {
        Value::String(text) => text,
        Value::Array(items) => {
            let items: Vec<String> = items.into_iter().map(text).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parameters_are_written_like_the_reference() {
        let params = Params::default()
            .with("id", 123)
            .with("flag", true)
            .with("names", json!(["a b", "c"]))
            .with("obj", json!({"k": "v", "n": 1}))
            .with("text", "你好 a&b=c")
            .with("none", Value::Null);
        let extras = Extras {
            check_token: Some(""),
            cache_key: Some("a+b="),
        };
        assert_eq!(
            params.query(extras),
            "id=123&flag=true&names=%5Ba%20b%2Cc%5D&obj=%7B%22k%22%3A%22v%22%2C%22n%22%3A1%7D&text=%E4%BD%A0%E5%A5%BD%20a%26b%3Dc&none=null&e_r=true&checkToken=&cache_key=a%2Bb%3D"
        );
        assert_eq!(
            params.json(extras, r#"{"h":"v"}"#),
            r#"{"id":"123","flag":"true","names":"[a b,c]","obj":"{\"k\":\"v\",\"n\":1}","text":"你好 a&b=c","none":"null","e_r":true,"checkToken":"","cache_key":"a+b=","header":"{\"h\":\"v\"}"}"#
        );
    }
}
