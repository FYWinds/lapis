//! Answers as the service writes them, as far as this crate reads them.
//!
//! Fields are missing or null more often than one would think. What a record
//! can do without has a default; a record that lacks what it needs is left out
//! of its list, and the rest of the list stays.

use std::{fmt, marker::PhantomData, sync::Arc};

use lapis_model::{Error, ErrorKind};
use serde::{
    Deserialize, Deserializer,
    de::{IgnoredAny, SeqAccess, Visitor},
};
use serde_json::value::RawValue;

pub const OK: i64 = 200;
pub const SIGN_IN_OVER: i64 = 301;

/// What the interface has to know about a code other than [`OK`].
pub fn refusal(path: &str, code: i64, message: &str) -> Error {
    let kind = match code {
        // The second one answers visitors who ask for what needs an account.
        SIGN_IN_OVER | 311 => ErrorKind::SignedOut,
        401 | 403 => ErrorKind::Denied,
        404 => ErrorKind::NotFound,
        8821 => ErrorKind::Verification,
        _ => ErrorKind::Server,
    };
    Error::new(kind, format!("{path}: code {code} {message}").trim_end())
}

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

/// The readable records of a list; empty for null.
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

impl<'de, T: Deserialize<'de>> Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Records<T>(PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for Records<T> {
            type Value = List<T>;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a list or null")
            }

            fn visit_unit<E>(self) -> Result<List<T>, E> {
                Ok(List::default())
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<List<T>, A::Error> {
                let mut list = List::default();
                while let Some(record) = seq.next_element::<&'de RawValue>()? {
                    match serde_json::from_str(record.get()) {
                        Ok(item) => list.items.push(item),
                        Err(_) => list.skipped += 1,
                    }
                }
                Ok(list)
            }
        }

        deserializer.deserialize_any(Records(PhantomData))
    }
}

/// Null means the same as missing.
fn lax<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Option::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Text if it is text; nobody knows what other types would mean.
fn text_only<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::String(text) => Some(text),
        _ => None,
    })
}

#[derive(Deserialize)]
pub struct KeyReply {
    pub data: serde_json::Value,
}

#[derive(Deserialize)]
pub struct SignInCheck {
    pub data: Option<SignInVerdict>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignInVerdict {
    pub action: Option<i64>,
    pub title: Option<Arc<str>>,
    pub message: Option<Arc<str>>,
    /// One: the queue is to be emptied as well.
    pub follow_action: Option<i64>,
}

#[derive(Deserialize)]
pub struct LoginKey {
    pub unikey: Arc<str>,
}

/// Who scanned a login code.
#[derive(Deserialize)]
pub struct Scanned {
    #[serde(default, deserialize_with = "lax")]
    pub nickname: Arc<str>,
    #[serde(rename = "avatarUrl")]
    pub avatar_url: Option<Arc<str>>,
}

#[derive(Deserialize)]
pub struct AccountReply {
    pub account: Option<AccountRecord>,
    pub profile: Option<Profile>,
}

#[derive(Deserialize)]
pub struct AccountRecord {
    #[serde(default, deserialize_with = "lax", rename = "vipType")]
    pub vip_type: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "lax")]
    pub nickname: Arc<str>,
    pub avatar_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lax")]
    pub vip_type: i64,
}

#[derive(Deserialize)]
pub struct PlaylistsReply {
    #[serde(default, deserialize_with = "lax")]
    pub more: bool,
    #[serde(default)]
    pub playlist: List<Playlist>,
}

#[derive(Deserialize)]
pub struct PlaylistReply {
    pub playlist: Playlist,
    #[serde(default)]
    pub privileges: List<Privilege>,
}

/// In lists, and by itself with its songs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: u64,
    #[serde(default, deserialize_with = "lax")]
    pub name: Arc<str>,
    pub cover_img_url: Option<Arc<str>>,
    pub creator: Option<Profile>,
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "lax")]
    pub create_time: i64,
    #[serde(default, deserialize_with = "lax")]
    pub update_time: i64,
    /// Without the songs from the cloud drive.
    #[serde(default, deserialize_with = "lax")]
    pub track_count: u32,
    #[serde(default, deserialize_with = "lax")]
    pub cloud_track_count: u32,
    #[serde(default, deserialize_with = "lax")]
    pub play_count: u64,
    pub description: Option<Arc<str>>,
    #[serde(default)]
    pub tags: List<Arc<str>>,
    #[serde(default, deserialize_with = "lax")]
    pub privacy: i64,
    #[serde(default, deserialize_with = "lax")]
    pub special_type: i64,
    #[serde(default)]
    pub tracks: List<Song>,
    #[serde(default)]
    pub track_ids: List<TrackId>,
}

#[derive(Deserialize)]
pub struct TrackId {
    pub id: u64,
    pub at: Option<i64>,
}

