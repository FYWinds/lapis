use std::sync::Arc;

use lapis_model::{Person, UserId, UserRef};
use serde::Deserialize;

use super::{
    json::{loose, moment, optional_number, text},
    pictures::picture,
};

/// A user. The available fields depend on the source: a profile, the creator of
/// a playlist, the author of a comment, or an entry in a list of users.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserRecord {
    #[serde(default, deserialize_with = "optional_number")]
    pub user_id: Option<u64>,
    #[serde(default, deserialize_with = "loose")]
    pub nickname: Arc<str>,
    /// The account's own name for the user.
    #[serde(default, deserialize_with = "loose")]
    pub remark_name: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub avatar_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "loose")]
    pub signature: Option<Arc<str>>,
    /// Zero if the user is not a member.
    #[serde(default, deserialize_with = "loose")]
    pub vip_type: i64,
    #[serde(default, deserialize_with = "loose")]
    pub followed: bool,
    /// The two users follow each other.
    #[serde(default, deserialize_with = "loose")]
    pub mutual: bool,
    /// Only present in profiles.
    #[serde(default, deserialize_with = "loose")]
    pub follow_me: bool,
    /// Number of followers.
    #[serde(default, deserialize_with = "loose")]
    pub followeds: Option<u64>,
    /// Number of users that this user follows.
    #[serde(default, deserialize_with = "loose")]
    pub follows: Option<u64>,
    #[serde(default, deserialize_with = "moment")]
    pub create_time: Option<i64>,
    /// What the service has verified the user as.
    #[serde(default, deserialize_with = "loose")]
    pub main_auth_type: Option<AuthRecord>,
    /// Only for podcast hosts.
    #[serde(default, deserialize_with = "loose")]
    pub brand: Option<Arc<str>>,
}

#[derive(Default, Deserialize)]
pub struct AuthRecord {
    #[serde(default, deserialize_with = "loose")]
    pub desc: Option<Arc<str>>,
}

impl UserRecord {
    pub fn is_member(&self) -> bool {
        self.vip_type != 0
    }

    /// Returns `None` if the record has no user ID.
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
