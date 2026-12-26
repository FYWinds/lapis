//! The account's membership type. The numbers in profiles do not distinguish
//! the types; only the expiry dates do.

use std::time::Duration;

use lapis_model::{Error, ErrorKind, Membership, Result, UserRef};
use serde::Deserialize;

use crate::{
    clock::{Clock, timeout},
    cookies,
    params::Params,
    records::json::lax,
    transport::{Reply, Request},
};

#[derive(Deserialize)]
struct MembershipReply {
    data: Terms,
}

#[derive(Deserialize)]
pub struct Terms {
    /// The service's current time, which the expiry dates are compared with.
    #[serde(default, deserialize_with = "lax")]
    now: i64,
    redplus: Option<Term>,
    associator: Option<Term>,
    #[serde(rename = "musicPackage")]
    music_package: Option<Term>,
}

/// Still present after the membership has ended, with a date in the past.
#[derive(Deserialize)]
struct Term {
    #[serde(default, deserialize_with = "lax", rename = "expireTime")]
    expires: i64,
}

impl Terms {
    fn is_paid(&self, term: Option<&Term>) -> bool {
        let now = match self.now {
            0 => cookies::now(),
            now => now,
        };
        term.is_some_and(|term| term.expires > now)
    }

    pub fn membership(&self) -> Membership {
        if self.is_paid(self.redplus.as_ref()) {
            Membership::Svip
        } else if self.is_paid(self.associator.as_ref()) {
            Membership::Vip
        } else {
            Membership::None
        }
    }

    pub fn music_package(&self) -> bool {
        self.is_paid(self.music_package.as_ref())
    }
}

pub fn request(user: &UserRef) -> Request {
    Request::new(
        "/api/music-vip-membership/client/vip/info",
        Params::default().with("userId", user.id.to_string()),
    )
}

/// Returns `None` if the membership cannot be loaded. Callers can continue
/// without it.
pub async fn read(
    clock: &dyn Clock,
    answer: impl Future<Output = Result<Reply>>,
    limit: Duration,
) -> Option<Terms> {
    let reply = timeout(clock, limit, answer)
        .await
        .unwrap_or_else(|| Err(Error::new(ErrorKind::Offline, "no answer in time")))
        .and_then(Reply::accept)
        .and_then(|reply| reply.read::<MembershipReply>());
    match reply {
        Ok(reply) => Some(reply.data),
        Err(error) => {
            log::warn!("could not determine the membership type: {error}");
            None
        }
    }
}
