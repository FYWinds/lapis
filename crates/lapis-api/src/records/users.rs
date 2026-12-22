use std::sync::Arc;

use lapis_model::{Person, UserId, UserRef};
use serde::Deserialize;

use super::{
    json::{lax, text},
    pictures::picture,
};

/// Somebody, in as much detail as the place allows: a profile, the maker of a
/// playlist, the author of a comment, an entry in a list of people.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRecord {
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "lax")]
    pub nickname: Arc<str>,
    pub avatar_url: Option<Arc<str>>,
    pub signature: Option<Arc<str>>,
    /// Zero for none.
    #[serde(default, deserialize_with = "lax")]
    pub vip_type: i64,
    #[serde(default, deserialize_with = "lax")]
    pub followed: bool,
    /// Each follows the other.
    #[serde(default, deserialize_with = "lax")]
    pub mutual: bool,
    /// Only in profiles.
    #[serde(default, deserialize_with = "lax")]
    pub follow_me: bool,
    /// How many follow this one.
    pub followeds: Option<u64>,
    /// How many this one follows.
    pub follows: Option<u64>,
    pub create_time: Option<i64>,
}

impl UserRecord {
    pub fn is_member(&self) -> bool {
        self.vip_type != 0
    }

    /// `None` for a record without a number: nobody.
    pub fn into_ref(self) -> Option<UserRef> {
        Some(UserRef {
            id: UserId(self.user_id?),
            name: self.nickname,
            avatar: picture(self.avatar_url),
        })
    }

    pub fn into_person(mut self) -> Option<Person> {
        Some(Person {
            signature: text(self.signature.take()),
            followed: self.followed,
            follows_back: self.follow_me || self.mutual,
            fan_count: self.followeds,
            user: self.into_ref()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_read_from_lists_and_profiles() {
        let read = |text: &str| {
            serde_json::from_str::<UserRecord>(text)
                .expect("a record")
                .into_person()
        };
        let person = read(
            r#"{"userId":7,"nickname":"a","signature":"","followed":true,"mutual":true,
                "followeds":3,"vipType":11}"#,
        )
        .expect("somebody");
        assert_eq!((person.user.id.0, person.fan_count), (7, Some(3)));
        assert!(person.followed && person.follows_back && person.signature.is_none());

        let person = read(r#"{"userId":8,"nickname":null,"followMe":true,"mutual":null}"#);
        assert!(person.is_some_and(|person| person.follows_back && !person.followed));
        assert!(read(r#"{"userId":null,"nickname":"gone"}"#).is_none());
    }
}
