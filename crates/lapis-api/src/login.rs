//! Signing in by scanning a code with the phone.

use std::sync::Arc;

use lapis_model::{
    Account, Artwork, Error, ErrorKind, LoginCode, LoginStep, Membership, Result, UserId, UserRef,
};
use tokio::time::{Instant, sleep_until};

use crate::{
    client::{Client, Engine, REFRESH_INTERVAL},
    cookies::{self, VISITOR},
    params::Params,
    transport::{Reply, Request},
    wire,
};

/// The kind of client, as the login endpoints count them: Windows.
const CLIENT_KIND: &str = "3";

const EXPIRED: i64 = 800;
const WAITING: i64 = 801;
const SCANNED: i64 = 802;
const CONFIRMED: i64 = 803;

/// A code that is on the screen.
pub struct Attempt {
    key: Arc<str>,
    /// When the service may be asked about it again.
    next: Instant,
    scanned: bool,
    /// The cookies that came with the confirmation. The service hands them out
    /// once, so they are kept until it is known whose they are.
    confirmed: Option<Vec<String>>,
}

impl Client {
    pub async fn login_code(self: Arc<Self>) -> Result<LoginCode> {
        let request = Request::new(
            "/api/login/qrcode/unikey",
            Params::default().with("type", CLIENT_KIND),
        );
        let reply = self.call(&request).await?;
        let key = reply.read::<wire::LoginKey>(&request.path)?.unikey;
        let content = format!("https://music.163.com/login?codekey={key}").into();
        self.state().attempt = Some(self.attempt(key.clone()));
        Ok(LoginCode { key, content })
    }

    fn attempt(&self, key: Arc<str>) -> Attempt {
        Attempt {
            key,
            next: Instant::now() + self.tuning.poll_interval,
            scanned: false,
            confirmed: None,
        }
    }

    pub async fn login_step(self: Arc<Self>, key: Arc<str>) -> Result<LoginStep> {
        let engine = self.prepare().await?;
        let (next, mut confirmed) = {
            let mut state = self.state();
            if state.attempt.as_ref().is_none_or(|known| known.key != key) {
                state.attempt = Some(self.attempt(key.clone()));
            }
            state
                .attempt
                .as_ref()
                .map(|attempt| (attempt.next, attempt.confirmed.clone()))
                .unwrap_or((Instant::now(), None))
        };

        if confirmed.is_none() {
            sleep_until(next).await;
            let asked = Instant::now();
            let request = Request::new(
                "/api/login/qrcode/client/login",
                Params::default()
                    .with("key", &*key)
                    .with("type", CLIENT_KIND)
                    .with("secureCaptcha", ""),
            );
            // Not `send`: a confirmation must not leave the cookies of a
            // sign-in behind that nobody finishes.
            let reply = self.exchange(engine, &request, None).await;

            let mut state = self.state();
            let Some(attempt) = state.attempt.as_mut().filter(|known| known.key == key) else {
                // Another code has taken its place in the meantime.
                return Ok(LoginStep::Expired);
            };
            attempt.next = asked + self.tuning.poll_interval;
            let reply = reply?;
            match reply.code {
                WAITING => return Ok(LoginStep::Waiting),
                SCANNED => {
                    if !std::mem::replace(&mut attempt.scanned, true) {
                        // The service's own client starts counting anew here.
                        attempt.next = Instant::now() + self.tuning.poll_interval;
                    }
                    let user: wire::Scanned = reply.read(&request.path)?;
                    return Ok(LoginStep::Scanned(UserRef {
                        // The service does not say who it is yet.
                        id: UserId(0),
                        name: user.nickname,
                        avatar: artwork(user.avatar_url),
                    }));
                }
                CONFIRMED => {
                    attempt.confirmed = Some(reply.set_cookies.clone());
                    confirmed = Some(reply.set_cookies);
                }
                EXPIRED => {
                    state.attempt = None;
                    return Ok(LoginStep::Expired);
                }
                _ => {
                    return Err(match reply.accept(&request.path) {
                        Err(error) => error,
                        Ok(_) => Error::new(ErrorKind::Protocol, "a login step without a state"),
                    });
                }
            }
        }
        self.finish_login(engine, key, confirmed.unwrap_or_default())
            .await
    }

    async fn finish_login(
        self: &Arc<Self>,
        engine: &Engine,
        key: Arc<str>,
        cookies: Vec<String>,
    ) -> Result<LoginStep> {
        let now = cookies::now();
        let lines = || cookies.iter().map(String::as_str);
        let mut jar = self.state().saved.cookies.clone();
        jar.absorb(lines(), now);

        let request = Request::new("/api/w/nuser/account/get", Params::default());
        let reply = self
            .exchange(engine, &request, Some(&jar))
            .await?
            .accept(&request.path)?;
        let Some(account) = account(&reply, &request.path)? else {
            if let Some(attempt) = &mut self.state().attempt {
                attempt.confirmed = None;
            }
            return Ok(LoginStep::Waiting);
        };

        {
            let mut state = self.state();
            if state.attempt.as_ref().is_none_or(|known| known.key != key) {
                return Ok(LoginStep::Expired);
            }
            state.attempt = None;
            state.lists = None;
            state.flags.clear();
            state.epoch += 1;
            let saved = &mut state.saved;
            saved.cookies.absorb(lines(), now);
            saved
                .cookies
                .absorb(reply.set_cookies.iter().map(String::as_str), now);
            saved.cookies.remove(VISITOR);
            saved.account = Some(account.clone());
        }
        // Signed in either way, only not beyond this run; `save` logs failures.
        let _ = self.save();
        self.keep_signed_in(REFRESH_INTERVAL);
        Ok(LoginStep::Done(account))
    }
}

fn account(reply: &Reply, path: &str) -> Result<Option<Account>> {
    let wire::AccountReply { account, profile } = reply.read(path)?;
    let Some(profile) = profile else {
        return Ok(None);
    };
    let Some(id) = profile.user_id else {
        return Ok(None);
    };
    let is_member = profile.vip_type != 0 || account.is_some_and(|account| account.vip_type != 0);
    Ok(Some(Account {
        user: UserRef {
            id: UserId(id),
            name: profile.nickname,
            avatar: artwork(profile.avatar_url),
        },
        // Which kind of member it is, the answer does not tell.
        membership: if is_member {
            Membership::Vip
        } else {
            Membership::None
        },
    }))
}

pub fn artwork(url: Option<Arc<str>>) -> Artwork {
    match url {
        Some(url) if !url.is_empty() => Artwork::Remote(url),
        _ => Artwork::None,
    }
}
