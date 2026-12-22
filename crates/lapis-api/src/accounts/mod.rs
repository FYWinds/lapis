//! Signing in and out, and where else the account is signed in.

mod devices;
mod login;
mod membership;

use std::{sync::Arc, time::Duration};

use lapis_model::{
    Account, Accounts, Answer, DeviceKey, Devices, Error, ErrorKind, LoginCode, LoginStep,
    Membership, Result, SessionEnd,
};
use serde::Deserialize;
use tokio::time::timeout;

pub use self::login::Attempt;
use crate::{
    Api,
    client::{Client, Engine},
    cookies::Jar,
    params::Params,
    records::json::lax,
    records::users::UserRecord,
    transport::Request,
};

impl Accounts for Api {
    fn account(&self) -> Answer<Option<Account>> {
        self.run(async |client: Arc<Client>| {
            let account = client.state().account().cloned();
            if account.is_some() {
                // The app is about to use the session: get it going, without
                // keeping the answer waiting.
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

    fn session_ended(&self) -> Answer<SessionEnd> {
        // Not on the runtime: see `Ending::next`.
        let client = self.client.clone();
        Box::pin(async move { client.ending.next().await })
    }

    fn devices(&self) -> Answer<Devices> {
        self.run(Client::devices)
    }

    fn remove_device(&self, device: &DeviceKey) -> Answer<()> {
        let device = device.clone();
        self.carry_out(|client| client.remove_device(device))
    }
}

/// Asks who the cookies belong to.
const ACCOUNT: &str = "/api/w/nuser/account/get";

/// For telling the service that somebody signed out.
const GOODBYE: Duration = Duration::from_secs(5);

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
    /// `None` when they belong to nobody.
    fn into_account(self) -> Option<Account> {
        let profile = self.profile?;
        let is_member =
            profile.is_member() || self.account.is_some_and(|account| account.vip_type != 0);
        Some(Account {
            user: profile.into_ref()?,
            // A guess: which kind of member it is, this answer does not tell.
            // See `membership`.
            membership: if is_member {
                Membership::Vip
            } else {
                Membership::None
            },
        })
    }
}

impl Client {
    /// Tells the service that a session is over. Nobody waits for it: without
    /// the cookies, which are forgotten here, the session is lost either way.
    pub fn say_goodbye(self: &Arc<Self>, session: Option<(Arc<Engine>, Jar)>) {
        let Some((engine, jar)) = session else {
            return;
        };
        let client = self.clone();
        tokio::spawn(async move {
            let request = Request::new("/api/logout", Params::default()).once();
            let told = client.exchange(&engine, &request, Some(&jar));
            match timeout(GOODBYE, told).await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => log::warn!("the service does not know of the end: {error}"),
                Err(_) => log::warn!("the service does not know of the end: no answer in time"),
            }
        });
    }

    async fn refresh_account(self: Arc<Self>) -> Result<Account> {
        let (known, epoch) = {
            let state = self.state();
            (state.signed_in()?.clone(), state.epoch)
        };
        let request = Request::new(ACCOUNT, Params::default());
        let mut account = self
            .ask::<AccountReply>(&request)
            .await?
            .into_account()
            .filter(|account| account.user.id == known.user.id)
            .ok_or_else(|| Error::new(ErrorKind::SignedOut, "the session is not this account's"))?;
        let request = membership::request(&account.user);
        let answer = self.call(&request);
        account.membership = match membership::read(answer, self.tuning.membership_limit).await {
            Some(membership) => membership,
            // Still a member: better the kind that was found out before.
            None if account.membership != Membership::None => {
                account.membership.max(known.membership)
            }
            None => account.membership,
        };
        let is_news = {
            let mut state = self.state();
            let is_news = state.epoch == epoch && account != known;
            if is_news {
                state.saved.account = Some(account.clone());
            }
            is_news
        };
        if is_news {
            // The answer is right all the same; `save` logs failures.
            let _ = self.save();
        }
        Ok(account)
    }
}
