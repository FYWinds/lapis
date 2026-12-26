//! Signing in and out, and the devices on which the account is signed in.

mod devices;
mod login;
mod membership;
mod session;

use std::sync::Arc;

use futures_util::stream;
use lapis_model::{
    Account, Accounts, Answer, DeviceKey, Devices, Error, ErrorKind, LoginCode, LoginStep,
    Membership, Result, SessionEnds,
};
use serde::Deserialize;

pub use self::{login::Attempt, session::SignInWatch};
use crate::{
    Api, client::Client, params::Params, records::json::lax, records::users::UserRecord,
    transport::Request,
};

impl Accounts for Api {
    fn account(&self) -> Answer<Option<Account>> {
        self.run(async |client: Arc<Client>| {
            let account = client.state().account().cloned();
            if account.is_some() {
                // The app is about to use the session, so prepare it without
                // delaying the answer.
                tokio::spawn(async move {
                    client.start().await;
                });
            }
            Ok(account)
        })
    }

    fn refresh_account(&self) -> Answer<Account> {
        self.run(Client::refresh_account)
    }

    fn login_code(&self) -> Answer<LoginCode> {
        self.run(Client::login_code)
    }

    fn login_step(&self, code: &LoginCode) -> Answer<LoginStep> {
        let key = code.key.clone();
        self.run(|client| client.login_step(key))
    }

    fn sign_out(&self) -> Answer<()> {
        self.carry_out(async |client: Arc<Client>| {
            let session = client.state().session();
            let forgotten = client.forget();
            client.say_goodbye(session);
            forgotten.map_err(|error| {
                let detail = format!("signed out, but only until the next start: {error}");
                Error::new(ErrorKind::Storage, detail)
            })
        })
    }

    fn session_ends(&self) -> SessionEnds {
        // Not run on the runtime; see `Ending::next`.
        Box::pin(stream::unfold(self.client.clone(), async |client| {
            let end = client.ending.next().await?;
            Some((end, client))
        }))
    }

    fn devices(&self) -> Answer<Devices> {
        self.run(Client::devices)
    }

    fn remove_device(&self, device: &DeviceKey) -> Answer<()> {
        let device = device.clone();
        self.carry_out(|client| client.remove_device(device))
    }
}

/// Returns the account that the cookies belong to.
const ACCOUNT: &str = "/api/w/nuser/account/get";

#[derive(Deserialize)]
struct AccountReply {
    account: Option<AccountRecord>,
    profile: Option<UserRecord>,
}

#[derive(Deserialize)]
struct AccountRecord {
    #[serde(default, deserialize_with = "lax", rename = "vipType")]
    vip_type: i64,
}

impl AccountReply {
    /// Returns `None` if the cookies do not belong to an account.
    fn into_account(self) -> Option<Account> {
        let profile = self.profile?;
        let is_member =
            profile.is_member() || self.account.is_some_and(|account| account.vip_type != 0);
        Some(Account {
            user: profile.into_ref()?,
            // A guess, because this answer does not contain the membership
            // type. See `membership`.
            membership: if is_member {
                Membership::Vip
            } else {
                Membership::None
            },
            music_package: false,
        })
    }
}

impl Client {
    async fn refresh_account(self: Arc<Self>) -> Result<Account> {
        let (known, epoch) = self.signed_in()?;
        let request = Request::new(ACCOUNT, Params::default());
        let mut account = self
            .ask::<AccountReply>(&request)
            .await?
            .into_account()
            .filter(|account| account.user.id == known.user.id)
            .ok_or_else(|| Error::new(ErrorKind::SignedOut, "the session is not this account's"))?;
        let request = membership::request(&account.user);
        let answer = self.call(&request);
        match membership::read(&*self.tuning.clock, answer, self.tuning.membership_limit).await {
            Some(terms) => {
                account.membership = terms.membership();
                account.music_package = terms.music_package();
            }
            // Still a member: prefer what was found earlier.
            None if account.membership != Membership::None => {
                account.membership = account.membership.max(known.membership);
                account.music_package = known.music_package;
            }
            None => {}
        }
        let is_news = {
            let mut state = self.state();
            let is_news = state.epoch() == epoch && account != known;
            if is_news {
                state.saved.account = Some(account.clone());
            }
            is_news
        };
        if is_news {
            // The answer is correct even if this fails; `save` logs failures.
            let _ = self.save();
        }
        Ok(account)
    }
}
