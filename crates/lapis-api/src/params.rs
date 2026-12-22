//! How request parameters are turned into text.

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

/// The parameters of one request in sending order, each already in the text
/// form it is sent in.
#[derive(Clone, Default)]
pub struct Params(Vec<(Cow<'static, str>, String)>);

/// What the request layer adds behind the parameters.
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

    /// The query string signed requests carry.
    pub fn query(&self, extras: Extras) -> String {
        let mut out = String::new();
        for (name, value) in self.entries(extras) {
            push_pair(&mut out, name, value);
        }
        out
    }

    /// The text a cache key is computed from: every parameter sorted by name.
    pub fn sorted_query(&self, extras: Extras) -> String {
        let mut entries: Vec<_> = self.entries(extras).collect();
        entries.sort_unstable();
        let mut out = String::new();
        for (name, value) in entries {
            push_pair(&mut out, name, value);
        }
        out
    }

    /// The JSON object unsigned requests carry. `header` describes the device.
    pub fn json(&self, extras: Extras, header: &str) -> String {
        struct Object<'a>(&'a Params, Extras<'a>, &'a str);

        impl Serialize for Object<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let Self(params, extras, header) = self;
                let mut map = serializer.serialize_map(None)?;
                for (name, value) in &params.0 {
                    map.serialize_entry(name, value)?;
                }
                // The one value that keeps its type.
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

/// Numbers the way most endpoints want a list of them: JSON, and each as text.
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

/// Lists are not JSON here: their items are joined without quotes. An endpoint
/// that wants JSON gets it as text the caller wrote.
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

    fn vector() -> Params {
        Params::default()
            .with("id", 123)
            .with("flag", true)
            .with("ids", json!([1, 2]))
            .with("names", json!(["a b", "c"]))
            .with("obj", json!({"k": "v", "n": 1}))
            .with("text", "你好 a&b=c")
            .with("none", Value::Null)
    }

    #[test]
    fn every_type_has_its_query_form() {
        assert_eq!(
            vector().query(Extras::default()),
            "id=123&flag=true&ids=%5B1%2C2%5D&names=%5Ba%20b%2Cc%5D&obj=%7B%22k%22%3A%22v%22%2C%22n%22%3A1%7D&text=%E4%BD%A0%E5%A5%BD%20a%26b%3Dc&none=null&e_r=true"
        );
    }

    #[test]
    fn every_type_has_its_json_form() {
        assert_eq!(
            vector().json(Extras::default(), r#"{"h":"v"}"#),
            r#"{"id":"123","flag":"true","ids":"[1,2]","names":"[a b,c]","obj":"{\"k\":\"v\",\"n\":1}","text":"你好 a&b=c","none":"null","e_r":true,"header":"{\"h\":\"v\"}"}"#
        );
    }

    #[test]
    fn combined_requests_use_paths_as_names() {
        let params = Params::default()
            .with("/api/a/one", r#"{"x":1,"y":true}"#)
            .with("/api/b/two", "{}");
        assert_eq!(
            params.query(Extras::default()),
            "%2Fapi%2Fa%2Fone=%7B%22x%22%3A1%2C%22y%22%3Atrue%7D&%2Fapi%2Fb%2Ftwo=%7B%7D&e_r=true"
        );
        assert_eq!(
            params.json(Extras::default(), r#"{"h":"v"}"#),
            r#"{"/api/a/one":"{\"x\":1,\"y\":true}","/api/b/two":"{}","e_r":true,"header":"{\"h\":\"v\"}"}"#
        );
    }

    #[test]
    fn extras_follow_the_parameters() {
        let extras = Extras {
            check_token: Some(""),
            cache_key: Some("a+b="),
        };
        let params = Params::default().with("id", "1");
        assert_eq!(
            params.query(extras),
            "id=1&e_r=true&checkToken=&cache_key=a%2Bb%3D"
        );
        assert_eq!(
            params.json(extras, "{}"),
            r#"{"id":"1","e_r":true,"checkToken":"","cache_key":"a+b=","header":"{}"}"#
        );
    }
}
