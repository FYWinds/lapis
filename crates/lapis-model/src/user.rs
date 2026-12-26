use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Artwork, UserId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRef {
    pub id: UserId,
    pub name: Arc<str>,
    pub avatar: Artwork,
}

/// The signed-in account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub user: UserRef,
    pub membership: Membership,
    /// Whether it has a music package, which is sold separately and includes
    /// less than a membership.
    #[serde(default)]
    pub music_package: bool,
}

impl Account {
    /// Whether it has a membership or a music package.
    pub fn is_paid(&self) -> bool {
        self.membership != Membership::None || self.music_package
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Membership {
    None,
    Vip,
    Svip,
}

/// A user as shown in lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub user: UserRef,
    pub signature: Option<Arc<str>>,
    /// Whether the account follows this user.
    pub followed: bool,
    /// Whether this user follows the account. In lists, this is only known for
    /// users the account follows too.
    pub follows_back: bool,
    /// `None` if the service does not provide it.
    pub fan_count: Option<u64>,
}

/// The profile page of a user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    pub person: Person,
    /// Whether the user has a paid membership.
    pub is_member: bool,
    /// The verification text from the service. `None` for most users.
    #[serde(default)]
    pub verified_as: Option<Arc<str>>,
    pub level: u32,
    /// `None` for accounts of the service itself.
    pub joined_at: Option<i64>,
    pub follow_count: u64,
    /// Total number of songs played.
    pub listened_count: u64,
    /// Whether the account may see this user's most played songs.
    #[serde(default)]
    pub shows_ranking: bool,
}

/// The type of device something was played on or signed in from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    Computer,
    Phone,
    Tablet,
    Car,
    Other,
}
