use std::sync::Arc;

use lapis_model::Card;
use percent_encoding::percent_decode_str;
use serde::Deserialize;

use crate::records::{
    json::{loose, optional_number, text},
    pictures::picture,
};

/// Anything that comes with a title. The service has many forms of this, which
/// only differ in the names of their fields.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardRecord {
    #[serde(default, deserialize_with = "optional_number")]
    pub id: Option<u64>,

    #[serde(default, deserialize_with = "loose")]
    title: Option<Arc<str>>,
    /// The title of a music video.
    #[serde(default, deserialize_with = "loose")]
    name: Option<Arc<str>>,
    /// The title of an announcement.
    #[serde(default, deserialize_with = "loose")]
    action_desc: Option<Arc<str>>,

    #[serde(default, deserialize_with = "loose")]
    sub_title: Option<Arc<str>>,
    /// The details of a web page.
    #[serde(default, deserialize_with = "loose")]
    text: Option<Arc<str>>,
    /// The details of an announcement.
    #[serde(default, deserialize_with = "loose")]
    content: Option<Arc<str>>,
    /// Of a music video.
    #[serde(default, deserialize_with = "loose")]
    artist_name: Option<Arc<str>>,
    /// Of any other video.
    #[serde(default, deserialize_with = "loose")]
    creator_name: Option<Arc<str>>,

    #[serde(default, deserialize_with = "loose")]
    cover_url: Option<Arc<str>>,
    /// The address of a picture, or its ID if there is also a `cover_url`.
    #[serde(default, deserialize_with = "loose")]
    cover: Option<Arc<str>>,
    /// The cover of a music video.
    #[serde(default, deserialize_with = "loose")]
    imgurl: Option<Arc<str>>,

    #[serde(default, deserialize_with = "loose")]
    native_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    web_url: Option<Arc<str>>,

    /// What the list of conversations shows. Mostly the text of the message.
    #[serde(default, deserialize_with = "loose")]
    pub inbox_brief_content: Option<Arc<str>>,
}

impl CardRecord {
    /// Returns `None` if there is no title.
    pub fn into_card(self) -> Option<Card> {
        Some(Card {
            title: text(self.title)
                .or(text(self.name))
                .or(text(self.action_desc))
                .or(text(self.inbox_brief_content))?,
            details: text(self.sub_title)
                .or(text(self.text))
                .or(text(self.content))
                .or(text(self.artist_name))
                .or(text(self.creator_name)),
            cover: picture(text(self.cover_url).or(text(self.cover)).or(self.imgurl)),
            addresses: addresses(text(self.native_url).or(self.url), self.web_url),
        })
    }
}

/// Returns where a card leads, best first. `native` often contains two other
/// addresses: one for the official client and one for a browser.
fn addresses(native: Option<Arc<str>>, web: Option<Arc<str>>) -> Vec<Arc<str>> {
    let query = native
        .as_deref()
        .and_then(|address| address.strip_prefix("orpheus://open?"));
    let all = match query {
        Some(query) => [parameter(query, "url1"), web, parameter(query, "url2")],
        None => [native, web, None],
    };
    let mut addresses = Vec::new();
    for address in all.into_iter().flatten() {
        if !address.is_empty() && !addresses.contains(&address) {
            addresses.push(address);
        }
    }
    addresses
}

fn parameter(query: &str, name: &str) -> Option<Arc<str>> {
    let value = query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(known, value)| (known == name).then_some(value))?;
    let decoded = percent_decode_str(value).decode_utf8().ok()?;
    Some(decoded.into())
}