#[derive(Deserialize)]
pub struct SongsReply {
    #[serde(default)]
    pub songs: List<Song>,
    #[serde(default)]
    pub privileges: List<Privilege>,
}

#[derive(Deserialize)]
pub struct Song {
    pub id: u64,
    pub name: Option<Arc<str>>,
    #[serde(default)]
    pub ar: List<Artist>,
    pub al: Option<Album>,
    #[serde(default)]
    pub alia: List<Arc<str>>,
    #[serde(default)]
    pub tns: List<Arc<str>>,
    /// Milliseconds.
    #[serde(default, deserialize_with = "lax")]
    pub dt: u64,
    /// The user's own file, when there is one.
    pub pc: Option<CloudFile>,
}

#[derive(Deserialize)]
pub struct Artist {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    pub name: Option<Arc<str>>,
}

#[derive(Deserialize)]
pub struct Album {
    #[serde(default, deserialize_with = "lax")]
    pub id: u64,
    pub name: Option<Arc<str>>,
    #[serde(rename = "picUrl")]
    pub pic_url: Option<Arc<str>>,
}

/// What the uploaded file says about itself.
#[derive(Deserialize)]
pub struct CloudFile {
    /// The title.
    pub sn: Option<Arc<str>>,
    /// The file name.
    #[serde(rename = "fn")]
    pub file: Option<Arc<str>>,
    pub ar: Option<Arc<str>>,
    pub alb: Option<Arc<str>>,
}

#[derive(Deserialize)]
pub struct PrivilegesReply {
    #[serde(default)]
    pub data: List<Privilege>,
}

/// What the account may do with a song.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Privilege {
    pub id: u64,
    #[serde(default, deserialize_with = "lax")]
    pub fee: i64,
    #[serde(default, deserialize_with = "lax")]
    pub payed: i64,
    #[serde(default, deserialize_with = "lax")]
    pub st: i64,
    #[serde(default, deserialize_with = "lax")]
    pub pl: i64,
    #[serde(default, deserialize_with = "lax")]
    pub flag: i64,
    #[serde(default, deserialize_with = "lax")]
    pub toast: bool,
    /// In the user's cloud drive.
    #[serde(default, deserialize_with = "lax")]
    pub cs: bool,
    #[serde(default, deserialize_with = "lax")]
    pub maxbr: i64,
    pub max_br_level: Option<String>,
    #[serde(default, deserialize_with = "lax")]
    pub free_trial_privilege: FreeTrial,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeTrial {
    #[serde(default, deserialize_with = "lax")]
    pub res_consumable: bool,
    #[serde(default, deserialize_with = "lax")]
    pub user_consumable: bool,
    #[serde(default, deserialize_with = "text_only")]
    pub free_limit_tag_type: Option<String>,
}

#[derive(Deserialize)]
pub struct MediaReply {
    pub data: Vec<MediaRecord>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRecord {
    #[serde(default)]
    pub code: Code,
    pub url: Option<String>,
    pub md5: Option<String>,
    pub level: Option<String>,
    #[serde(rename = "type")]
    pub container: Option<String>,
    #[serde(default, deserialize_with = "lax")]
    pub size: u64,
    #[serde(default, deserialize_with = "lax")]
    pub br: u32,
    #[serde(default, deserialize_with = "lax")]
    pub gain: f32,
    /// Seconds.
    #[serde(default, deserialize_with = "lax")]
    pub expi: u64,
    pub free_trial_info: Option<Excerpt>,
    pub message: Option<String>,
}

/// Seconds in the whole song.
#[derive(Deserialize)]
pub struct Excerpt {
    pub start: f64,
    pub end: f64,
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
    fn a_tag_of_another_type_does_not_spoil_the_record() {
        for (tag, read) in [
            ("3", None),
            ("null", None),
            (r#""FREE_TAG""#, Some("FREE_TAG")),
        ] {
            let text = format!(r#"{{"id":1,"freeTrialPrivilege":{{"freeLimitTagType":{tag}}}}}"#);
            let privilege: Privilege = serde_json::from_str(&text).expect("a privilege");
            assert_eq!(
                privilege
                    .free_trial_privilege
                    .free_limit_tag_type
                    .as_deref(),
                read
            );
        }
    }

    #[test]
    fn a_bad_record_does_not_take_its_neighbours_along() {
        let reply: SongsReply = serde_json::from_str(
            r#"{"songs":[
                {"id":1,"name":"a","ar":[{"id":1,"name":"x"},"?"],"al":null,"alia":null,"dt":1},
                {"id":"not a number"},
                null,
                {"id":4}
            ],"privileges":null}"#,
        )
        .expect("a reply");
        let ids: Vec<u64> = reply.songs.items.iter().map(|song| song.id).collect();
        assert_eq!((ids, reply.songs.skipped), (vec![1, 4], 2));
        assert_eq!(reply.songs.items[0].ar.items.len(), 1);
        assert!(reply.privileges.items.is_empty());
    }
}
