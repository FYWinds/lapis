//! Which kind of member an account is. The numbers that come with profiles do not
//! tell the kinds apart; only the dates until which they are paid do.

use std::time::Duration;

use lapis_model::{Error, ErrorKind, Membership, Result, UserRef};
use serde::Deserialize;
use tokio::time::timeout;

use crate::{
    cookies,
    params::Params,
    records::json::lax,
    transport::{Reply, Request},
};

/// Nobody should wait for long to be signed in because of this.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Deserialize)]
struct MembershipReply {
    data: Terms,
}

#[derive(Deserialize)]
struct Terms {
    /// The clock of the service, which the dates go by.
    #[serde(default, deserialize_with = "lax")]
    now: i64,
    redplus: Option<Term>,
    associator: Option<Term>,
}

/// Stays when the membership ends, with a date in the past.
#[derive(Deserialize)]
struct Term {
    #[serde(default, deserialize_with = "lax", rename = "expireTime")]
    expires: i64,
}

impl Terms {
    fn membership(&self) -> Membership {
        let now = match self.now {
            0 => cookies::now(),
            now => now,
        };
        let is_paid = |term: &Option<Term>| term.as_ref().is_some_and(|term| term.expires > now);
        if is_paid(&self.redplus) {
            Membership::Svip
        } else if is_paid(&self.associator) {
            Membership::Vip
        } else {
            Membership::None
        }
    }
}

pub fn request(user: &UserRef) -> Request {
    Request::new(
        "/api/music-vip-membership/client/vip/info",
        Params::default().with("userId", user.id.to_string()),
    )
}

/// `None` when it cannot be found out, which is no reason to fail.
pub async fn read(answer: impl Future<Output = Result<Reply>>) -> Option<Membership> {
    let reply = timeout(PATIENCE, answer)
        .await
        .unwrap_or_else(|_| Err(Error::new(ErrorKind::Offline, "no answer in time")))
        .and_then(Reply::accept)
        .and_then(|reply| reply.read::<MembershipReply>());
    match reply {
        Ok(reply) => Some(reply.data.membership()),
        Err(error) => {
            log::warn!("which kind of member the account is stays open: {error}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_paid_for_now_counts() {
        for (terms, membership) in [
            (
                r#"{"now":1000,"redplus":{"expireTime":1001},"associator":{"expireTime":1001}}"#,
                Membership::Svip,
            ),
            // An ended membership keeps its place in the answer.
            (
                r#"{"now":1000,"redplus":{"expireTime":1000,"vipLevel":7},
                    "associator":{"expireTime":1001}}"#,
                Membership::Vip,
            ),
            (
                r#"{"now":1000,"redplus":null,"associator":{"expireTime":999},
                    "musicPackage":{"expireTime":1001}}"#,
                Membership::None,
            ),
            // Without the clock of the service, by the one of this machine.
            (
                r#"{"associator":{"expireTime":1001},"redplus":{"expireTime":null}}"#,
                Membership::None,
            ),
            (
                r#"{"associator":{"expireTime":9999999999999}}"#,
                Membership::Vip,
            ),
        ] {
            let terms: Terms = serde_json::from_str(terms).expect("terms");
            assert_eq!(terms.membership(), membership);
        }
    }
}
