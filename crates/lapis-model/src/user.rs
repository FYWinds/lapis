use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{Artwork, UserId};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserRef {
    pub id: UserId,
    pub name: Arc<str>,
    pub avatar: Artwork,
}

/// Whoever is signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub user: UserRef,
    pub membership: Membership,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Membership {
    None,
    Vip,
    Svip,
}

/// Somebody in a list of people.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Person {
    pub user: UserRef,
    pub signature: Option<Arc<str>>,
    /// By the account.
    pub followed: bool,
    /// Follows the account. In lists it is only known of those the account
    /// follows, too.
    pub follows_back: bool,
    /// Missing where the service does not tell.
    pub fan_count: Option<u64>,
}

/// Somebody's page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserProfile {
    pub person: Person,
    /// Pays for a membership.
    pub is_member: bool,
    /// Who the service confirms them to be, in its words. Missing for most.
    #[serde(default)]
    pub verified_as: Option<Arc<str>>,
    pub level: u32,
    /// Missing for accounts of the service itself.
    pub joined_at: Option<i64>,
    pub follow_count: u64,
    /// Songs played, ever.
    pub listened_count: u64,
    /// The account may see what they played most.
    #[serde(default)]
    pub shows_ranking: bool,
}

/// What something was played or signed in on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DeviceKind {
    Computer,
    Phone,
    Tablet,
    Car,
    Other,
}
